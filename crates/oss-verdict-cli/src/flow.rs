//! `oss-verdict run`: freeze the contract, record the attempt, run each check
//! once, attach the evidence and ask the service for the verdict.

use crate::api::{segment, Api};
use crate::artifact::{self, Artifact, Source};
use crate::check;
use crate::contract::Project;
use crate::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const RUNNER: &str = "oss-verdict-cli";

/// The default environment id: operating system and architecture. Evidence
/// only counts toward a verdict issued for the same environment.
pub fn default_env() -> String {
    std::env::var("OSS_VERDICT_ENV")
        .unwrap_or_else(|_| format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH))
}

#[derive(Debug, Clone)]
pub struct Report {
    /// The stored verdict, exactly as the API returns it.
    pub verdict: Value,
    /// The evidence for this artifact, as the API returns it.
    pub evidence: Vec<Value>,
    pub artifact: Artifact,
    /// The frozen contract, as the API returns it.
    pub contract: Value,
    pub env: String,
    /// True when this artifact already had a verdict and nothing was rerun.
    pub reused: bool,
}

impl Report {
    pub fn decision(&self) -> &str {
        self.verdict["decision"].as_str().unwrap_or("")
    }
}

pub async fn run(api: &Api, p: &Project, env: &str, source: Source) -> Result<Report> {
    let contract = ensure_frozen(api, p).await?;
    let contract_id = contract["id"].as_i64().unwrap_or_default();
    let artifact = artifact::digest(&p.dir, source)?;
    if let Some(verdict) = get_verdict(api, p, &artifact.digest).await? {
        let evidence = list_evidence(api, p, contract_id, &artifact.digest).await?;
        return Ok(Report {
            verdict,
            evidence,
            artifact,
            contract,
            env: env.into(),
            reused: true,
        });
    }

    let c = &p.contract;
    // One attempt per contract, artifact and environment: the same files
    // judged under another contract are another attempt.
    let attempt_id = format!(
        "att-{}",
        &hex::encode(Sha256::digest(format!(
            "{contract_id}\0{}\0{env}",
            artifact.digest
        )))[..24]
    );
    let attempt = api
        .post(
            "/v1/attempts",
            &json!({
                "id": attempt_id, "thread_id": c.thread, "contract_id": contract_id,
                "tenant_id": c.tenant, "project_id": c.project,
                "principal_issuer": "local", "principal_subject": RUNNER,
                "environment_id": env, "input_artifact_digest": artifact.digest,
            }),
        )
        .await?;
    // 409: an earlier run that stopped part-way registered this attempt.
    if !attempt.ok() && attempt.status != 409 {
        return Err(attempt.fail("recording the attempt"));
    }

    // Each check runs once, however many obligations it proves.
    let mut outcomes = HashMap::new();
    for o in &c.obligations {
        if !outcomes.contains_key(&o.check) {
            outcomes.insert(o.check.clone(), check::run(c.check(&o.check), &p.dir).await);
        }
    }
    if artifact::digest(&p.dir, source)?.digest != artifact.digest {
        return Err(Error::Usage(
            "the files changed while the checks ran, so the evidence would not match \
             one artifact; run again"
                .into(),
        ));
    }

    for o in &c.obligations {
        let reply = api
            .post(
                "/v1/evidence",
                &json!({
                    "contract_id": contract_id, "obligation_id": o.id, "attempt_id": attempt_id,
                    "artifact_digest": artifact.digest, "environment_id": env,
                    "procedure_id": o.check, "producer_identity": RUNNER,
                    "tenant_id": c.tenant, "principal_issuer": "local", "principal_subject": RUNNER,
                    "observation": outcomes[&o.check].observation(),
                    "collection_status": "complete", "artifact_match": true,
                    "artifact_kind": artifact.kind,
                }),
            )
            .await?;
        if !reply.ok() {
            return Err(reply.fail("attaching evidence"));
        }
    }

    let reply = api
        .post(
            "/v1/verdicts",
            &json!({
                "tenant": c.tenant, "project": c.project, "thread": c.thread, "version": c.version,
                "artifact_digest": artifact.digest, "environment_id": env, "runner_id": RUNNER,
                "principal_issuer": "local", "principal_subject": RUNNER,
            }),
        )
        .await?;
    if !reply.ok() {
        return Err(reply.fail("issuing the verdict"));
    }
    // Read back the stored record rather than trusting the write response.
    let verdict = get_verdict(api, p, &artifact.digest)
        .await?
        .ok_or_else(|| Error::Unavailable("the verdict was issued but cannot be read".into()))?;
    let evidence = list_evidence(api, p, contract_id, &artifact.digest).await?;
    Ok(Report {
        verdict,
        evidence,
        artifact,
        contract,
        env: env.into(),
        reused: false,
    })
}

/// The stored verdict for the project's current files, if there is one.
pub async fn show(api: &Api, p: &Project, env: &str, source: Source) -> Result<Option<Report>> {
    let Some(contract) = get_contract(api, p).await? else {
        return Ok(None);
    };
    let contract_id = contract["id"].as_i64().unwrap_or_default();
    let artifact = artifact::digest(&p.dir, source)?;
    let Some(verdict) = get_verdict(api, p, &artifact.digest).await? else {
        return Ok(None);
    };
    let evidence = list_evidence(api, p, contract_id, &artifact.digest).await?;
    Ok(Some(Report {
        verdict,
        evidence,
        artifact,
        contract,
        env: env.into(),
        reused: true,
    }))
}

/// Freeze the contract, or confirm the frozen one is identical. Returns the
/// stored contract.
async fn ensure_frozen(api: &Api, p: &Project) -> Result<Value> {
    let c = &p.contract;
    let reply = api.post("/v1/contracts", &c.freeze_body()).await?;
    if !reply.ok() && reply.status != 409 {
        return Err(reply.fail("freezing the contract"));
    }
    let stored = get_contract(api, p)
        .await?
        .ok_or_else(|| reply.fail("freezing the contract"))?;
    let same = stored["checks"] == c.checks_json()
        && stored["obligations"] == json!(c.obligations())
        && stored["decision_refs"] == json!(c.decision_refs);
    if !same {
        return Err(Error::Usage(format!(
            "{} is already frozen with different checks or obligations. A frozen \
             contract never changes: bump `version` in {} to freeze this one.",
            c.label(),
            crate::contract::FILE
        )));
    }
    Ok(stored)
}

async fn get_contract(api: &Api, p: &Project) -> Result<Option<Value>> {
    let reply = api
        .get(&format!("/v1/contracts{}", p.contract.key_path()))
        .await?;
    match reply.status {
        200 => Ok(Some(reply.body)),
        404 => Ok(None),
        _ => Err(reply.fail("reading the contract")),
    }
}

async fn get_verdict(api: &Api, p: &Project, digest: &str) -> Result<Option<Value>> {
    let reply = api
        .get(&format!(
            "/v1/verdicts{}/{}",
            p.contract.key_path(),
            segment(digest)
        ))
        .await?;
    match reply.status {
        200 => Ok(Some(reply.body)),
        404 => Ok(None),
        _ => Err(reply.fail("reading the verdict")),
    }
}

async fn list_evidence(
    api: &Api,
    p: &Project,
    contract_id: i64,
    digest: &str,
) -> Result<Vec<Value>> {
    let reply = api
        .get(&format!(
            "/v1/evidence?tenant={}&contract={contract_id}&artifact={}",
            segment(&p.contract.tenant),
            segment(digest)
        ))
        .await?;
    if !reply.ok() {
        return Err(reply.fail("listing evidence"));
    }
    Ok(reply.body.as_array().cloned().unwrap_or_default())
}
