//! Bind existing verdicts to an exact change revision, and read their evidence.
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
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Bind {
    pub tenant: String,
    pub project: String,
    pub thread: String,
    pub repository: String,
    pub head: String,
    pub verdict_id: i64,
    pub environment_id: String,
}

pub async fn bind(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<Bind>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let b = ApiError::body(body, &rid.0)?;
    if [&b.tenant, &b.project, &b.thread, &b.repository, &b.head]
        .iter()
        .any(|s| s.trim().is_empty())
    {
        return Err(ApiError::bad_request(
            "change identity must be complete",
            &rid.0,
        ));
    }
    let verdict = st
        .store
        .get_verdict_by_id(&b.tenant, b.verdict_id)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?
        .ok_or_else(|| ApiError::not_found("verdict not found", &rid.0))?;
    if verdict.verdict.environment_id != b.environment_id {
        return Err(ApiError::bad_request(
            "environment does not match the verdict",
            &rid.0,
        ));
    }
    let binding = ChangeVerdict {
        tenant_id: b.tenant,
        project_id: b.project,
        thread_id: b.thread,
        repository_id: b.repository,
        head_sha: b.head,
        verdict_id: b.verdict_id,
    };
    st.store
        .bind_change_verdict(&binding)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(serde_json::json!({"recorded":true})))
}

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
        verdict_id: 0,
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
