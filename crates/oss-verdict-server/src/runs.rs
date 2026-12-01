//! `POST /v1/runs` — record a whole run in one request: its attempt, the
//! evidence its checks produced and the verdict, stored in one transaction,
//! so a run leaves all of it or none of it. The verdict weighs only the
//! evidence this request carries, never evidence stored earlier for the same
//! artifact, by the rules `POST /v1/verdicts` uses.
//!
//! What the three records share (the contract, the artifact, the
//! environment and the principal) is given once, at the top of the body, so
//! they cannot disagree; the attempt and each piece of evidence carry only
//! what is their own, and any other field in them is a 400. If the verdict
//! already exists, nothing is stored and the reply is the 409 that
//! `POST /v1/verdicts` gives.
//!
//! A run may instead redo the verdict, with `"redo": {"revises": ID,
//! "reason": "..."}`: its verdict is stored as the next revision, replacing
//! verdict ID, which must be the newest for these files and environment.
//! When it is not (another run redid it first, or there is none), nothing is
//! stored and the reply is a 409. With credentials, a redo also needs
//! `verdict:redo`.

use crate::verdicts::{contract_to_judge, new_verdict, weigh, IssueVerdictRequest, Weighed};
use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::{extract::State, Extension, Json};
use oss_verdict_store::{
    AttemptWork, ContractKey, NewArtifact, NewAttempt, NewEvidence, NewRun, Redo, StoredRun,
};
use serde::{Deserialize, Serialize};

fn default_artifact_kind() -> String {
    "artifact".to_string()
}

#[derive(Debug, Deserialize, Serialize)]
pub struct RecordRunRequest {
    pub tenant: String,
    pub project: String,
    pub thread: String,
    pub version: u32,
    /// The exact artifact the run judged: the attempt's input, what every
    /// piece of evidence is about and what the verdict binds to.
    pub artifact_digest: String,
    /// The environment the checks ran in, for all three records.
    pub environment_id: String,
    /// Who made the run, for all three records. With credentials, the
    /// authentication layer has already set it to the caller's (see
    /// [`crate::auth`]).
    pub principal_issuer: String,
    pub principal_subject: String,
    pub attempt: RunAttempt,
    /// Exact Source change revision being judged, when this is a delivery run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<RunChange>,
    /// Descriptor for the artifact, used to register it on first reference.
    #[serde(default = "default_artifact_kind")]
    pub artifact_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_ref: Option<String>,
    /// The run's evidence, stored in this order. It is all the verdict
    /// weighs.
    pub evidence: Vec<RunEvidence>,
    pub runner_id: String,
    #[serde(default)]
    pub limitations: Vec<String>,
    /// Redo the verdict these files already have in this environment: the
    /// id of that verdict, which must be the newest, and why. Left out, the
    /// run is for files not judged yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redo: Option<Redo>,
}

/// The Source identity supplied by the trusted run controller.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunChange {
    pub project: String,
    pub thread: String,
    pub repository: String,
    pub head: String,
}

/// The attempt's own fields; the rest come from the top of the request.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunAttempt {
    pub id: String,
    /// The thread the attempt is recorded on, such as an agent's trace
    /// thread; the contract's thread when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_settings: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolset_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shim_policy_version: Option<String>,
    #[serde(default)]
    pub active_shims: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<serde_json::Value>,
    /// The kind of work, such as `fix`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What the attempt cost, in US dollars: a finite number, 0 or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// How long the work took, in seconds: a finite number, 0 or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
}

/// One piece of evidence's own fields; the rest come from the top of the
/// request and from its attempt.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunEvidence {
    pub obligation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procedure_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub procedure_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_run_id: Option<i64>,
    #[serde(default)]
    pub observation: serde_json::Value,
    #[serde(default)]
    pub limitations: Vec<String>,
    pub collection_status: String,
    pub artifact_match: bool,
}

pub async fn record(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<RecordRunRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<StoredRun>, ApiError> {
    let mut req = ApiError::body(body, &rid.0)?;
    let bad = |m: String| ApiError::bad_request(m, &rid.0);
    if let Some(redo) = &req.redo {
        if redo.revises <= 0 {
            return Err(bad(
                "redo.revises must be the id of the verdict to redo, a whole number from 1 up"
                    .into(),
            ));
        }
        if redo.reason.trim().is_empty() {
            return Err(bad("redo.reason must say why the verdict is redone".into()));
        }
    }
    let key = ContractKey {
        tenant: req.tenant.clone(),
        project: req.project.clone(),
        thread: req.thread.clone(),
        version: req.version,
    };
    let (contract_id, obligations) =
        contract_to_judge(&st, &key, &req.environment_id, &rid.0).await?;

    let work = AttemptWork {
        kind: req.attempt.kind,
        cost_usd: req.attempt.cost_usd,
        duration_secs: req.attempt.duration_secs,
    };
    work.validate().map_err(|m| bad(format!("attempt.{m}")))?;
    // The attempt and verdict are stored atomically. The reserved metadata key
    // binds this run to its exact change while retaining model settings.
    const CHANGE_KEY: &str = "_oss_verdict_change";
    if req
        .attempt
        .generation_settings
        .as_ref()
        .and_then(|v| v.as_object())
        .is_some_and(|v| v.contains_key(CHANGE_KEY))
    {
        return Err(bad(
            "attempt.generation_settings contains a reserved key".into()
        ));
    }
    if let Some(change) = &req.change {
        if [
            &change.project,
            &change.thread,
            &change.repository,
            &change.head,
        ]
        .iter()
        .any(|v| v.trim().is_empty())
        {
            return Err(bad("change identity must be complete".into()));
        }
        let mut settings = match req.attempt.generation_settings.take() {
            None => serde_json::Map::new(),
            Some(serde_json::Value::Object(settings)) => settings,
            Some(_) => {
                return Err(bad(
                    "attempt.generation_settings must be an object when change is given".into(),
                ))
            }
        };
        settings.insert(
            CHANGE_KEY.into(),
            serde_json::to_value(change).expect("change serializes"),
        );
        req.attempt.generation_settings = Some(serde_json::Value::Object(settings));
    }
    let attempt = NewAttempt {
        id: req.attempt.id,
        thread_id: req.attempt.thread_id.unwrap_or_else(|| req.thread.clone()),
        contract_id,
        tenant_id: req.tenant.clone(),
        project_id: req.project.clone(),
        principal_issuer: req.principal_issuer.clone(),
        principal_subject: req.principal_subject.clone(),
        model_provider: req.attempt.model_provider,
        model_version: req.attempt.model_version,
        generation_settings: req.attempt.generation_settings,
        toolset_version: req.attempt.toolset_version,
        shim_policy_version: req.attempt.shim_policy_version,
        active_shims: req.attempt.active_shims,
        environment_id: Some(req.environment_id.clone()),
        input_artifact_digest: Some(req.artifact_digest.clone()),
        budget: req.attempt.budget,
    };
    let mut evidence = Vec::with_capacity(req.evidence.len());
    for (at, e) in req.evidence.into_iter().enumerate() {
        let e = NewEvidence {
            contract_id,
            obligation_id: e.obligation_id,
            attempt_id: attempt.id.clone(),
            artifact_digest: req.artifact_digest.clone(),
            environment_id: Some(req.environment_id.clone()),
            procedure_id: e.procedure_id,
            procedure_version: e.procedure_version,
            producer_identity: e.producer_identity,
            tenant_id: req.tenant.clone(),
            principal_issuer: req.principal_issuer.clone(),
            principal_subject: req.principal_subject.clone(),
            check_run_id: e.check_run_id,
            observation: e.observation,
            limitations: e.limitations,
            collection_status: e.collection_status,
            artifact_match: e.artifact_match,
        };
        e.validate()
            .map_err(|m| bad(format!("evidence[{at}]: {m}")))?;
        if !obligations.iter().any(|o| o.id == e.obligation_id) {
            return Err(bad(format!(
                "evidence[{at}]: obligation_id is not an obligation of this contract"
            )));
        }
        evidence.push(e);
    }
    // The artifact is recorded under the attempt's thread.
    let artifact = NewArtifact {
        artifact_digest: req.artifact_digest.clone(),
        kind: req.artifact_kind,
        reference: req.artifact_ref,
        thread_id: attempt.thread_id.clone(),
        tenant_id: req.tenant.clone(),
        principal_issuer: req.principal_issuer.clone(),
        principal_subject: req.principal_subject.clone(),
    };

    let given: Vec<&NewEvidence> = evidence.iter().collect();
    let Weighed {
        decision,
        rows,
        cited,
    } = weigh(&obligations, &given, &req.environment_id, &rid.0)?;
    let verdict = new_verdict(
        IssueVerdictRequest {
            tenant: req.tenant,
            project: req.project,
            thread: req.thread,
            version: req.version,
            artifact_digest: req.artifact_digest,
            environment_id: req.environment_id,
            runner_id: req.runner_id,
            principal_issuer: req.principal_issuer,
            principal_subject: req.principal_subject,
            limitations: req.limitations,
        },
        contract_id,
        decision,
        rows,
    );
    let run = st
        .store
        .record_run(NewRun {
            attempt,
            work,
            artifact,
            evidence,
            verdict,
            weighed: cited,
            redo: req.redo,
        })
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(run))
}
