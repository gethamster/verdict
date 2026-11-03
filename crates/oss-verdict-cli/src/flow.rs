//! `oss-verdict run` and `oss-verdict verdict show`.
//!
//! `run` freezes the contract (or confirms the frozen one is identical) and
//! digests the files. Files that already have a verdict are not run again,
//! because a verdict is final for its contract and files. Otherwise every
//! check runs once. If any check could not run, the run stops there and
//! nothing about the files is recorded, so fixing the cause and running again
//! works. Then it records the attempt and one piece of evidence per
//! obligation, and asks the service for the verdict.
//!
//! A [`Report`] is built only from stored records: the verdict, the frozen
//! contract it was judged under, and the evidence it weighed. Nothing in it
//! comes from the request or from the local contract file.

use crate::api::{parse, segment, Api, Written};
use crate::artifact::{self, Artifact, Source};
use crate::check::{self, Outcome};
use crate::contract::{Project, FILE};
use crate::{Error, Result};
use oss_verdict_schema::obligation::Obligation;
use oss_verdict_schema::verdict::{Decision, ObligationState};
use oss_verdict_store::{StoredContract, StoredEvidence, StoredVerdict};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Who the CLI says produced its evidence and asked for its verdicts.
const RUNNER: &str = "oss-verdict-cli";
const ISSUER: &str = "local";

/// The default environment id: `$OSS_VERDICT_ENV`, or the operating system
/// and architecture. Evidence counts toward a verdict only when it was
/// collected in the environment the verdict is issued for.
pub fn default_env() -> String {
    std::env::var("OSS_VERDICT_ENV")
        .unwrap_or_else(|_| format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH))
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The environment id this run's evidence is collected in.
    pub env: String,
    pub source: Source,
    /// Copy check output to stderr as it runs.
    pub echo: bool,
}

/// How a report came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The checks ran and the verdict was issued now.
    Ran,
    /// `run` found a verdict for these files and ran nothing.
    AlreadyJudged,
    /// `verdict show`.
    Shown,
}

#[derive(Debug, Clone)]
pub struct Report {
    /// The stored verdict, exactly as the service returned it.
    pub record: Value,
    pub verdict: StoredVerdict,
    pub decision: Decision,
    /// The frozen contract the verdict was judged under.
    pub contract: StoredContract,
    /// One row per obligation the verdict judged, in the verdict's order.
    pub judged: Vec<Judged>,
    /// The evidence the verdict weighed, ordered by id.
    pub evidence: Vec<StoredEvidence>,
    pub artifact: Artifact,
    pub origin: Origin,
    /// What the reader should know that is not in the record; printed to
    /// stderr.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Judged {
    /// The obligation as it was frozen.
    pub obligation: Obligation,
    pub state: ObligationState,
    pub evidence_ids: Vec<i64>,
}

impl Report {
    /// The environments the weighed evidence was collected in, which is where
    /// the verdict was judged.
    pub fn environments(&self) -> BTreeSet<&str> {
        self.evidence
            .iter()
            .filter_map(|e| e.evidence.environment_id.as_deref())
            .collect()
    }

    pub fn evidence(&self, id: i64) -> Option<&StoredEvidence> {
        self.evidence.iter().find(|e| e.id == id)
    }
}

pub async fn run(api: &Api, p: &Project, opts: &Options) -> Result<Report> {
    let contract = ensure_frozen(api, p).await?;
    let artifact = artifact::digest(&p.dir, opts.source)?;
    if let Some(record) = get_verdict(api, p, &artifact.digest).await? {
        let mut r = report(api, record, contract, artifact, Origin::AlreadyJudged).await?;
        if !r.environments().contains(opts.env.as_str()) {
            let judged: Vec<&str> = r.environments().into_iter().collect();
            let judged = match judged.is_empty() {
                true => "with no weighed evidence".to_owned(),
                false => format!("in {}", judged.join(", ")),
            };
            r.notes.push(format!(
                "these files were judged {judged}; this run's environment, {}, was not checked. \
                 A verdict is final for its contract and files: to judge another environment, \
                 give it its own contract `thread`.",
                opts.env
            ));
        }
        return Ok(r);
    }

    let c = &p.contract;
    // Each check runs once, however many obligations it proves.
    let mut outcomes: BTreeMap<&str, Outcome> = BTreeMap::new();
    for o in &c.obligations {
        if !outcomes.contains_key(o.check.as_str()) {
            let outcome = check::run(c.check(&o.check)?, &p.dir, opts.echo).await;
            outcomes.insert(&o.check, outcome);
        }
    }
    let could_not_run: Vec<String> = outcomes
        .iter()
        .filter_map(|(id, o)| match o {
            Outcome::CouldNotRun { reason } => Some(format!("`{id}` ({reason})")),
            _ => None,
        })
        .collect();
    if !could_not_run.is_empty() {
        return Err(Error::Local(format!(
            "could not run {}. Nothing was recorded for these files; fix the cause and run again.",
            could_not_run.join(", ")
        )));
    }
    let after = artifact::digest(&p.dir, opts.source)?;
    if after.digest != artifact.digest {
        return Err(Error::Local(format!(
            "the checks changed the files they were judging, so their evidence would not \
             describe one artifact. Changed: {}. Keep check output out of the project (in \
             git, ignore it), then run again.",
            artifact::changed(&artifact, &after).join(", ")
        )));
    }

    let attempt_id = attempt_id(contract.id, &artifact.digest, &opts.env);
    // A conflict means an earlier run that stopped part-way registered it.
    api.post(
        "/v1/attempts",
        &json!({
            "id": attempt_id, "thread_id": c.thread, "contract_id": contract.id,
            "tenant_id": c.tenant, "project_id": c.project,
            "principal_issuer": ISSUER, "principal_subject": RUNNER,
            "environment_id": opts.env, "input_artifact_digest": artifact.digest,
        }),
        "recording the attempt",
    )
    .await?;
    for o in &c.obligations {
        let observation = outcomes[o.check.as_str()]
            .observation()
            .expect("checks that could not run returned above");
        let body = json!({
            "contract_id": contract.id, "obligation_id": o.id, "attempt_id": attempt_id,
            "artifact_digest": artifact.digest, "environment_id": opts.env,
            "procedure_id": o.check, "producer_identity": RUNNER,
            "tenant_id": c.tenant, "principal_issuer": ISSUER, "principal_subject": RUNNER,
            "observation": observation, "collection_status": "complete",
            "artifact_match": true, "artifact_kind": artifact.kind_name(),
        });
        if let Written::Conflict(message) = api
            .post("/v1/evidence", &body, "attaching evidence")
            .await?
        {
            return Err(Error::Api {
                what: "attaching evidence",
                status: 409,
                message,
            });
        }
    }
    // A conflict means another run issued it first; it is read back below.
    api.post(
        "/v1/verdicts",
        &json!({
            "tenant": c.tenant, "project": c.project, "thread": c.thread, "version": c.version,
            "artifact_digest": artifact.digest, "environment_id": opts.env, "runner_id": RUNNER,
            "principal_issuer": ISSUER, "principal_subject": RUNNER,
        }),
        "issuing the verdict",
    )
    .await?;
    let record = get_verdict(api, p, &artifact.digest)
        .await?
        .ok_or_else(|| Error::Protocol {
            what: "issuing the verdict",
            detail: "the verdict was issued but cannot be read back".into(),
        })?;
    report(api, record, contract, artifact, Origin::Ran).await
}

/// The stored verdict for the project's current files, if there is one.
pub async fn show(api: &Api, p: &Project, source: Source) -> Result<Option<Report>> {
    let Some(contract) = get_contract(api, p).await? else {
        return Ok(None);
    };
    let artifact = artifact::digest(&p.dir, source)?;
    let Some(record) = get_verdict(api, p, &artifact.digest).await? else {
        return Ok(None);
    };
    let mut r = report(api, record, contract, artifact, Origin::Shown).await?;
    if !p.contract.matches(&r.contract) {
        r.notes.push(format!(
            "{FILE} differs from the frozen v{}; this shows what was judged.",
            r.contract.contract.key.version
        ));
    }
    Ok(Some(r))
}

/// One attempt per contract, artifact and environment.
fn attempt_id(contract_id: i64, digest: &str, env: &str) -> String {
    let h = Sha256::digest(format!("{contract_id}\0{digest}\0{env}"));
    format!("att-{}", &hex::encode(h)[..24])
}

/// Freeze the contract, or confirm the frozen one is identical.
async fn ensure_frozen(api: &Api, p: &Project) -> Result<StoredContract> {
    let c = &p.contract;
    // A conflict means it is already frozen; it is compared below.
    api.post("/v1/contracts", &c.freeze_body(), "freezing the contract")
        .await?;
    let stored = get_contract(api, p).await?.ok_or_else(|| Error::Protocol {
        what: "freezing the contract",
        detail: "the service accepted the contract but cannot find it".into(),
    })?;
    if !c.matches(&stored) {
        return Err(Error::Usage(format!(
            "{}/{}/{} v{} is already frozen with different checks, obligations or \
             decision_refs. A frozen contract never changes: bump `version` in {FILE} to \
             freeze this one.",
            c.tenant, c.project, c.thread, c.version
        )));
    }
    Ok(stored)
}

async fn get_contract(api: &Api, p: &Project) -> Result<Option<StoredContract>> {
    let what = "reading the contract";
    let path = format!("/v1/contracts{}", p.contract.key_path());
    match api.get(&path, what).await? {
        Some(v) => parse(&v, what).map(Some),
        None => Ok(None),
    }
}

async fn get_verdict(api: &Api, p: &Project, digest: &str) -> Result<Option<Value>> {
    let path = format!("/v1/verdicts{}/{}", p.contract.key_path(), segment(digest));
    api.get(&path, "reading the verdict").await
}

/// Check the records against each other and build the report.
async fn report(
    api: &Api,
    record: Value,
    contract: StoredContract,
    artifact: Artifact,
    origin: Origin,
) -> Result<Report> {
    let what = "reading the verdict";
    let bad = |detail: String| Error::Protocol { what, detail };
    let verdict: StoredVerdict = parse(&record, what)?;
    let decision: Decision = parse(&json!(verdict.verdict.decision), what)?;
    if verdict.verdict.contract_id != contract.id
        || verdict.verdict.artifact_digest != artifact.digest
    {
        return Err(bad("the verdict is for another contract or artifact".into()));
    }
    let obligations: Vec<Obligation> = parse(&contract.obligations, "reading the contract")?;

    let path = format!(
        "/v1/evidence?tenant={}&contract={}&artifact={}",
        segment(&contract.contract.key.tenant),
        contract.id,
        segment(&artifact.digest)
    );
    let listed = api
        .get(&path, "listing evidence")
        .await?
        .ok_or_else(|| bad("the evidence list is missing".into()))?;
    let listed: Vec<StoredEvidence> = parse(&listed, "listing evidence")?;

    let mut judged = Vec::with_capacity(verdict.verdict.obligations.len());
    let mut cited = BTreeSet::new();
    for row in &verdict.verdict.obligations {
        let obligation = obligations
            .iter()
            .find(|o| o.id == row.obligation_id)
            .cloned()
            .ok_or_else(|| {
                bad(format!(
                    "obligation `{}` is not in the frozen contract",
                    row.obligation_id
                ))
            })?;
        for id in &row.evidence_ids {
            if !listed.iter().any(|e| e.id == *id) {
                return Err(bad(format!("evidence #{id} it cites cannot be found")));
            }
            cited.insert(*id);
        }
        judged.push(Judged {
            obligation,
            state: parse(&json!(row.state), what)?,
            evidence_ids: row.evidence_ids.clone(),
        });
    }
    let mut evidence: Vec<StoredEvidence> = listed
        .into_iter()
        .filter(|e| cited.contains(&e.id))
        .collect();
    evidence.sort_by_key(|e| e.id);
    Ok(Report {
        record,
        verdict,
        decision,
        contract,
        judged,
        evidence,
        artifact,
        origin,
        notes: Vec::new(),
    })
}
