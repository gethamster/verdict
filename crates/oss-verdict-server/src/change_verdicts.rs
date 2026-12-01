//! Read verdicts recorded for an exact change revision and their evidence.
use crate::{
    error::ApiError,
    request_id::RequestId,
    verdicts::{assemble_report, VerdictReport},
    AppState,
};
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use oss_verdict_store::ChangeVerdict;

pub async fn get(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    Path((tenant, project, thread, repository, head)): Path<(
        String,
        String,
        String,
        String,
        String,
    )>,
) -> Result<Json<Vec<VerdictReport>>, ApiError> {
    let binding = ChangeVerdict {
        tenant_id: tenant.clone(),
        project_id: project,
        thread_id: thread,
        repository_id: repository,
        head_sha: head,
    };
    let ids = st
        .store
        .change_verdicts(&binding)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    let mut verdicts: Vec<oss_verdict_store::StoredVerdict> = Vec::new();
    for id in ids {
        let v = st
            .store
            .get_verdict_by_id(&tenant, id)
            .await
            .map_err(|e| ApiError::from_store(e, &rid.0))?
            .ok_or_else(|| ApiError::corrupt("change verdict", "missing verdict", &rid.0))?;
        if let Some(existing) = verdicts.iter_mut().find(|old| {
            old.verdict.contract_id == v.verdict.contract_id
                && old.verdict.artifact_digest == v.verdict.artifact_digest
                && old.verdict.environment_id == v.verdict.environment_id
                && old.verdict.evaluator_version == v.verdict.evaluator_version
        }) {
            if v.revision > existing.revision {
                *existing = v;
            }
        } else {
            verdicts.push(v);
        }
    }
    let mut reports = Vec::new();
    for verdict in verdicts {
        reports.push(assemble_report(&st, &rid.0, &tenant, verdict).await?);
    }
    Ok(Json(reports))
}
