//! What happened to accepted work afterwards, and the Boomerang Rate.
//!
//! An outcome labels an accepted verdict as a `boomerang` (the work had to be
//! corrected) or `clean` (it was looked at later and held). People record
//! them with `POST /v1/outcomes`; a trace correction marked as coming after
//! acceptance records one by itself (see [`Linker`]).

use crate::{error::ApiError, request_id::RequestId, AppState};
use axum::extract::{Query, State};
use axum::{Extension, Json};
use chrono::{DateTime, Duration, Utc};
use oss_verdict_store::{
    group_attempts, AttemptGroup, AttemptLabel, FactStore, NewOutcome, OutcomeLabel, OutcomeSource,
    Store, StoreError, StoredOutcome, TraceCorrection,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The body of `POST /v1/outcomes`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordOutcome {
    pub tenant: String,
    pub verdict_id: i64,
    /// An explicitly identified repair. Store its reference in cites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected_by: Option<i64>,
    pub label: OutcomeLabel,
    #[serde(default)]
    pub cites: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    pub principal_issuer: String,
    pub principal_subject: String,
}

/// `POST /v1/outcomes`: label an accepted verdict. A verdict the organization
/// does not have is a 404; only accepted work can come back, so a verdict
/// that did not accept is a 400.
pub async fn record(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    body: Result<Json<RecordOutcome>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<StoredOutcome>, ApiError> {
    let req = ApiError::body(body, &rid.0)?;
    if req.tenant.trim().is_empty() {
        return Err(ApiError::bad_request("`tenant` is required", &rid.0));
    }
    let err = |e| ApiError::from_store(e, &rid.0);
    let Some(v) = st
        .store
        .get_verdict_by_id(&req.tenant, req.verdict_id)
        .await
        .map_err(err)?
    else {
        return Err(ApiError::not_found(
            format!("no verdict {} in {}", req.verdict_id, req.tenant),
            &rid.0,
        ));
    };
    if !v.verdict.accepted() {
        return Err(ApiError::bad_request(
            format!(
                "verdict {} decided {}: only accepted work has outcomes",
                v.id, v.verdict.decision
            ),
            &rid.0,
        ));
    }
    let outcome = NewOutcome {
        tenant_id: req.tenant,
        verdict_id: req.verdict_id,
        label: req.label,
        source: OutcomeSource::Manual,
        cites: req.cites,
        note: req.note,
        trace_event_id: None,
        principal_issuer: req.principal_issuer,
        principal_subject: req.principal_subject,
    };
    let stored = if let Some(id) = req.corrected_by {
        if outcome.label != OutcomeLabel::Boomerang || outcome.cites.is_some() {
            return Err(ApiError::bad_request(
                "corrected_by requires a boomerang without a separate citation",
                &rid.0,
            ));
        }
        // Preserve the tenant-scoped 404. Only the store decides whether
        // these verdicts are still eligible when the link is written.
        if st
            .store
            .get_verdict_by_id(&outcome.tenant_id, id)
            .await
            .map_err(err)?
            .is_none()
        {
            return Err(ApiError::not_found("no such correction verdict", &rid.0));
        }
        st.store
            .declare_repair(outcome, id)
            .await
            .map_err(|e| match e {
                StoreError::Conflict(m) => ApiError::bad_request(m, &rid.0),
                other => err(other),
            })?
    } else {
        st.store.insert_outcome(outcome).await.map_err(err)?
    };
    Ok(Json(stored))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuery {
    pub tenant: Option<String>,
    pub verdict: Option<String>,
}

/// `GET /v1/outcomes?tenant=T&verdict=ID`: one verdict's outcomes, oldest
/// first. A verdict this organization does not have is a 404.
pub async fn list(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    query: Result<Query<ListQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Vec<StoredOutcome>>, ApiError> {
    let bad = |m: &str| ApiError::bad_request(m, &rid.0);
    let Query(q) = query.map_err(|e| bad(&e.body_text()))?;
    let tenant = required(q.tenant, "tenant").map_err(|m| bad(&m))?;
    let verdict = whole(q.verdict.as_deref(), "verdict")
        .map_err(|m| bad(&m))?
        .ok_or_else(|| bad("`verdict` is required"))?;
    let err = |e| ApiError::from_store(e, &rid.0);
    if st
        .store
        .get_verdict_by_id(&tenant, verdict)
        .await
        .map_err(err)?
        .is_none()
    {
        return Err(ApiError::not_found(
            format!("no verdict {verdict} in {tenant}"),
            &rid.0,
        ));
    }
    let out = st
        .store
        .outcomes_for_verdict(&tenant, verdict)
        .await
        .map_err(err)?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateQuery {
    pub tenant: Option<String>,
    pub last: Option<String>,
    pub window_days: Option<String>,
}

/// Default size of each sample.
const DEFAULT_LAST: i64 = 50;
/// Default minimum age for the windowed sample.
const DEFAULT_WINDOW_DAYS: i64 = 7;

/// The Boomerang Rate for the latest eligible acceptances. One piece
/// of work is one set of files accepted under one contract, in however many
/// environments.
#[derive(Debug, Serialize, Deserialize)]
pub struct BoomerangRate {
    pub tenant: String,
    pub last: i64,
    pub window_days: i64,
    /// Accepted file sets old enough to count (at most `last`).
    pub observed: i64,
    /// Of those, how many came back.
    pub boomerangs: i64,
    /// `boomerangs / observed`; null when nothing is old enough yet.
    pub rate: Option<f64>,
    /// Accepted work still inside its window.
    pub pending: i64,
    /// Of `pending`, the work that already came back.
    pub came_back: i64,
    /// For each observed piece that came back, newest first, the first of
    /// its verdicts that carries a boomerang.
    pub boomerang_verdict_ids: Vec<i64>,
    /// Whether this service turns trace corrections into boomerangs itself.
    /// Boomerangs another service linked in the same store count either way.
    pub traces_linked: bool,
    /// Newest work without an age filter. Absent on older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub so_far: Option<SoFar>,
    /// Independent of --last, --window-days and later verdict revisions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<oss_verdict_store::CorrectionHistory>,
    /// Older services return only the lifetime boomerang counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUp>,
}

/// Durations in whole seconds, measured from each file set's acceptance.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgeRange {
    pub min: i64,
    pub max: i64,
}

impl AgeRange {
    fn include(range: &mut Option<Self>, elapsed: Duration) {
        let secs = elapsed.num_seconds().max(0);
        let r = range.get_or_insert(Self {
            min: secs,
            max: secs,
        });
        r.min = r.min.min(secs);
        r.max = r.max.max(secs);
    }
}

/// Current outcomes for the newest file sets without a minimum age.
/// A clean check is dated evidence, not continuous observation.
#[derive(Debug, Serialize, Deserialize)]
pub struct SoFar {
    pub accepted: i64,
    pub corrected: i64,
    pub checked_clean: i64,
    pub unknown: i64,
    /// Fraction with a recorded correction. Missing reports never prove success.
    pub rate: Option<f64>,
    pub corrected_per_10000: Option<f64>,
    pub coverage: Option<f64>,
    pub age_seconds: Option<AgeRange>,
    /// Age at the last clean report, only for work without a correction.
    pub clean_after_seconds: Option<AgeRange>,
    /// Age at the first correction for work that came back.
    pub corrected_after_seconds: Option<AgeRange>,
    pub boomerang_verdict_ids: Vec<i64>,
}

impl SoFar {
    fn count(accepts: &[oss_verdict_store::ObservedAccept], now: DateTime<Utc>) -> Self {
        let mut age_seconds = None;
        let mut clean_after_seconds = None;
        let mut corrected_after_seconds = None;
        let mut boomerang_verdict_ids = Vec::new();
        for a in accepts {
            AgeRange::include(&mut age_seconds, now - a.first_at);
            if let Some(at) = a.corrected_at {
                AgeRange::include(&mut corrected_after_seconds, at - a.first_at);
                if let Some(id) = a.boomerang_verdict_id {
                    boomerang_verdict_ids.push(id);
                }
            } else if let Some(at) = a.clean_at.filter(|at| *at >= a.first_at) {
                AgeRange::include(&mut clean_after_seconds, at - a.first_at);
            }
        }
        let all = FollowUp::count(accepts, 0);
        let accepted = accepts.len() as i64;
        let rate = (accepted > 0).then(|| all.corrected as f64 / accepted as f64);
        Self {
            accepted,
            corrected: all.corrected,
            checked_clean: all.held,
            unknown: all.unknown,
            rate,
            corrected_per_10000: rate.map(|share| share * 10_000.0),
            coverage: all.coverage,
            age_seconds,
            clean_after_seconds,
            corrected_after_seconds,
            boomerang_verdict_ids,
        }
    }
}

/// Outcome reports for the selected horizon. Absence of a correction
/// cannot establish that a piece of work held.
#[derive(Debug, Serialize, Deserialize)]
pub struct FollowUp {
    pub held: i64,
    pub corrected: i64,
    pub unknown: i64,
    pub coverage: Option<f64>,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
}

impl FollowUp {
    fn count(accepts: &[oss_verdict_store::ObservedAccept], days: i64) -> Self {
        let (mut corrected, mut held) = (0, 0);
        for a in accepts {
            let end = a.first_at + Duration::days(days);
            // A zero-day window means all records to date.
            if a.corrected_at.is_some_and(|at| days == 0 || at <= end) {
                corrected += 1;
            } else if a.clean_at.is_some_and(|at| at >= end) {
                held += 1;
            }
        }
        let n = accepts.len() as i64;
        let fraction = |v: i64| (n > 0).then(|| v as f64 / n as f64);
        Self {
            held,
            corrected,
            unknown: n - held - corrected,
            coverage: fraction(held + corrected),
            lower: fraction(held),
            upper: fraction(n - corrected),
        }
    }
}

#[cfg(test)]
mod follow_up_tests {
    use super::*;
    use oss_verdict_store::ObservedAccept;

    #[test]
    fn only_age_advances_without_a_new_report() {
        let now = Utc::now();
        let item = |id, days, clean: Option<i64>, back: Option<i64>| {
            let first_at = now - Duration::days(days);
            ObservedAccept {
                first_at,
                first_verdict_id: id,
                corrected_at: back.map(|d| first_at + Duration::days(d)),
                clean_at: clean.map(|d| first_at + Duration::days(d)),
                boomerang_verdict_id: back.map(|_| id),
            }
        };
        let items = [
            item(3, 0, None, None),
            item(2, 5, Some(2), None),
            item(1, 9, Some(8), Some(3)),
        ];
        let first = SoFar::count(&items, now);
        let later = SoFar::count(&items, now + Duration::days(45));
        assert_eq!(
            (
                first.accepted,
                first.checked_clean,
                first.corrected,
                first.unknown
            ),
            (3, 1, 1, 1)
        );
        assert_eq!(
            first.age_seconds,
            Some(AgeRange {
                min: 0,
                max: 9 * 86400
            })
        );
        assert_eq!(
            later.age_seconds,
            Some(AgeRange {
                min: 45 * 86400,
                max: 54 * 86400
            })
        );
        assert_eq!(
            first.clean_after_seconds,
            Some(AgeRange {
                min: 2 * 86400,
                max: 2 * 86400
            })
        );
        assert_eq!(later.clean_after_seconds, first.clean_after_seconds);
        assert_eq!(
            later.corrected_after_seconds,
            Some(AgeRange {
                min: 3 * 86400,
                max: 3 * 86400
            })
        );
        assert_eq!(first.rate, Some(1.0 / 3.0));
        assert_eq!(later.coverage, Some(2.0 / 3.0));
        assert_eq!(later.rate, first.rate);
        assert_eq!(later.boomerang_verdict_ids, vec![1]);
        assert_eq!(
            SoFar::count(&[item(1, 0, None, None)], now - Duration::seconds(1))
                .age_seconds
                .unwrap()
                .min,
            0
        );
    }

    #[test]
    fn the_horizon_is_inclusive_and_requires_a_real_follow_up() {
        let start = Utc::now() - Duration::days(60);
        let sample = |back: Option<i64>, clean: Option<i64>| {
            let at = |d| start + Duration::days(d);
            ObservedAccept {
                first_at: start,
                first_verdict_id: 1,
                boomerang_verdict_id: back.map(|_| 1),
                corrected_at: back.map(at),
                clean_at: clean.map(at),
            }
        };
        let records = [
            sample(None, None),
            sample(None, Some(29)),
            sample(None, Some(30)),
            sample(Some(30), Some(32)),
            sample(Some(31), None),
            sample(Some(31), Some(30)),
        ];
        let m = FollowUp::count(&records, 30);
        assert_eq!((m.held, m.corrected, m.unknown), (2, 1, 3));
        assert_eq!(
            (m.lower, m.upper, m.coverage),
            (Some(2. / 6.), Some(5. / 6.), Some(0.5))
        );
        let all = FollowUp::count(&records, 0);
        assert_eq!((all.held, all.corrected, all.unknown), (2, 3, 1));
        let empty = FollowUp::count(&[], 7);
        assert_eq!(
            (empty.lower, empty.upper, empty.coverage),
            (None, None, None)
        );
    }
}

/// `GET /v1/metrics/boomerang-rate?tenant=T[&last=50][&window_days=7]`: of
/// the latest `last` pieces of accepted work whose first accept is at least
/// `window_days` old, the share with at least one boomerang.
pub async fn boomerang_rate(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    query: Result<Query<RateQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<BoomerangRate>, ApiError> {
    let bad = |m: &str| ApiError::bad_request(m, &rid.0);
    let Query(q) = query.map_err(|e| bad(&e.body_text()))?;
    let tenant = required(q.tenant, "tenant").map_err(|m| bad(&m))?;
    let last = whole(q.last.as_deref(), "last")
        .map_err(|m| bad(&m))?
        .unwrap_or(DEFAULT_LAST);
    if !(1..=1000).contains(&last) {
        return Err(bad("`last` must be from 1 to 1000"));
    }
    let window_days = whole(q.window_days.as_deref(), "window_days")
        .map_err(|m| bad(&m))?
        .unwrap_or(DEFAULT_WINDOW_DAYS);
    if window_days > 3650 {
        return Err(bad("`window_days` must be at most 3650"));
    }
    let now = Utc::now();
    let observed_before = now - Duration::days(window_days);
    let o = st
        .store
        .observed_accepts(&tenant, observed_before, last as u32)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    let observed = o.accepts.len() as i64;
    let boomerang_verdict_ids: Vec<i64> = o
        .accepts
        .iter()
        .filter_map(|a| a.boomerang_verdict_id)
        .collect();
    let boomerangs = boomerang_verdict_ids.len() as i64;
    let history = st
        .store
        .correction_history(&tenant)
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(BoomerangRate {
        so_far: Some(SoFar::count(&o.latest, now)),
        history: Some(history),
        tenant,
        last,
        window_days,
        observed,
        boomerangs,
        rate: (observed > 0).then(|| boomerangs as f64 / observed as f64),
        pending: o.pending,
        came_back: o.came_back,
        boomerang_verdict_ids,
        traces_linked: st.feed.is_some(),
        follow_up: Some(FollowUp::count(&o.accepts, window_days)),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptsQuery {
    pub tenant: Option<String>,
    pub by: Option<String>,
    pub since_days: Option<String>,
}

/// How far back the attempts view reads, by default.
pub const DEFAULT_SINCE_DAYS: i64 = 30;

/// The attempts started in the last `since_days`, grouped by one label.
#[derive(Debug, Serialize, Deserialize)]
pub struct AttemptsBy {
    /// `model`, `harness` or `kind`.
    pub by: AttemptLabel,
    pub since_days: i64,
    /// One group per value of the label, ordered by value, with the attempts
    /// that have none last, as `(none)`.
    pub groups: Vec<AttemptGroup>,
}

/// `GET /v1/metrics/attempts?tenant=T&by=model|harness|kind[&since_days=30]`:
/// for each value of the label, the attempts started in the last
/// `since_days`, how many of them a verdict accepted or rejected, how many
/// accepted ones came back, and their total cost and duration.
pub async fn attempts_by(
    State(st): State<AppState>,
    Extension(rid): Extension<RequestId>,
    query: Result<Query<AttemptsQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<AttemptsBy>, ApiError> {
    let bad = |m: &str| ApiError::bad_request(m, &rid.0);
    let Query(q) = query.map_err(|e| bad(&e.body_text()))?;
    let tenant = required(q.tenant, "tenant").map_err(|m| bad(&m))?;
    let by = required(q.by, "by").map_err(|m| bad(&m))?;
    let by =
        AttemptLabel::parse(&by).ok_or_else(|| bad("`by` must be `model`, `harness` or `kind`"))?;
    let since_days = whole(q.since_days.as_deref(), "since_days")
        .map_err(|m| bad(&m))?
        .unwrap_or(DEFAULT_SINCE_DAYS);
    if !(1..=3650).contains(&since_days) {
        return Err(bad("`since_days` must be from 1 to 3650"));
    }
    let tallies = st
        .store
        .attempt_tallies(&tenant, Utc::now() - Duration::days(since_days))
        .await
        .map_err(|e| ApiError::from_store(e, &rid.0))?;
    Ok(Json(AttemptsBy {
        by,
        since_days,
        groups: group_attempts(&tallies, by),
    }))
}

fn required(v: Option<String>, name: &str) -> Result<String, String> {
    v.filter(|t| !t.trim().is_empty())
        .ok_or_else(|| format!("`{name}` is required"))
}

/// A whole number written as plain digits, or `None` when absent.
fn whole(v: Option<&str>, name: &str) -> Result<Option<i64>, String> {
    match v {
        None => Ok(None),
        Some(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s
            .parse()
            .map(Some)
            .map_err(|_| format!("`{name}` is too large")),
        Some(_) => Err(format!("`{name}` must be a whole number")),
    }
}

/// Who records the outcomes that traces produce.
pub const TRACE_PRINCIPAL: (&str, &str) = ("oss-verdict-server", "trace");

/// How far back each pass re-reads corrections, by the store's clock, so an
/// event stamped before the newest one read, but committed after that read,
/// is not missed.
const REREAD: Duration = Duration::seconds(60);

/// Turns trace corrections into boomerangs.
///
/// A correction marked as coming after acceptance is a boomerang on the
/// latest accepted verdict, issued at or before the correction, for files
/// that an attempt recorded on the correction's trace thread gave evidence
/// for (see `oss-verdict run --trace-thread`). Each pass reads the
/// corrections stored since the last one, less a minute, and handles each
/// once per service run: recorded, or reported as unlinked with the reason.
/// A thread that matches accepted work in more than one organization links
/// nothing. The correction's time is the emitter's clock and `issued_at` the
/// store's, so clock skew between them can move or lose a link.
#[derive(Debug, Default)]
pub struct Linker {
    since: Option<DateTime<Utc>>,
    /// Corrections already handled, with when the store first saw them.
    handled: HashMap<String, DateTime<Utc>>,
    /// What the current pass has done so far.
    report: LinkReport,
}

/// What one pass did.
#[derive(Debug, Default)]
pub struct LinkReport {
    pub recorded: Vec<Linked>,
    pub unlinked: Vec<Unlinked>,
}

/// A correction recorded as a boomerang.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    pub event_id: String,
    pub tenant_id: String,
    pub verdict_id: i64,
}

/// A correction that could not be linked, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlinked {
    pub event_id: String,
    pub thread_id: String,
    pub reason: String,
}

impl Linker {
    /// One pass. Any store error stops it, and the correction it was on is
    /// tried again by the next pass; what it did before that is kept for
    /// [`Linker::take_report`].
    pub async fn pass(
        &mut self,
        store: &dyn Store,
        facts: &dyn FactStore,
    ) -> Result<LinkReport, StoreError> {
        let corrections = facts.corrections_after_acceptance(self.since).await?;
        let mut newest = None;
        for c in corrections {
            newest = newest.max(Some(c.seen_at));
            if self.handled.contains_key(&c.event_id) {
                continue;
            }
            match link(store, &c).await {
                Ok(Some(v)) => self.report.recorded.push(Linked {
                    event_id: c.event_id.clone(),
                    tenant_id: v.tenant_id,
                    verdict_id: v.verdict_id,
                }),
                Ok(None) => {}
                Err(Fault::Store(e)) => return Err(e),
                Err(Fault::Unlinked(reason)) => self.report.unlinked.push(Unlinked {
                    event_id: c.event_id.clone(),
                    thread_id: c.thread_id.clone(),
                    reason,
                }),
            }
            self.handled.insert(c.event_id, c.seen_at);
        }
        // The read position only moves forward.
        if let Some(n) = newest {
            let since = self.since.max(Some(n - REREAD));
            if let Some(t) = since {
                self.handled.retain(|_, seen| *seen >= t);
            }
            self.since = since;
        }
        Ok(self.take_report())
    }

    /// What the last pass did before it failed or was stopped.
    pub fn take_report(&mut self) -> LinkReport {
        std::mem::take(&mut self.report)
    }
}

enum Fault {
    Store(StoreError),
    Unlinked(String),
}

/// Record one correction: the verdict it was recorded on, or `None` when it
/// already was.
async fn link(
    store: &dyn Store,
    c: &TraceCorrection,
) -> Result<Option<oss_verdict_store::TraceAccept>, Fault> {
    let at = DateTime::<Utc>::from_timestamp_nanos(c.time_unix_nano);
    // The newest match in each of at most two organizations: enough to tell
    // one from several.
    let found = store
        .accepts_from_trace_thread(&c.thread_id, at, 2)
        .await
        .map_err(Fault::Store)?;
    let Some(v) = found.first().cloned() else {
        return Err(Fault::Unlinked(format!(
            "no accepted work from an attempt on thread {} before the correction; \
             runs record their thread with `oss-verdict run --trace-thread`",
            c.thread_id
        )));
    };
    if found.len() > 1 {
        return Err(Fault::Unlinked(format!(
            "thread {} has accepted work in more than one organization; record the \
             outcome by hand with `oss-verdict outcome VERDICT boomerang`",
            c.thread_id
        )));
    }
    let outcome = NewOutcome {
        tenant_id: v.tenant_id.clone(),
        verdict_id: v.verdict_id,
        label: OutcomeLabel::Boomerang,
        source: OutcomeSource::Trace,
        cites: c.cites.clone(),
        note: None,
        trace_event_id: Some(c.event_id.clone()),
        principal_issuer: TRACE_PRINCIPAL.0.into(),
        principal_subject: TRACE_PRINCIPAL.1.into(),
    };
    match store.insert_outcome(outcome).await {
        Ok(_) => Ok(Some(v)),
        // A conflict is "already recorded" only if this event's outcome is
        // there; any other conflict is a store fault, tried again next pass.
        Err(StoreError::Conflict(m)) => {
            let there = store
                .outcomes_for_verdict(&v.tenant_id, v.verdict_id)
                .await
                .map_err(Fault::Store)?
                .iter()
                .any(|o| o.outcome.trace_event_id.as_deref() == Some(c.event_id.as_str()));
            if there {
                Ok(None)
            } else {
                Err(Fault::Store(StoreError::Conflict(m)))
            }
        }
        Err(e) => Err(Fault::Store(e)),
    }
}
