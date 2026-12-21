//! `verdict freeze`, `run` and `show`.
//!
//! Freezing and judging are separate. `freeze` freezes a contract file before
//! the work. `run` judges the current files against the frozen contract with
//! its frozen checks, and never freezes one itself, except in a throwaway
//! in-memory store (`--store memory`, the demo) where nothing outlives the run.
//!
//! `run` digests the files first. Files that already have a verdict in this
//! environment are not run again, because a verdict stands for its contract,
//! files and environment until it is redone. With [`Options::redo`], the
//! files must already have one: every check runs again, and the verdict is
//! recorded as the next revision of it, which then counts instead (the
//! earlier revisions stay stored). On a service that authenticates, that
//! needs `verdict:redo`.
//! Otherwise every check runs once, except one whose pass is reused (below):
//! one at a time, or, when the contract
//! froze `parallel = true`, several at once (see [`Options::jobs`]), the
//! ones that took longest when last recorded for the contract first.
//! If any check could not run, the others are stopped and nothing about the
//! files is recorded, so fixing the cause and running again works. The same
//! goes, on Linux, when the kernel killed a process for lack of memory while
//! the checks ran (see [`crate::memory`]), whatever they found; when they ran
//! at once, they first all run again, once, one at a time. Then it
//! records, in one request, a fresh attempt, one piece of evidence per
//! obligation, in the contract's order, and the verdict, which weighs only
//! that evidence. The service stores all of it or, when another run issued
//! (or redid) the verdict first, none of it. When the reply is lost, the
//! request is sent again as it was, which stores nothing twice, and the
//! verdict read back is this run's when it names this run's attempt. A service too old to record a run this way
//! is refused before any check runs. How many checks
//! ran at once is recorded with the evidence and, above one, as a limitation
//! of the verdict. With
//! [`Options::fail_fast`], a check behind a mandatory obligation that fails
//! stops the others too; the checks that ended are recorded, and the
//! obligations of the ones that did not have no evidence.
//!
//! A check may declare `inputs`: the files its result depends on, by the
//! contract author's word. `run` digests the part of the files under them
//! ([`Artifact::inputs_digest`]) and records it in the check's observation
//! as `inputs_digest`. A check is not run when the newest evidence recorded
//! for it, for this contract and environment, is a pass with the same
//! `inputs_digest`: the run then records that observation again, as new
//! evidence for these files, with `reused_from` naming the evidence of the
//! run that ran the check, and the verdict has a limitation naming the
//! checks that were not run. So a verdict still weighs only evidence its own
//! run recorded, for every obligation. A check whose inputs cover no file
//! always runs, and the verdict names every input that covers none. A fail is never reused, nor is a pass
//! another caller recorded; a redo, and a run with [`Options::reuse`] off,
//! reuse nothing. [`would_run`] says what a run would do with each check,
//! for `show --checks`.
//!
//! A frozen contract holds the SHA-256 of every file its checks list
//! (`files`). `run` compares them with the project's files before any check
//! runs, and refuses when one differs, so a script a check calls is as fixed
//! as the contract.
//!
//! [`run_all`] judges the files against several contracts, the standing one
//! and the change contracts, one after another: each as `run` does, with its
//! own verdict, after all of them were found frozen and the files digested
//! once.
//!
//! A [`Report`] holds the service's records as it returned them, plus this
//! run's notes. A run *settles* its verdict only when the verdict weighed the
//! evidence this run stored; otherwise (another run issued it first, so this
//! one stored nothing) it is undecided for this run, whatever the verdict
//! says.

use crate::api::{parse, segment, Api, TOKEN_VAR};
use crate::artifact::{self, Artifact, Source, TrackedList};
use crate::check::{self, Outcome, PROCEDURE_VERSION};
use crate::contract::{frozen_checks, Check, Project, Unpinned};
use crate::memory::{self, OomKills};
use crate::progress::{Ending, Limit, Progress};
use crate::tools::Tools;
use crate::{
    exit_code, Error, Result, EXIT_ACCEPT, EXIT_ERROR, EXIT_REJECT, EXIT_UNAVAILABLE,
    EXIT_UNDECIDED,
};
use futures_util::stream::{FuturesUnordered, StreamExt};
use oss_verdict_schema::obligation::Obligation;
use oss_verdict_schema::verdict::{
    compose, obligation_state, Decision, EvidenceView, ObligationOutcome, ObligationState,
    EVALUATOR_VERSION,
};
use oss_verdict_server::runs::{RecordRunRequest, RunAttempt, RunChange, RunEvidence};
use oss_verdict_store::{
    AttemptWork, Redo, StoredContract, StoredEvidence, StoredRun, StoredVerdict,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

/// Who the CLI says produced its evidence and asked for its verdicts.
const RUNNER: &str = "oss-verdict-cli";
const ISSUER: &str = "local";

/// The environment id to use: `env` unless it is missing or blank, then
/// `$OSS_VERDICT_ENV` unless it is unset or blank, then the operating system
/// and architecture. It must be usable as a verdict's environment.
pub fn env_or_default(env: Option<String>) -> Result<String> {
    let nonblank = |s: &String| !s.trim().is_empty();
    let env = env
        .filter(nonblank)
        .or_else(|| std::env::var("OSS_VERDICT_ENV").ok().filter(nonblank))
        .unwrap_or_else(|| format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH));
    match oss_verdict_schema::verdict::environment_id_problem(&env) {
        Some(problem) => Err(Error::Usage(format!("the environment `{env}` {problem}"))),
        None => Ok(env),
    }
}

/// How many checks to run at once, when it is given: `jobs` (from `--jobs`)
/// if given, else `$OSS_VERDICT_JOBS` if set. Either must be a whole number,
/// 1 or more. `None` when neither is, for [`default_jobs`].
pub fn jobs_given(jobs: Option<String>) -> Result<Option<NonZeroUsize>> {
    let (from, value) = match (jobs, std::env::var_os("OSS_VERDICT_JOBS")) {
        (Some(j), _) => ("--jobs", j),
        (None, Some(j)) => ("$OSS_VERDICT_JOBS", j.to_string_lossy().into_owned()),
        (None, None) => return Ok(None),
    };
    value.parse().map(Some).map_err(|_| {
        Error::Usage(format!(
            "{from} takes how many checks to run at once, a whole number from 1 up (1 runs \
             them one at a time), not {value:?}"
        ))
    })
}

/// The memory the default allows each check running at once.
const MEMORY_PER_JOB: u64 = 2 << 30;

/// The number of CPUs this process may use, which follows a container's CPU
/// limit.
pub fn cpus() -> NonZeroUsize {
    std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN)
}

/// The most checks it makes sense to run at once: one per CPU, but no more
/// than one per 2 GiB of the memory this process may use
/// ([`memory::limit`]), and at least one.
pub fn default_jobs() -> NonZeroUsize {
    jobs_for(cpus(), memory::limit())
}

fn jobs_for(cpus: NonZeroUsize, memory: Option<u64>) -> NonZeroUsize {
    let by_memory = memory.map_or(usize::MAX, |m| {
        usize::try_from(m / MEMORY_PER_JOB).unwrap_or(usize::MAX)
    });
    NonZeroUsize::new(cpus.get().min(by_memory)).unwrap_or(NonZeroUsize::MIN)
}

/// Whether to stop at the first fail behind a mandatory obligation:
/// `fail_fast` (from `--fail-fast`, `true` when given without a value) if
/// given, else `$OSS_VERDICT_FAIL_FAST` if set, else off. The flag takes
/// `true` or `false`; the variable `1` or `true`, `0` or `false`.
pub fn fail_fast_or_default(fail_fast: Option<String>) -> Result<bool> {
    on_or_off("--fail-fast", "OSS_VERDICT_FAIL_FAST", fail_fast)
}

/// Whether to show only the output of checks that did not pass: `brief`
/// (from `--brief`, `true` when given without a value) if given, else
/// `$OSS_VERDICT_BRIEF` if set, else off. They take what `--fail-fast` and
/// its variable take.
pub fn brief_or_default(brief: Option<String>) -> Result<bool> {
    on_or_off("--brief", "OSS_VERDICT_BRIEF", brief)
}

/// A switch that is off unless `flag` or the variable `var` turns it on:
/// `given` (the flag's value, `true` when it had none) if given, else the
/// variable if set.
fn on_or_off(flag: &str, var: &str, given: Option<String>) -> Result<bool> {
    if let Some(value) = given {
        return match value.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(Error::Usage(format!(
                "{flag} takes no value or =true (on), or =false (off), not {value:?}"
            ))),
        };
    }
    let Some(value) = std::env::var_os(var) else {
        return Ok(false);
    };
    match value.to_string_lossy().as_ref() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        value => Err(Error::Usage(format!(
            "${var} is 1 or true (on), or 0 or false (off), not {value:?}"
        ))),
    }
}

/// The list of the files the commit tracks, when one is given: read from
/// `file` (from `--tracked-list`) if given, else from the file
/// `$OSS_VERDICT_TRACKED_LIST` names if it is set. An empty name, a file
/// that cannot be read and a line that could leave the judged files are
/// refused.
pub fn tracked_list(file: Option<PathBuf>) -> Result<Option<TrackedList>> {
    let (from, file) = match (file, std::env::var_os("OSS_VERDICT_TRACKED_LIST")) {
        (Some(f), _) => ("--tracked-list", f),
        (None, Some(f)) => ("$OSS_VERDICT_TRACKED_LIST", PathBuf::from(f)),
        (None, None) => return Ok(None),
    };
    if file.as_os_str().is_empty() {
        return Err(Error::Usage(format!(
            "{from} takes the file that lists the files the commit tracks, not an empty name"
        )));
    }
    TrackedList::read(&file).map(Some)
}

/// The most bytes a `--model`, `--harness` or `--kind` label may hold.
const LABEL_MAX: usize = 200;

/// The label given for the work a run judges, when one is: `given` (from
/// `flag`, `--model` or `--harness`) if given, else `$var` unless it is
/// unset or empty. A label is recorded without the whitespace around it, so
/// that ` x ` and `x` are one label; what is left must say something, in at
/// most [`LABEL_MAX`] bytes and with no control character.
pub fn label(flag: &str, var: &str, given: Option<String>) -> Result<Option<String>> {
    let (from, value) = match (given, std::env::var_os(var)) {
        (Some(v), _) => (flag.to_owned(), v),
        (None, Some(v)) if v.is_empty() => return Ok(None),
        (None, Some(v)) => (format!("${var}"), v.to_string_lossy().into_owned()),
        (None, None) => return Ok(None),
    };
    let value = value.trim();
    let problem = if value.is_empty() {
        "is blank".to_owned()
    } else if value.len() > LABEL_MAX {
        format!("is {} bytes long", value.len())
    } else if value.chars().any(char::is_control) {
        "holds a control character".to_owned()
    } else {
        return Ok(Some(value.to_owned()));
    };
    Err(Error::Usage(format!(
        "{from} takes a label of 1 to {LABEL_MAX} bytes with no control characters, and this \
         one {problem}. No check ran and nothing was recorded."
    )))
}

/// The amount given for the work a run judges, when one is: `given` (from
/// `flag`, `--cost-usd` or `--duration-secs`) if given, else `$var` unless it
/// is unset or empty. It must be a finite number, 0 or more, such as `0.25`.
pub fn amount(flag: &str, var: &str, given: Option<String>) -> Result<Option<f64>> {
    let (from, value) = match (given, std::env::var_os(var)) {
        (Some(v), _) => (flag.to_owned(), v),
        (None, Some(v)) if v.is_empty() => return Ok(None),
        (None, Some(v)) => (format!("${var}"), v.to_string_lossy().into_owned()),
        (None, None) => return Ok(None),
    };
    match value.trim().parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 0.0 => Ok(Some(n)),
        _ => Err(Error::Usage(format!(
            "{from} takes a number of 0 or more, such as 0.25, and {value:?} is not one. No \
             check ran and nothing was recorded."
        ))),
    }
}

/// Read an optional change identity supplied by the trusted delivery controller.
pub fn change_from_env() -> Result<Option<RunChange>> {
    let raw = match std::env::var("OSS_VERDICT_CHANGE") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(_) => {
            return Err(Error::Usage(
                "OSS_VERDICT_CHANGE must be UTF-8 JSON. No check ran and nothing was recorded."
                    .into(),
            ))
        }
    };
    let change: RunChange = serde_json::from_str(&raw).map_err(|_| Error::Usage("OSS_VERDICT_CHANGE must be a JSON object with project, thread, repository and head strings. No check ran and nothing was recorded.".into()))?;
    if [
        &change.project,
        &change.thread,
        &change.repository,
        &change.head,
    ]
    .iter()
    .any(|v| v.trim().is_empty())
    {
        return Err(Error::Usage("OSS_VERDICT_CHANGE must name a project, thread, repository and head. No check ran and nothing was recorded.".into()));
    }
    Ok(Some(change))
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The environment id this run's evidence is collected in.
    pub env: String,
    pub change: Option<RunChange>,
    pub source: Source,
    /// The folder that keeps file hashes between runs
    /// ([`crate::cache::default_dir`]), or none to read every file and keep
    /// nothing: as `--no-cache` and a run recorded with `--server` do.
    pub cache: Option<PathBuf>,
    /// The files the commit tracks, for a work tree with no git index
    /// ([`tracked_list`]): judged even when git ignores them.
    pub tracked: Option<TrackedList>,
    /// Show the checks' progress on stderr (see [`crate::progress`]) and
    /// their output as it comes, each line tagged with its check's id.
    pub echo: bool,
    /// With `echo`, show none of the output of a check that passed, and of
    /// one that failed or could not run only its last lines, once it has
    /// ended (see [`check::Show::Failed`]). Without `echo` nothing is shown
    /// either way.
    pub brief: bool,
    /// The most checks to run at once, for a contract frozen with
    /// `parallel = true`; any other runs them one at a time whatever this
    /// says. Those start longest first ([`longest_first`]), the others in
    /// the order the obligations name them; with 1, each ends before the
    /// next starts.
    pub jobs: NonZeroUsize,
    /// `--jobs` or `$OSS_VERDICT_JOBS` gave `jobs`; otherwise it is
    /// [`default_jobs`], which only memory holds below the CPUs.
    pub jobs_given: bool,
    /// Once a check behind a mandatory obligation fails, which rejects
    /// whatever the other checks find, stop the checks still running and
    /// start no more. The verdict names the checks that did not run.
    pub fail_fast: bool,
    /// Freeze the contract if it is not frozen yet. Only for a throwaway
    /// in-memory store.
    pub freeze: bool,
    /// The trace thread of the agent whose work this is (its
    /// `gen_ai.conversation.id` or `verdict.thread.id`), recorded on the
    /// attempt so a later correction in that thread finds this verdict.
    /// `None` records the contract's thread.
    pub trace_thread: Option<String>,
    /// The model that did the work this run judges (from `--model`, see
    /// [`label`]), recorded on the run's attempt as `model_version`.
    pub model: Option<String>,
    /// The harness, the agent tooling, that did the work (from `--harness`),
    /// recorded on the run's attempt as `toolset_version`.
    pub harness: Option<String>,
    /// The kind of work (from `--kind`, see [`label`]), what it cost (from
    /// `--cost-usd`) and how long it took (from `--duration-secs`, see
    /// [`amount`]), recorded on the run's attempt.
    pub work: AttemptWork,
    /// Redo the verdict these files already have in `env`, for this reason
    /// (from `--redo`, see [`redo_reason`]): run every check again and
    /// record the result as the next revision. With no explicit reason,
    /// disabling reuse also refreshes an existing decision.
    pub redo: Option<String>,
    /// Reuse the recorded pass of a check whose declared inputs are
    /// unchanged instead of running it. Off with `--no-reuse`, and for a
    /// store that keeps nothing. A redo never reuses.
    pub reuse: bool,
}

/// The reason given with `--redo`, which must say something.
pub fn redo_reason(reason: Option<String>) -> Result<Option<String>> {
    match reason {
        Some(r) if r.trim().is_empty() => Err(Error::Usage(
            "--redo takes the reason the verdict is redone, which is recorded with it, such \
             as --redo \"the test database was down\". No check ran and nothing was recorded."
                .into(),
        )),
        reason => Ok(reason),
    }
}

#[derive(Debug, Clone)]
pub struct Report {
    /// The verdict record, exactly as the service returned it.
    pub record: Value,
    /// The frozen contract record, exactly as the service returned it.
    pub contract_record: Value,
    /// The evidence records the verdict weighed, as the service returned them,
    /// ordered by id.
    pub evidence_records: Vec<Value>,
    pub verdict: StoredVerdict,
    pub decision: Decision,
    pub contract: StoredContract,
    /// One row per obligation the verdict judged, in the verdict's order.
    pub judged: Vec<Judged>,
    /// The weighed evidence, parsed.
    pub evidence: Vec<StoredEvidence>,
    pub artifact: Artifact,
    /// Whether this run settles the verdict: it weighed all of this run's
    /// evidence. `show` reports are settled.
    pub settled: bool,
    /// The model and the harness recorded on the attempt behind the
    /// verdict, when [`show`] found one with either.
    pub labels: Option<Labels>,
    /// What the reader should know that is not in the records; printed to
    /// stderr.
    pub notes: Vec<String>,
}

/// What an attempt says did its work, and what the work was and took.
#[derive(Debug, Clone, PartialEq)]
pub struct Labels {
    pub model: Option<String>,
    pub harness: Option<String>,
    pub work: AttemptWork,
}

#[derive(Debug, Clone)]
pub struct Judged {
    /// The obligation as it was frozen.
    pub obligation: Obligation,
    pub state: ObligationState,
    pub evidence_ids: Vec<i64>,
}

impl Report {
    pub fn evidence(&self, id: i64) -> Option<&StoredEvidence> {
        self.evidence.iter().find(|e| e.id == id)
    }

    /// Only output cited by the verdict can be shown for a failed check.
    pub(crate) fn failure_output(&self) -> impl Iterator<Item = (&StoredEvidence, &str)> {
        self.judged
            .iter()
            .flat_map(|j| &j.evidence_ids)
            .filter_map(|id| self.evidence(*id))
            .filter_map(|e| {
                let o = &e.evidence.observation;
                match (o["result"].as_str(), o["output_tail"].as_str()) {
                    (Some("fail"), Some(tail)) if !tail.is_empty() => Some((e, tail)),
                    _ => None,
                }
            })
    }

    /// 0 accept, 1 reject, 2 undecided, including a verdict this run did not
    /// settle.
    pub fn exit_code(&self) -> i32 {
        if self.settled {
            exit_code(self.decision)
        } else {
            EXIT_UNDECIDED
        }
    }
}

/// What `run` needs its token's credential to allow, on a service that
/// authenticates.
pub const RUN_NEEDS: [&str; 4] = ["read", "attempt:write", "evidence:write", "verdict:issue"];
/// What `run --redo` needs: what a run does, and the permission to replace a
/// verdict.
pub const REDO_NEEDS: [&str; 5] = [
    "read",
    "attempt:write",
    "evidence:write",
    "verdict:issue",
    "verdict:redo",
];
/// What `freeze` needs.
pub const FREEZE_NEEDS: [&str; 2] = ["read", "contract:freeze"];

/// Ask a running service whose token this is, and refuse now, before any
/// check runs or anything is recorded, when its credential could not finish
/// `doing`: it is for another organization, lacks one of `needs`, or may not
/// write for `env`. Nothing to ask of a store in this process, or of a
/// service that does not authenticate.
async fn preflight(
    api: &Api,
    p: &Project,
    doing: &str,
    needs: &[&str],
    env: Option<&str>,
) -> Result<()> {
    let nothing = |e: Error| match e {
        Error::Refused(m) => Error::Refused(format!("{m}. Nothing was recorded.")),
        e => e,
    };
    let Some(me) = api.whoami().await.map_err(nothing)? else {
        return Ok(());
    };
    let refuse = |why: String| {
        Error::Refused(format!(
            "the token in ${TOKEN_VAR} cannot {doing}: its credential (caller `{}`) {why}. \
             Nothing was recorded.",
            me.caller_id
        ))
    };
    if me.tenant_id != p.tenant {
        return Err(refuse(format!(
            "is for organization `{}`, not `{}`; pass --tenant {} or set $OSS_VERDICT_TENANT",
            me.tenant_id, p.tenant, me.tenant_id
        )));
    }
    if let Some(op) = needs
        .iter()
        .find(|op| !me.allowed_operations.iter().any(|a| a == *op))
    {
        return Err(refuse(format!("does not allow `{op}`")));
    }
    if let (Some(env), Some(envs)) = (env, &me.environments) {
        if !envs.iter().any(|e| e == env) {
            let list: Vec<String> = envs.iter().map(|e| format!("`{e}`")).collect();
            return Err(refuse(format!(
                "writes only for {}, not `{env}`; pass one of them as --env",
                list.join(", ")
            )));
        }
    }
    Ok(())
}

/// Freeze the contract file, or confirm the frozen one is identical. Returns
/// the stored contract.
pub async fn freeze(api: &Api, p: &Project) -> Result<StoredContract> {
    // The files the checks list are read here, before anything is asked of
    // the service.
    let request = p.freeze_request()?;
    preflight(api, p, "freeze", &FREEZE_NEEDS, None).await?;
    // A conflict means another contract holds this key; it is compared below.
    let _ = api
        .post("/v1/contracts", &request, "freezing the contract")
        .await?;
    let (stored, _) = get_contract(api, p).await?.ok_or_else(|| Error::Protocol {
        what: "freezing the contract",
        detail: "the service accepted the contract but cannot find it".into(),
    })?;
    if stored.contract.digest != p.digest_of(&request.input)? {
        // The same contract file, with a listed file that changed since.
        if let (true, Some(file)) = (p.matches(&stored)?, p.unpinned(&stored)?.first()) {
            return Err(Error::Usage(format!(
                "{} is already frozen, and `{}`, which its check `{}` lists, {}. A frozen \
                 contract never changes: restore the file, or bump `version` in {} and freeze \
                 again.",
                p.label(),
                file.path,
                file.check,
                file.how,
                p.file
            )));
        }
        return Err(Error::Usage(format!(
            "{} is already frozen with different content. A frozen contract never changes: \
             bump `version` in {} and freeze again.",
            p.label(),
            p.file
        )));
    }
    Ok(stored)
}

/// The frozen contract this file names, which must match it exactly.
async fn frozen(api: &Api, p: &Project, freeze_first: bool) -> Result<(StoredContract, Value)> {
    if freeze_first {
        freeze(api, p).await?;
    }
    let (stored, raw) = get_contract(api, p).await?.ok_or_else(|| {
        Error::Usage(format!(
            "{} is not frozen in {}. Freeze it before the work with `{} freeze` (with \
             the same --store or --server), so the files are judged against a contract \
             written beforehand.",
            p.label(),
            api.label(),
            crate::command::name()
        ))
    })?;
    if !p.matches(&stored)? {
        return Err(Error::Usage(format!(
            "{} differs from the frozen {}. Restore it, or bump `version` and run \
             `verdict freeze` for the new contract.",
            p.file,
            p.label()
        )));
    }
    if let Some(e) = unpinned(p, &p.unpinned(&stored)?) {
        return Err(e);
    }
    Ok((stored, raw))
}

/// The error of a run whose contract froze `files` that the project folder
/// no longer holds as they were frozen, if there are any.
fn unpinned(p: &Project, files: &[Unpinned]) -> Option<Error> {
    let list: Vec<String> = files
        .iter()
        .map(|f| format!("`{}` (check `{}`) {}", f.path, f.check, f.how))
        .collect();
    let (it, file) = match files {
        [] => return None,
        [_] => ("it", "the file"),
        _ => ("them", "the files"),
    };
    Some(Error::Usage(format!(
        "{} froze the files its checks list, and {}. No check ran and nothing was recorded. \
         Restore {file}, or to judge with {it} as now, bump `version` in {} and run `{} freeze` for the new contract.",
        p.label(),
        list.join("; "),
        p.file,
        crate::command::name()
    )))
}

/// The artifact, digested off the async runtime so a long walk cannot block
/// signal handling.
/// `cache` and `tracked` are as in [`Options`].
pub async fn digest(
    p: &Project,
    source: Source,
    cache: Option<&Path>,
    tracked: Option<&TrackedList>,
) -> Result<Artifact> {
    let (dir, cache, tracked) = (p.dir.clone(), cache.map(Path::to_owned), tracked.cloned());
    tokio::task::spawn_blocking(move || {
        artifact::digest_with(&dir, source, cache.as_deref(), tracked.as_ref())
    })
    .await
    .map_err(|e| Error::Local(format!("digesting the files: {e}")))?
}

/// `e`, from reading the files, saying that nothing was recorded, and, when
/// it came after the checks, so.
fn nothing_recorded(e: Error, after_checks: bool) -> Error {
    let note = |m: String| {
        let m = if after_checks {
            format!("after the checks, reading the files again: {m}")
        } else {
            m
        };
        let sep = if m.ends_with('.') { " " } else { ". " };
        format!("{m}{sep}Nothing was recorded.")
    };
    match e {
        Error::Usage(m) => Error::Usage(note(m)),
        Error::Local(m) => Error::Local(note(m)),
        e => e,
    }
}

/// What the checks changed in the files `artifact` was digested from, read
/// off the async runtime too.
async fn changed_since(artifact: &Artifact) -> Result<Vec<artifact::Change>> {
    let before = artifact.clone();
    tokio::task::spawn_blocking(move || artifact::changed_since(&before))
        .await
        .map_err(|e| Error::Local(format!("comparing the files after the checks: {e}")))?
}

/// The caller identifies the earlier acceptance. Never infer a correction
/// from two runs being close together. The second write is idempotent, so
/// a retry can finish recording a repair after a lost response.
pub async fn run_repair(api: &Api, p: &Project, opts: &Options, earlier: i64) -> Result<Report> {
    preflight(
        api,
        p,
        "record a correction",
        &["outcome:write"],
        Some(&opts.env),
    )
    .await?;
    let report = run(api, p, opts).await?;
    if report.exit_code() != EXIT_ACCEPT {
        return Ok(report);
    }
    let correction = report.verdict.id;
    let body = oss_verdict_server::outcomes::RecordOutcome {
        tenant: p.tenant.clone(),
        verdict_id: earlier,
        corrected_by: Some(correction),
        label: oss_verdict_store::OutcomeLabel::Boomerang,
        cites: None,
        note: None,
        principal_issuer: "local".into(),
        principal_subject: "oss-verdict-cli".into(),
    };
    let result = api
        .post("/v1/outcomes", &body, "recording the correction")
        .await;
    let written = result.and_then(|w| match w {
        crate::api::Written::Done(_) => Ok(()),
        crate::api::Written::Conflict(m) => Err(Error::Usage(m)),
    });
    if let Err(e) = written {
        eprintln!("Verdict {correction} accepted the files. The link to verdict {earlier} is unconfirmed.");
        eprintln!("Retry only the link with the same store or server and tenant: verdict outcome {earlier} boomerang --corrected-by {correction}");
        return Err(e);
    }
    if opts.echo {
        eprintln!("Declared repair of verdict {earlier} by verdict {correction}. The link alone does not verify the fix.");
    }
    Ok(report)
}

pub async fn run(api: &Api, p: &Project, opts: &Options) -> Result<Report> {
    can_run(api, p, opts).await?;
    let ready = frozen(api, p, opts.freeze).await?;
    let artifact = files(p, opts).await?;
    if opts.echo && !artifact.ignored().is_empty() {
        eprintln!("verdict: ignored paths are readable by checks but excluded from the artifact digest: {}", artifact.ignored().join(", "));
    }
    judge(api, p, opts, ready, artifact).await
}

/// Refuse, before any check runs, a run the service could not record or the
/// token's credential does not allow.
async fn can_run(api: &Api, p: &Project, opts: &Options) -> Result<()> {
    api.can_record_runs().await?;
    match &opts.redo {
        None => preflight(api, p, "run", &RUN_NEEDS, Some(&opts.env)).await,
        Some(_) => preflight(api, p, "redo a verdict", &REDO_NEEDS, Some(&opts.env)).await,
    }
}

/// The files a run judges, digested before its checks.
async fn files(p: &Project, opts: &Options) -> Result<Artifact> {
    digest(p, opts.source, opts.cache.as_deref(), opts.tracked.as_ref())
        .await
        .map_err(|e| nothing_recorded(e, false))
}

/// Judge `artifact`, the project's files as [`files`] digested them, against
/// the frozen contract [`frozen`] found: show the verdict they have, or run
/// the checks and record one.
async fn judge(
    api: &Api,
    p: &Project,
    opts: &Options,
    (contract, contract_raw): (StoredContract, Value),
    artifact: Artifact,
) -> Result<Report> {
    let judged = get_verdict(api, p, artifact.digest(), &opts.env).await?;
    let needs_fresh_evidence = !opts.reuse
        || frozen_checks(&contract)?
            .0
            .iter()
            .any(|c| c.measurement || c.unavailable_exit.is_some());
    if opts.redo.is_none() && judged.is_some() && needs_fresh_evidence {
        preflight(api, p, "refresh evidence", &REDO_NEEDS, Some(&opts.env)).await?;
    }
    // A redo replaces the verdict that counts now: the newest revision.
    let redo = match (&opts.redo, &judged) {
        (None, Some(record)) if needs_fresh_evidence => Some(Redo {
            revises: record["id"].as_i64().ok_or_else(|| Error::Protocol {
                what: "reading the verdict",
                detail: "the verdict has no id".into(),
            })?,
            reason: if opts.reuse {
                "refresh evidence"
            } else {
                "--no-reuse"
            }
            .into(),
        }),
        (None, _) => None,
        (Some(reason), Some(record)) => Some(Redo {
            revises: record["id"].as_i64().ok_or_else(|| Error::Protocol {
                what: "reading the verdict",
                detail: "the verdict has no id".into(),
            })?,
            reason: reason.clone(),
        }),
        (Some(_), None) => {
            return Err(Error::Usage(format!(
                "nothing to redo: these files have no verdict in {} yet. Run without --redo \
                 to judge them, or pass --env for the environment whose verdict to redo. No \
                 check ran and nothing was recorded.",
                opts.env
            )))
        }
    };
    if let (Some(record), None) = (judged, &redo) {
        let mut r = report(
            api,
            &p.dir,
            record,
            contract,
            contract_raw,
            artifact,
            &opts.env,
        )
        .await?;
        r.notes.push(format!(
            "these files were already judged in {}; nothing was rerun",
            opts.env
        ));
        if let Some(t) = &opts.trace_thread {
            r.notes.push(format!(
                "trace thread {t} was not recorded: the verdict was made by an earlier run. \
                 If this work comes back, record it with `verdict outcome {} boomerang`",
                r.record["id"]
            ));
        }
        // An attempt is never changed, so the verdict keeps the labels of
        // the run that made it.
        let w = &opts.work;
        let given: Vec<&str> = [
            ("the model", opts.model.is_some()),
            ("the harness", opts.harness.is_some()),
            ("the kind", w.kind.is_some()),
            ("the cost", w.cost_usd.is_some()),
            ("the duration", w.duration_secs.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, is)| is.then_some(name))
        .collect();
        if let Some((last, rest)) = given.split_last() {
            let (names, verb) = if rest.is_empty() {
                (last.to_string(), "was")
            } else {
                (format!("{} and {last}", rest.join(", ")), "were")
            };
            r.notes.push(format!(
                "{names} given {verb} not recorded: the verdict was made by an earlier run, and \
                 keeps what that run recorded"
            ));
        }
        settle(&mut r, &BTreeSet::new());
        return Ok(r);
    }

    // Each frozen check runs once, however many obligations it proves, in the
    // order the obligations first name them.
    let (checks, parallel) = frozen_checks(&contract)?;
    let obligations: Vec<Obligation> = parse(&contract.obligations, "reading the contract")?;
    let named = named_checks(&checks, &obligations)?;
    let proofs = crate::decision::prepare(
        &p.dir,
        &artifact,
        &named,
        &crate::contract::frozen_files(&contract)?,
        &obligations,
    )?;
    // What each check with inputs depends on in these files, and the checks
    // whose recorded pass for the same stands in for running them.
    let inputs = inputs_of(p, &artifact, &named)?;
    let reused = if opts.reuse && redo.is_none() {
        reusable(api, &contract, &opts.env, &inputs).await?
    } else {
        BTreeMap::new()
    };
    // One view of PATH for the whole run: the sh, the checks' PATH and the
    // limitation naming the folders inside the files all come from it.
    let tools = Tools::for_files(&p.dir)?;
    let path_limitations = [tools.limitation(), tools.dropped()];
    let sh = check::sh(&tools)?;
    let to_run: Vec<&Check> = named
        .iter()
        .copied()
        .filter(|c| !reused.contains_key(&c.id))
        .collect();
    // A fail from one of these contradicts a mandatory obligation, which
    // rejects whatever the other checks find.
    let decisive: BTreeSet<&str> = obligations
        .iter()
        .filter(|o| o.mandatory)
        .map(|o| o.evidence_requirement.producer.as_str())
        .collect();
    if opts.echo && !reused.is_empty() {
        check::show(
            format!(
                "{}: {}\n",
                crate::command::name(),
                reuse_line(&named, &reused)
            )
            .into_bytes(),
        )
        .await;
    }
    // Evidence and limitations keep the contract's order; only the starts
    // are reordered, and only for checks that may run at once.
    let mut starting = to_run.clone();
    if parallel {
        longest_first(&mut starting, &last_durations(api, &contract).await?);
    }
    let mut at_once = at_once(parallel, opts);
    // On Linux, the kernel's count of OOM kills in this process's cgroup,
    // before the first check starts and after the last one ends.
    let mut oom = (!to_run.is_empty()).then(OomKills::start).flatten();
    let attempt = |at_once| {
        run_checks(
            (&tools, &sh),
            &starting,
            &decisive,
            &p.dir,
            at_once,
            opts,
            &proofs,
        )
    };
    let mut ran = attempt(at_once).await;
    let mut kills = oom.as_ref().and_then(OomKills::since);
    // Checks that ran out of memory together may fit one at a time. Nothing
    // was recorded, so they all run again, once, with the count taken anew.
    if let Some(first) = retry_one_at_a_time(kills, at_once.0.get().min(to_run.len())) {
        at_once = (NonZeroUsize::MIN, Limit::OutOfMemory { kills: first });
        oom = OomKills::start();
        ran = attempt(at_once).await;
        kills = oom.as_ref().and_then(OomKills::since);
    }
    let (at_once, _) = at_once;
    // A process killed for lack of memory can turn any check's result into a
    // fail (a wrapper such as cargo or make reports the kill as its own exit
    // status) or a pass (a pipeline can hide it), so this comes first:
    // whatever the checks found, and before the files are read again.
    if let Some(kills) = kills {
        return Err(out_of_memory(kills, ran.err().as_ref()));
    }
    let (outcomes, failed) = ran?;
    // How many checks the run allowed at once: checks that share files or
    // other state can decide differently run one at a time.
    let jobs = at_once.get().min(to_run.len());
    let together = (jobs > 1).then(|| {
        format!(
            "the checks ran up to {jobs} at a time, so one that shares files or other state \
             with another could decide differently when run alone"
        )
    });
    let stopped_early = failed.map(|failed| {
        let not_run: Vec<String> = to_run
            .iter()
            .filter(|c| !outcomes.contains_key(c.id.as_str()))
            .map(|c| format!("`{}`", c.id))
            .collect();
        format!(
            "the run stopped early (fail-fast) once check `{failed}` failed, so these checks \
             were stopped or never started, and the obligations they prove have no evidence: \
             {}",
            not_run.join(", ")
        )
    });
    let (made_empty, changes): (Vec<_>, Vec<_>) = changed_since(&artifact)
        .await
        .map_err(|e| nothing_recorded(e, true))?
        .into_iter()
        .partition(|c| c.how == artifact::How::EmptyFolder);
    // Empty folders a check made are its output, as ignored files are.
    let made_empty = (!made_empty.is_empty()).then(|| {
        let paths: Vec<&str> = made_empty.iter().map(|c| c.path.as_str()).collect();
        format!(
            "the checks created empty folders, which the artifact digest does not cover: {}",
            paths.join(", ")
        )
    });
    if !changes.is_empty() {
        let list: Vec<String> = changes.iter().map(ToString::to_string).collect();
        let fix = if changes.iter().all(|c| c.how == artifact::How::Created) {
            "Commit the new files if they belong to the project (a lock file usually does), \
             or ignore them in git"
        } else {
            "Keep check output out of the project (in git, ignore it)"
        };
        return Err(Error::Local(format!(
            "the checks changed the files they were judging, so their evidence would not \
             describe one set of files: {}. Nothing was recorded. {fix}, then run again.",
            list.join(", ")
        )));
    }

    let c = &p.contract;
    let attempt_id = fresh_attempt_id(artifact.digest(), &opts.env);
    // A check fail-fast stopped observed nothing: its obligations stay
    // unknown. A check that was not run has its reused observation recorded
    // again, for these files.
    let evidence: Vec<RunEvidence> = obligations
        .iter()
        .filter_map(|o| {
            let producer = &o.evidence_requirement.producer;
            let (observation, limitations) = match reused.get(producer) {
                Some(r) => (r.observation.clone(), vec![r.limitation()]),
                None => {
                    let mut observed = outcomes.get(producer.as_str())?.observation(jobs);
                    if let Some(proof) = proofs.get(producer) {
                        observed["model_proof"] = proof.evidence.clone();
                    }
                    if let Some(inputs) = inputs.get(producer) {
                        observed[INPUTS_DIGEST] = inputs.digest.as_str().into();
                    }
                    (observed, Vec::new())
                }
            };
            Some(RunEvidence {
                obligation_id: o.id.clone(),
                procedure_id: Some(producer.clone()),
                procedure_version: Some(
                    if named.iter().any(|c| {
                        c.id == *producer && (c.measurement || c.unavailable_exit.is_some())
                    }) {
                        check::EVIDENCE_PROCEDURE_VERSION
                    } else {
                        PROCEDURE_VERSION
                    }
                    .into(),
                ),
                producer_identity: Some(RUNNER.into()),
                check_run_id: None,
                observation,
                limitations,
                collection_status: "complete".into(),
                artifact_match: true,
            })
        })
        .collect();
    // The attempt, its evidence and the verdict, stored together or not at
    // all. The attempt's id is new for every run, so two runs never send the
    // same request.
    let request = RecordRunRequest {
        tenant: p.tenant.clone(),
        project: c.project.clone(),
        thread: c.thread.clone(),
        version: c.version,
        artifact_digest: artifact.digest().to_owned(),
        environment_id: opts.env.clone(),
        principal_issuer: ISSUER.into(),
        principal_subject: RUNNER.into(),
        attempt: RunAttempt {
            id: attempt_id.clone(),
            thread_id: opts.trace_thread.clone(),
            model_provider: None,
            model_version: opts.model.clone(),
            generation_settings: None,
            toolset_version: opts.harness.clone(),
            shim_policy_version: None,
            active_shims: Vec::new(),
            budget: None,
            kind: opts.work.kind.clone(),
            cost_usd: opts.work.cost_usd,
            duration_secs: opts.work.duration_secs,
        },
        change: opts.change.clone(),
        artifact_kind: "manifest".into(),
        artifact_ref: None,
        evidence,
        runner_id: format!("{RUNNER} {attempt_id}"),
        limitations: artifact
            .limitations()
            .into_iter()
            .chain(path_limitations.into_iter().flatten())
            .chain(made_empty)
            .chain(together)
            .chain(stopped_early)
            .chain(reuse_limitation(&named, &reused))
            .chain(empty_inputs_limitation(&named, &inputs))
            .collect(),
        redo: redo.clone(),
    };
    if !proofs.is_empty()
        && serde_json::to_vec(&request)
            .map_err(|e| Error::Local(e.to_string()))?
            .len()
            > (1 << 20)
    {
        return Err(Error::Usage("The evidence exceeds 1 MiB. Split the model checks into smaller contracts before retrying.".into()));
    }
    let what = "recording the run";
    let recorded = match api.post("/v1/runs", &request, what).await? {
        crate::api::Written::Done(reply) if reply["replayed"] != true => {
            let run: StoredRun = parse(&reply, what)?;
            Recorded::Now(run.evidence.iter().map(|e| e.id).collect())
        }
        crate::api::Written::Done(_) => Recorded::Earlier,
        crate::api::Written::Conflict(message) => Recorded::Refused(Error::Api {
            what,
            status: 409,
            code: "conflict".into(),
            message,
        }),
    };
    let Some(record) = get_verdict(api, p, artifact.digest(), &opts.env).await? else {
        // With no verdict to show, a refused run was refused for another
        // reason, which is the error.
        return Err(match recorded {
            Recorded::Refused(e) => e,
            Recorded::Now(_) => Error::Protocol {
                what,
                detail: "the verdict was issued but cannot be read back".into(),
            },
            Recorded::Earlier => Error::Protocol {
                what,
                detail: "the run was recorded but its verdict cannot be read back".into(),
            },
        });
    };
    let mut r = report(
        api,
        &p.dir,
        record,
        contract,
        contract_raw,
        artifact,
        &opts.env,
    )
    .await?;
    // Without the reply that lists what was stored, the verdict itself says
    // whose it is: this run's names this run's attempt.
    let recorded_earlier = matches!(recorded, Recorded::Earlier);
    let stored = match recorded {
        Recorded::Now(ids) => Some(ids),
        Recorded::Earlier | Recorded::Refused(_) => own_evidence(&r, &request),
    };
    match (stored, recorded_earlier, &redo) {
        (Some(ids), _, _) => settle(&mut r, &ids),
        (None, true, _) => {
            r.settled = false;
            r.notes.push(format!(
                "this run was recorded, and another run has redone the verdict for these files                  in {} since, so this run does not settle the verdict shown, which is the                  newest revision: the run exits {EXIT_UNDECIDED}.",
                opts.env
            ));
        }
        (None, false, Some(_)) => {
            r.settled = false;
            r.notes.push(format!(
                "another run redid the verdict for these files in {} first, so nothing of this \
                 run was recorded and it does not settle the verdict shown, which is the newest \
                 revision: the run exits {EXIT_UNDECIDED}.",
                opts.env
            ));
        }
        (None, false, None) => {
            r.settled = false;
            r.notes.push(format!(
                "another run issued the verdict for these files in {} first, so nothing of this \
                 run was recorded and it does not settle the verdict shown: the run exits \
                 {EXIT_UNDECIDED}. A verdict stands for its contract, files and environment \
                 until it is redone.",
                opts.env
            ));
        }
    }
    Ok(r)
}

/// What the service said about the one request a run records with.
enum Recorded {
    /// Stored by this request: the ids of the evidence.
    Now(BTreeSet<i64>),
    /// Stored by the same request sent earlier, whose reply was lost. The
    /// reply to a request sent again says only that.
    Earlier,
    /// Not stored by this request, because the files already have a verdict
    /// (or, for a redo, a newer one). That verdict is another run's, or this
    /// run's own, stored by an earlier request whose reply was lost.
    Refused(Error),
}

/// The ids of the evidence this run stored, when the verdict in `r` is the
/// one `request` asked for: it names this run's attempt, which is new for
/// every run, and cites only that attempt's evidence. `None` when the
/// verdict is another run's.
fn own_evidence(r: &Report, request: &RecordRunRequest) -> Option<BTreeSet<i64>> {
    let own = r.verdict.verdict.runner_id == request.runner_id
        && r.evidence
            .iter()
            .all(|e| e.evidence.attempt_id == request.attempt.id);
    own.then(|| r.evidence.iter().map(|e| e.id).collect())
}

/// The observation key holding a check's inputs digest.
const INPUTS_DIGEST: &str = "inputs_digest";
/// The observation key naming the evidence a check's pass is reused from.
const REUSED_FROM: &str = "reused_from";

/// The frozen `checks` the `obligations` name, each once, in the order the
/// obligations first name them: the checks a run is about.
fn named_checks<'a>(checks: &'a [Check], obligations: &[Obligation]) -> Result<Vec<&'a Check>> {
    let mut named: Vec<&Check> = Vec::new();
    for o in obligations {
        let id = o.evidence_requirement.producer.as_str();
        let check = checks
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| Error::Protocol {
                what: "reading the contract",
                detail: format!(
                    "obligation `{}` names check `{id}`, which is not frozen",
                    o.id
                ),
            })?;
        if !named.iter().any(|c| c.id == id) {
            named.push(check);
        }
    }
    Ok(named)
}

/// What the inputs of each of `checks` that declares any cover in the
/// project's files as `artifact` holds them, by check id.
fn inputs_of(
    p: &Project,
    artifact: &Artifact,
    checks: &[&Check],
) -> Result<BTreeMap<String, artifact::Inputs>> {
    checks
        .iter()
        .filter(|c| !c.inputs.is_empty() && !c.measurement && c.unavailable_exit.is_none())
        .map(|c| Ok((c.id.clone(), artifact.inputs(&p.dir, &c.inputs)?)))
        .collect()
}

/// The verdict's limitation naming every input that covers no file, with
/// its check, if there are any: a file that does not exist yet, or a
/// misspelled name, whose changes the check's inputs digest would miss.
fn empty_inputs_limitation(
    named: &[&Check],
    inputs: &BTreeMap<String, artifact::Inputs>,
) -> Option<String> {
    let list: Vec<String> = named
        .iter()
        .filter_map(|c| Some((c, inputs.get(&c.id)?)))
        .flat_map(|(c, i)| {
            i.empty
                .iter()
                .map(move |input| format!("`{input}` (check `{}`)", c.id))
        })
        .collect();
    (!list.is_empty()).then(|| {
        format!(
            "these inputs, declared by the contract, name no file among the judged files, so \
             they are not there yet or are misspelled: {}. A check whose inputs name no file \
             at all always runs",
            list.join(", ")
        )
    })
}

/// A check's recorded pass that stands in for running it.
#[derive(Debug, Clone, PartialEq)]
struct Reused {
    /// The evidence of the run that ran the check.
    from: i64,
    /// What is recorded again: the reused observation, with `reused_from`.
    observation: Value,
}

impl Reused {
    /// `latest`, the newest evidence of a check in `env` for the contract
    /// `contract_id`, as what stands in for running the check on files
    /// whose inputs digest for it is `digest`; none unless it is a whole
    /// pass, by this procedure, for the same inputs digest, recorded by
    /// `principal` (issuer and subject): the one this run records as, so a
    /// run never takes another caller's word for a pass. Reused evidence
    /// that was itself reused keeps naming the evidence of the run that ran
    /// the check.
    fn of(
        latest: &StoredEvidence,
        contract_id: i64,
        env: &str,
        principal: (&str, &str),
        digest: &str,
    ) -> Option<Self> {
        let e = &latest.evidence;
        let o = &e.observation;
        let stands = e.contract_id == contract_id
            && e.environment_id.as_deref() == Some(env)
            && (e.principal_issuer.as_str(), e.principal_subject.as_str()) == principal
            && e.procedure_version.as_deref() == Some(PROCEDURE_VERSION)
            && e.collection_status == "complete"
            && e.artifact_match
            && o["result"] == "pass"
            && o["exit_code"].as_i64() == Some(0)
            && o[INPUTS_DIGEST] == digest;
        if !stands {
            return None;
        }
        let from = o[REUSED_FROM].as_i64().unwrap_or(latest.id);
        let mut observation = o.clone();
        observation[REUSED_FROM] = from.into();
        Some(Self { from, observation })
    }

    /// The limitation of the evidence recorded for a check that was not run.
    fn limitation(&self) -> String {
        format!(
            "the check was not run on these files: this repeats evidence #{}, recorded for the \
             same declared inputs",
            self.from
        )
    }
}

/// The checks of `contract` a run in `env` need not run, by id: each one
/// with an inputs digest in `inputs` whose newest evidence recorded for the
/// contract in `env` is a pass for that digest, recorded by the principal a
/// run through `api` records as ([`Reused::of`]). Asks nothing when no check
/// declares inputs. A check whose inputs cover no file is never among them:
/// its digest is the same whatever the files hold, so it always runs.
async fn reusable(
    api: &Api,
    contract: &StoredContract,
    env: &str,
    inputs: &BTreeMap<String, artifact::Inputs>,
) -> Result<BTreeMap<String, Reused>> {
    if inputs.values().all(|i| i.entries == 0) {
        return Ok(BTreeMap::new());
    }
    let what = "reading the checks' latest evidence";
    let path = format!(
        "/v1/evidence/latest?tenant={}&contract={}&environment={}",
        segment(&contract.contract.key.tenant),
        contract.id,
        segment(env)
    );
    let latest: Vec<StoredEvidence> = match api.get(&path, what).await? {
        Some(latest) => parse(&latest, what)?,
        None => Vec::new(),
    };
    // A service that authenticates records the token's caller, whatever the
    // request says; anything else records what the run sends.
    let me = api.whoami().await?;
    let principal = match &me {
        Some(me) => (oss_verdict_server::auth::ISSUER, me.caller_id.as_str()),
        None => (ISSUER, RUNNER),
    };
    Ok(latest
        .iter()
        .filter_map(|e| {
            let check = e.evidence.procedure_id.as_ref()?;
            let inputs = inputs.get(check).filter(|i| i.entries > 0)?;
            let reused = Reused::of(e, contract.id, env, principal, &inputs.digest)?;
            Some((check.clone(), reused))
        })
        .collect())
}

/// The checks of `named` that were not run, as `` `id` (evidence #N) ``.
fn reused_list(named: &[&Check], reused: &BTreeMap<String, Reused>) -> Vec<String> {
    named
        .iter()
        .filter_map(|c| {
            Some(format!(
                "`{}` (evidence #{})",
                c.id,
                reused.get(&c.id)?.from
            ))
        })
        .collect()
}

/// The progress line of a run that reuses checks' passes.
fn reuse_line(named: &[&Check], reused: &BTreeMap<String, Reused>) -> String {
    let list = reused_list(named, reused);
    let (are, their) = if list.len() == 1 {
        ("is", "its")
    } else {
        ("are", "their")
    };
    format!(
        "{} of {} checks {are} not run: {their} declared inputs are unchanged since {their} \
         recorded pass, which is reused: {}",
        list.len(),
        named.len(),
        list.join(", ")
    )
}

/// The verdict's limitation naming the checks that were not run, if any.
fn reuse_limitation(named: &[&Check], reused: &BTreeMap<String, Reused>) -> Option<String> {
    let list = reused_list(named, reused);
    (!list.is_empty()).then(|| {
        format!(
            "these checks were not run, because the files the contract declares as their inputs \
             are the same as when they last passed in this environment, and that pass is \
             reused: {}. Inputs are declared by the contract, not observed: nothing shows that \
             a check reads only what it declares",
            list.join(", ")
        )
    })
}

/// What a run would do with a check now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Would {
    /// Nothing: the files already have a verdict.
    Judged,
    /// Reuse the check's recorded pass.
    Reuse,
    /// Run it.
    Run,
}

impl Would {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Judged => "judged",
            Self::Reuse => "reuse",
            Self::Run => "run",
        }
    }
}

/// `show --checks`: what a run in `env`, recording where `api` reads, would
/// do now with each check of the contract that an obligation names, in the
/// contract's order, for the files `artifact` holds. `Err` with the reason
/// when a run would refuse instead: the contract is not frozen, or differs
/// from the frozen one. Reads only; nothing is recorded.
pub async fn would_run(
    api: &Api,
    p: &Project,
    artifact: &Artifact,
    env: &str,
) -> Result<std::result::Result<Vec<(String, Would)>, String>> {
    let contract = match frozen(api, p, false).await {
        Ok((contract, _)) => contract,
        Err(Error::Usage(why)) => return Ok(Err(why)),
        Err(e) => return Err(e),
    };
    let (checks, _) = frozen_checks(&contract)?;
    let obligations: Vec<Obligation> = parse(&contract.obligations, "reading the contract")?;
    let named = named_checks(&checks, &obligations)?;
    let judged = get_verdict(api, p, artifact.digest(), env).await?.is_some();
    let reused = if judged {
        BTreeMap::new()
    } else {
        let inputs = inputs_of(p, artifact, &named)?;
        reusable(api, &contract, env, &inputs).await?
    };
    Ok(Ok(checks
        .iter()
        .filter(|c| named.iter().any(|n| n.id == c.id))
        .map(|c| {
            let would = if judged {
                Would::Judged
            } else if reused.contains_key(&c.id) {
                Would::Reuse
            } else {
                Would::Run
            };
            (c.id.clone(), would)
        })
        .collect()))
}

/// How one contract of `run --all` or `show --all` ended.
#[derive(Debug)]
pub enum Ended {
    /// It has a verdict, which a run may not have settled.
    Judged(Box<Report>),
    /// `show --all`: the files have no verdict for it, for the reason given.
    NoVerdict(String),
    /// It could not be judged or shown.
    Failed(Error),
    /// `run --all --fail-fast`: an earlier contract did not accept, so this
    /// one's checks never ran.
    NotJudged,
}

impl Ended {
    /// What the contract's line says after its name: the decision (`accept`,
    /// `reject`, `gather_evidence`, `needs_clarification` or `blocked`),
    /// `undecided` for a verdict the run did not settle, `no verdict`,
    /// `error`, `unavailable` or `not judged`.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Judged(r) if r.settled => r.decision.as_str(),
            Self::Judged(_) => "undecided",
            Self::NoVerdict(_) => "no verdict",
            Self::Failed(e) if e.exit_code() == EXIT_UNAVAILABLE => "unavailable",
            Self::Failed(_) => "error",
            Self::NotJudged => "not judged",
        }
    }

    /// What the contract alone would exit with.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Judged(r) => r.exit_code(),
            Self::NoVerdict(_) | Self::NotJudged => EXIT_UNDECIDED,
            Self::Failed(e) => e.exit_code(),
        }
    }
}

/// The exit code of a command over several contracts, from each one's own:
/// 0 only when every one accepts; 1 when any rejects; otherwise the worst of
/// the others, where an error (3) is worse than unavailable (4), which is
/// worse than undecided (2). No contracts is an error.
pub fn exit_code_of_all(codes: impl IntoIterator<Item = i32>) -> i32 {
    let codes: BTreeSet<i32> = codes.into_iter().collect();
    if codes.iter().eq([&EXIT_ACCEPT]) {
        return EXIT_ACCEPT;
    }
    [EXIT_REJECT, EXIT_ERROR, EXIT_UNAVAILABLE, EXIT_UNDECIDED]
        .into_iter()
        .find(|code| codes.contains(code))
        .unwrap_or(EXIT_ERROR)
}

/// `run --all`: judge the project's files against each of `projects`, its
/// contracts, in order, each as [`run`] does and with a verdict of its own.
///
/// Before any check of any contract runs, every contract must be frozen as
/// its file says, with the files its checks list unchanged; an error then is
/// returned, and nothing ran or was recorded. The files are digested once,
/// for all the contracts: a contract whose checks change them stops as an
/// error, as in [`run`], so the digest holds for the next. `each` is told
/// how every contract ended, as soon as it has; a contract that could not be
/// judged does not stop the others. With [`Options::fail_fast`], the
/// contracts after the first that does not accept are not judged. Returns
/// [`exit_code_of_all`] of them.
pub async fn run_all(
    api: &Api,
    projects: &[Project],
    opts: &Options,
    each: &mut dyn FnMut(&Project, &Ended) -> Result<()>,
) -> Result<i32> {
    let Some(first) = projects.first() else {
        return Err(Error::Usage("there is no contract to judge".into()));
    };
    if opts.redo.is_some() {
        return Err(Error::Usage(
            "a redo is of one contract's verdict: pass that contract, not all of them. No \
             check ran and nothing was recorded."
                .into(),
        ));
    }
    // One token, organization and environment for them all.
    can_run(api, first, opts).await?;
    let mut ready = Vec::with_capacity(projects.len());
    for p in projects {
        ready.push(frozen(api, p, opts.freeze).await?);
    }
    let artifact = files(first, opts).await?;
    if opts.echo && !artifact.ignored().is_empty() {
        eprintln!("verdict: ignored paths are readable by checks but excluded from the artifact digest: {}", artifact.ignored().join(", "));
    }
    // A later contract can need a revision even if the first has no verdict.
    // Refuse the whole request before checks run. Keep the per-verdict
    // preflight too, in case a concurrent writer issues a decision.
    if !opts.reuse
        && api
            .whoami()
            .await?
            .is_some_and(|me| !me.allowed_operations.iter().any(|op| op == "verdict:redo"))
    {
        for p in projects {
            if get_verdict(api, p, artifact.digest(), &opts.env)
                .await?
                .is_some()
            {
                preflight(api, p, "refresh evidence", &REDO_NEEDS, Some(&opts.env)).await?;
                break;
            }
        }
    }
    let mut codes = Vec::with_capacity(projects.len());
    let mut stopped = false;
    for (p, ready) in projects.iter().zip(ready) {
        let ended = if stopped {
            Ended::NotJudged
        } else {
            if opts.echo {
                eprintln!("{}: judging {}", crate::command::name(), p.label());
            }
            match judge(api, p, opts, ready, artifact.clone()).await {
                Ok(report) => Ended::Judged(Box::new(report)),
                Err(e) => Ended::Failed(e),
            }
        };
        stopped |= opts.fail_fast && ended.exit_code() != EXIT_ACCEPT;
        each(p, &ended)?;
        codes.push(ended.exit_code());
    }
    Ok(exit_code_of_all(codes))
}

/// A check that could not run, which stopped the run.
struct Stopped<'a> {
    id: &'a str,
    why: check::CouldNotRun,
    /// Other checks were running or waiting, and were stopped.
    others_left: bool,
}

impl From<Stopped<'_>> for Error {
    fn from(s: Stopped<'_>) -> Self {
        let stopped = if s.others_left {
            ", so the other checks were stopped"
        } else {
            ""
        };
        Error::Local(format!(
            "could not run `{}` ({}){stopped}. The cause may be the files (a hang, a missing or \
             broken script) or this machine; nothing about the files was recorded. Fix it and \
             run again.",
            s.id, s.why.reason
        ))
    }
}

/// The error of a run during whose checks the kernel killed `kills`
/// processes for lack of memory, and `stopped` names the check that could
/// not run, if one stopped the run. The checks ran one at a time, at first
/// or again ([`retry_one_at_a_time`]), so only more memory helps.
fn out_of_memory(kills: u64, stopped: Option<&Stopped>) -> Error {
    let processes = if kills == 1 {
        "1 process".to_owned()
    } else {
        format!("{kills} processes")
    };
    let check = stopped
        .map(|s| format!(", and check `{}` could not run ({})", s.id, s.why.reason))
        .unwrap_or_default();
    Error::Local(format!(
        "the machine ran out of memory while the checks ran: the kernel killed {processes} to \
         free memory (OOM){check}. A kill can turn a check's result into a fail or a pass, so \
         nothing about the files was recorded. Run again on a machine with more memory."
    ))
}

/// The kills of a first attempt to run again one at a time, when there is
/// one to make: `kills` processes were killed for lack of memory while the
/// checks ran up to `jobs` at once, and `jobs` is above one. Checks that
/// already ran one at a time have nothing left to try.
fn retry_one_at_a_time(kills: Option<u64>, jobs: usize) -> Option<u64> {
    kills.filter(|_| jobs > 1)
}

/// How long each check took when last recorded for `contract`, in
/// milliseconds: the `duration_ms` of the latest evidence each check
/// (`procedure_id`) produced for it, for any files in any environment. A
/// check never recorded, or whose latest evidence gives no time, has none.
/// The service picks the latest piece per check, so the reply holds at most
/// one for each, however many runs were recorded.
async fn last_durations(api: &Api, contract: &StoredContract) -> Result<BTreeMap<String, u64>> {
    let what = "reading how long the checks last took";
    let path = format!(
        "/v1/evidence/latest?tenant={}&contract={}",
        segment(&contract.contract.key.tenant),
        contract.id
    );
    let latest: Vec<StoredEvidence> = match api.get(&path, what).await? {
        Some(latest) => parse(&latest, what)?,
        None => Vec::new(),
    };
    Ok(latest
        .into_iter()
        .filter_map(|e| {
            let took = e.evidence.observation["duration_ms"].as_u64()?;
            Some((e.evidence.procedure_id?, took))
        })
        .collect())
}

/// Order `checks`, given in the contract's order, to start: first the ones
/// `took` has no time for (in milliseconds), then the others, longest first,
/// so the longest check never waits behind shorter ones for a free slot.
/// Times count in whole seconds, since less is how one run differs from the
/// next. Checks without a time, or with the same one, keep the contract's
/// order.
fn longest_first(checks: &mut [&Check], took: &BTreeMap<String, u64>) {
    checks.sort_by_key(|c| took.get(&c.id).map(|ms| std::cmp::Reverse(ms / 1000)));
}

/// The most checks to run at once, and what holds it there. Running checks at
/// once is the contract's promise that they share no state (`parallel`),
/// never this machine's choice: without it they run one at a time, whatever
/// `opts.jobs` says.
fn at_once(parallel: bool, opts: &Options) -> (NonZeroUsize, Limit) {
    if !parallel {
        let asked = opts.jobs_given.then_some(opts.jobs.get());
        (NonZeroUsize::MIN, Limit::Contract { asked })
    } else if opts.jobs_given {
        (opts.jobs, Limit::Given)
    } else {
        (opts.jobs, Limit::Default)
    }
}

/// Run `checks` in `dir`, at most `jobs` at once (held there by `limit`),
/// starting them in order, with their progress on stderr when `opts.echo`
/// (see [`crate::progress`]). When one could not run, the ones still running
/// are killed (with their process groups), no more start, and it is returned
/// as the error. With `opts.fail_fast` the same happens, without an error,
/// when a check in `decisive` fails while others are left: the outcomes are
/// then only those of the checks that ended, and the one that failed is
/// returned too.
async fn run_checks<'a>(
    (tools, sh): (&Tools, &Path),
    checks: &[&'a Check],
    decisive: &BTreeSet<&str>,
    dir: &Path,
    (jobs, limit): (NonZeroUsize, Limit),
    opts: &Options,
    proofs: &BTreeMap<String, crate::decision::Checked>,
) -> std::result::Result<(BTreeMap<&'a str, Outcome>, Option<&'a str>), Stopped<'a>> {
    // Every check's pass was reused: there is nothing to start or to show.
    if checks.is_empty() {
        return Ok((BTreeMap::new(), None));
    }
    let show = match (opts.echo, opts.brief) {
        (false, _) => check::Show::Nothing,
        (true, false) => check::Show::All,
        (true, true) => check::Show::Failed,
    };
    let mut progress = Progress::begin(opts.echo, checks.len(), jobs, limit).await;
    let mut waiting = checks.iter();
    let mut running = FuturesUnordered::new();
    let mut outcomes = BTreeMap::new();
    loop {
        while running.len() < jobs.get() {
            let Some(&c) = waiting.next() else { break };
            progress.started(&c.id).await;
            running.push(async move {
                let result = match proofs.get(&c.id) {
                    Some(proof) => Ok(proof.outcome()),
                    None => check::run(tools, sh, c, dir, show).await,
                };
                (c, result)
            });
        }
        let beat = tokio::time::sleep_until(progress.next_beat());
        let next = tokio::select! {
            next = running.next() => next,
            () = beat, if progress.shown() => {
                progress.beat().await;
                continue;
            }
        };
        let Some((c, ran)) = next else {
            progress.summary(Ending::Done).await;
            return Ok((outcomes, None));
        };
        let others_left = !running.is_empty() || waiting.len() > 0;
        match ran {
            Ok(outcome) => {
                progress.ended(&c.id, &outcome).await;
                let failed = matches!(outcome, Outcome::Fail { .. });
                outcomes.insert(c.id.as_str(), outcome);
                if opts.fail_fast && failed && others_left && decisive.contains(c.id.as_str()) {
                    // Dropping a running check kills its process group, so
                    // it is never taken for one that could not run.
                    drop(running);
                    progress.summary(Ending::FailFast).await;
                    return Ok((outcomes, Some(c.id.as_str())));
                }
            }
            Err(why) => {
                // Dropping a running check kills its process group.
                drop(running);
                progress.summary(Ending::CouldNotRun).await;
                return Err(Stopped {
                    id: c.id.as_str(),
                    why,
                    others_left,
                });
            }
        }
    }
}

/// Decide whether this run settles the verdict: it weighed every piece of
/// evidence this run stored. A run that stored none (the files were already
/// judged) settles what it shows.
fn settle(r: &mut Report, stored: &BTreeSet<i64>) {
    let cited: BTreeSet<i64> = r
        .judged
        .iter()
        .flat_map(|j| j.evidence_ids.clone())
        .collect();
    let unweighed: Vec<String> = stored
        .difference(&cited)
        .map(|id| format!("#{id}"))
        .collect();
    r.settled = unweighed.is_empty();
    if !r.settled {
        r.notes.push(format!(
            "this run does not settle the verdict shown: it did not weigh this run's evidence \
             {}, so the run exits {EXIT_UNDECIDED}. A verdict stands for its contract, files \
             and environment until it is redone.",
            unweighed.join(", ")
        ));
    }
}

/// The stored verdict for the project's current files in `env`, if there is
/// one. `cache` and `tracked` are as in [`Options`].
pub async fn show(
    api: &Api,
    p: &Project,
    source: Source,
    cache: Option<&Path>,
    tracked: Option<&TrackedList>,
    env: &str,
) -> Result<Option<Report>> {
    let artifact = digest(p, source, cache, tracked).await?;
    show_artifact(api, p, artifact, env).await
}

/// The verdict for `artifact` in `env`, if there is one: for example the
/// files of a commit, from [`artifact::at_commit`].
pub async fn show_artifact(
    api: &Api,
    p: &Project,
    artifact: Artifact,
    env: &str,
) -> Result<Option<Report>> {
    let Some(frozen) = get_contract(api, p).await? else {
        return Ok(None);
    };
    show_frozen(api, p, artifact, env, frozen).await
}

/// As in `show_artifact`, with the contract already read by `status`.
pub(crate) async fn show_frozen(
    api: &Api,
    p: &Project,
    artifact: Artifact,
    env: &str,
    (contract, contract_raw): (StoredContract, Value),
) -> Result<Option<Report>> {
    let Some(record) = get_verdict(api, p, artifact.digest(), env).await? else {
        return Ok(None);
    };
    let mut r = report(api, &p.dir, record, contract, contract_raw, artifact, env).await?;
    r.settled = true;
    r.labels = labels(api, p, &r).await?;
    if !p.matches(&r.contract)? {
        r.notes.push(format!(
            "{} differs from the frozen {}; this shows what was judged.",
            p.file,
            p.label()
        ));
    }
    Ok(Some(r))
}

/// The model, the harness and the work of the attempt behind the verdict in
/// `r`: the one attempt all the evidence it weighed is from. `None` when the
/// evidence is from several attempts or none, or the attempt records none of
/// them.
async fn labels(api: &Api, p: &Project, r: &Report) -> Result<Option<Labels>> {
    let mut attempts = r.evidence.iter().map(|e| e.evidence.attempt_id.as_str());
    let Some(id) = attempts.next().filter(|id| attempts.all(|a| a == *id)) else {
        return Ok(None);
    };
    let path = format!("/v1/attempts/{}/{}", segment(&p.tenant), segment(id));
    let Some(attempt) = api.get(&path, "reading the attempt").await? else {
        return Ok(None);
    };
    let text = |key: &str| attempt[key].as_str().map(str::to_owned);
    let labels = Labels {
        model: text("model_version"),
        harness: text("toolset_version"),
        work: AttemptWork {
            kind: text("kind"),
            cost_usd: attempt["cost_usd"].as_f64(),
            duration_secs: attempt["duration_secs"].as_f64(),
        },
    };
    let any =
        labels.model.is_some() || labels.harness.is_some() || labels.work != AttemptWork::default();
    Ok(any.then_some(labels))
}

/// A new attempt id for every run: an attempt is one bounded effort.
fn fresh_attempt_id(digest: &str, env: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let h = Sha256::digest(format!(
        "{digest}\0{env}\0{}\0{nanos}\0{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    format!("att-{}", &hex::encode(h)[..24])
}

pub(crate) async fn get_contract(
    api: &Api,
    p: &Project,
) -> Result<Option<(StoredContract, Value)>> {
    let what = "reading the contract";
    let path = format!("/v1/contracts{}", p.key_path());
    match api.get(&path, what).await? {
        Some(v) => Ok(Some((parse(&v, what)?, v))),
        None => Ok(None),
    }
}

async fn get_verdict(api: &Api, p: &Project, digest: &str, env: &str) -> Result<Option<Value>> {
    let path = format!(
        "/v1/verdicts{}/{}/{}",
        p.key_path(),
        segment(digest),
        segment(env)
    );
    api.get(&path, "reading the verdict").await
}

/// Check the records against each other and build the report.
async fn report(
    api: &Api,
    dir: &Path,
    record: Value,
    contract: StoredContract,
    contract_record: Value,
    artifact: Artifact,
    env: &str,
) -> Result<Report> {
    let what = "reading the verdict";
    let bad = |detail: String| Error::Protocol { what, detail };
    let verdict: StoredVerdict = parse(&record, what)?;
    let decision: Decision = parse(&Value::from(verdict.verdict.decision.as_str()), what)?;
    if verdict.verdict.contract_id != contract.id
        || verdict.verdict.tenant_id != contract.contract.key.tenant
        || u32::try_from(verdict.verdict.contract_version).ok()
            != Some(contract.contract.key.version)
        || verdict.verdict.artifact_digest != artifact.digest()
        || verdict.verdict.environment_id != env
    {
        return Err(bad(
            "the verdict is for another contract, artifact or environment".into(),
        ));
    }
    let obligations: Vec<Obligation> = parse(&contract.obligations, "reading the contract")?;

    let path = format!(
        "/v1/evidence?tenant={}&contract={}&artifact={}",
        segment(&contract.contract.key.tenant),
        contract.id,
        segment(artifact.digest())
    );
    let listed = api
        .get(&path, "listing evidence")
        .await?
        .ok_or_else(|| bad("the evidence list is missing".into()))?;
    let Value::Array(listed) = listed else {
        return Err(Error::Protocol {
            what: "listing evidence",
            detail: "the evidence list is not a list".into(),
        });
    };

    // Recompute generated proofs over the judged bytes, independently of
    // the stored result. A changed witness or digest invalidates the record.
    let proofs = if obligations.iter().any(|o| o.kind.as_str() == "model") {
        let (checks, _) = frozen_checks(&contract)?;
        let named = named_checks(&checks, &obligations)?;
        crate::decision::prepare(
            dir,
            &artifact,
            &named,
            &crate::contract::frozen_files(&contract)?,
            &obligations,
        )
        .map_err(|_| bad("the model or decision does not match the judged files".into()))?
    } else {
        BTreeMap::new()
    };

    // Start from the frozen set. Equal counts alone miss a duplicated row
    // that replaces another requirement. Preserve the server's display order.
    if !obligations.iter().any(|o| o.mandatory) {
        return Err(bad("the contract has no mandatory obligation".into()));
    }
    let mut pending = BTreeMap::new();
    for o in obligations {
        if pending.insert(o.id.clone(), o).is_some() {
            return Err(bad("the contract repeats an obligation ID".into()));
        }
    }
    let mut judged = Vec::with_capacity(pending.len());
    let mut cited = BTreeSet::new();
    for row in &verdict.verdict.obligations {
        let obligation = pending.remove(&row.obligation_id).ok_or_else(|| {
            if judged
                .iter()
                .any(|r: &Judged| r.obligation.id == row.obligation_id)
            {
                bad(format!(
                    "duplicate result for obligation `{}`",
                    row.obligation_id
                ))
            } else {
                bad(format!(
                    "obligation `{}` is not in the frozen contract",
                    row.obligation_id
                ))
            }
        })?;
        for &id in &row.evidence_ids {
            if !cited.insert(id) {
                return Err(bad(format!("evidence #{id} is cited more than once")));
            }
        }
        judged.push(Judged {
            obligation,
            state: parse(&Value::from(row.state.as_str()), what)?,
            evidence_ids: row.evidence_ids.clone(),
        });
    }
    if let Some(id) = pending.keys().next() {
        return Err(bad(format!("the result for obligation `{id}` is missing")));
    }
    // Other attempts can have the same artifact. Check only the observations
    // cited by this decision. A later attempt must not change its meaning.
    let mut weighed = BTreeMap::new();
    for raw in listed {
        let e: StoredEvidence = parse(&raw, "listing evidence")?;
        let id = e.id;
        if cited.contains(&id) && weighed.insert(id, (e, raw)).is_some() {
            return Err(bad(format!("evidence #{id} occurs more than once")));
        }
    }
    // An API judgment may weigh several attempts. CLI runs identify their
    // own attempt and create fresh evidence rows even when reusing a pass.
    let attempt = verdict
        .verdict
        .runner_id
        .split_once(' ')
        .and_then(|(runner, id)| (runner == RUNNER && id.starts_with("att-")).then_some(id));
    let mut outcomes = Vec::with_capacity(judged.len());
    for row in &judged {
        let want = &row.obligation.evidence_requirement.producer;
        let mut views = Vec::with_capacity(row.evidence_ids.len());
        for id in &row.evidence_ids {
            let (stored, _) = weighed
                .get(id)
                .ok_or_else(|| bad(format!("evidence #{id} it cites cannot be found")))?;
            let e = &stored.evidence;
            if e.contract_id != contract.id
                || attempt.is_some_and(|id| id != e.attempt_id)
                || e.tenant_id != contract.contract.key.tenant
                || e.obligation_id != row.obligation.id
                || e.artifact_digest != artifact.digest()
                || e.environment_id.as_deref() != Some(env)
                || !e.artifact_match
                || (e.procedure_id.as_ref() != Some(want)
                    && e.producer_identity.as_ref() != Some(want))
            {
                return Err(bad(format!(
                    "evidence #{id} does not match obligation `{}` for these files",
                    row.obligation.id
                )));
            }
            let obs = &e.observation;
            if let Some(proof) = proofs.get(want) {
                let expected = proof.outcome().observation(1);
                if obs["model_proof"] != proof.evidence
                    || obs["result"] != expected["result"]
                    || obs["exit_code"] != expected["exit_code"]
                    || obs["reason_code"] != expected["reason_code"]
                {
                    return Err(bad(format!(
                        "evidence #{id} disagrees with the decision table"
                    )));
                }
            } else if obs.get("model_proof").is_some() {
                return Err(bad(format!("evidence #{id} has no matching model check")));
            }
            // CLI passes always record zero. Other collectors need not
            // represent their result as a process exit.
            if attempt.is_some() && obs["result"] == "pass" && obs["exit_code"].as_i64() != Some(0)
            {
                return Err(bad(format!(
                    "evidence #{id} records a pass for obligation '{}' without a zero exit code",
                    row.obligation.id
                )));
            }
            views.push(EvidenceView {
                fresh: true,
                result: parse(&obs["result"], what)?,
                complete: e.collection_status == "complete",
                confidence: obs.get("confidence").and_then(Value::as_f64),
            });
        }
        if obligation_state(&row.obligation, &views) != row.state {
            return Err(bad(format!(
                "the result for obligation `{}` disagrees with its evidence",
                row.obligation.id
            )));
        }
        outcomes.push(ObligationOutcome {
            mandatory: row.obligation.mandatory,
            state: row.state,
        });
    }
    if verdict.verdict.evaluator_version != EVALUATOR_VERSION {
        return Err(bad("the evaluator version is not supported".into()));
    }
    if !matches!(decision, Decision::Blocked | Decision::NeedsClarification)
        && compose(&outcomes) != decision
    {
        return Err(bad(
            "the decision disagrees with the obligation results".into()
        ));
    }
    let (evidence, evidence_records) = weighed.into_values().unzip();
    Ok(Report {
        record,
        contract_record,
        evidence_records,
        verdict,
        decision,
        contract,
        judged,
        evidence,
        artifact,
        settled: false,
        labels: None,
        notes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_says_something_short_with_no_control_character() {
        // A variable no environment sets, so only the flag's value counts.
        let label = |v: &str| label("--model", "OSS_VERDICT_TEST_NO_SUCH", Some(v.into()));
        assert_eq!(
            label("model-x 2 (high)").unwrap().as_deref(),
            Some("model-x 2 (high)")
        );
        assert_eq!(label(&"x".repeat(200)).unwrap().map(|l| l.len()), Some(200));
        // The whitespace around a label is not part of it, or of its length.
        assert_eq!(label(" padded\t\n").unwrap().as_deref(), Some("padded"));
        let padded = format!("  {}  ", "x".repeat(200));
        assert_eq!(label(&padded).unwrap().map(|l| l.len()), Some(200));
        for bad in [
            "",
            "  ",
            "a\nb",
            "a\tb",
            "a\u{7f}",
            &"x".repeat(201),
            &"é".repeat(101),
        ] {
            let e = label(bad).unwrap_err().to_string();
            assert!(e.starts_with("--model takes a label"), "{bad:?}: {e}");
            assert!(!e.contains('\n'), "{e}");
        }
        assert_eq!(
            super::label("--model", "OSS_VERDICT_TEST_NO_SUCH", None).unwrap(),
            None
        );
    }

    #[test]
    fn the_default_runs_one_check_per_cpu_and_2_gib() {
        let jobs = |cpus: usize, gib: Option<f64>| {
            let memory = gib.map(|g| (g * (1u64 << 30) as f64) as u64);
            jobs_for(NonZeroUsize::new(cpus).unwrap(), memory).get()
        };
        for (cpus, gib, want) in [
            (1, 1.0, 1),
            (1, 2.0, 1),
            (2, 2.0, 1),
            (2, 4.0, 2),
            (4, 8.0, 4),
            (8, 7.0, 3),
            (8, 12.2, 6),
            (16, 128.0, 16),
            (4, 0.5, 1),
        ] {
            assert_eq!(jobs(cpus, Some(gib)), want, "{cpus} CPUs, {gib} GiB");
        }
        // Memory unknown: the CPUs alone.
        assert_eq!(jobs(8, None), 8);
    }

    #[test]
    fn checks_start_longest_first_and_unrecorded_ones_before_them() {
        let checks: Vec<Check> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|id| Check {
                id: (*id).into(),
                run: "true".into(),
                expect: None,
                unavailable_exit: None,
                measurement: false,
                timeout_secs: 1.try_into().unwrap(),
                files: Vec::new(),
                inputs: Vec::new(),
            })
            .collect();
        let order = |took: &[(&str, u64)]| {
            let took = took.iter().map(|(id, ms)| ((*id).into(), *ms)).collect();
            let mut checks: Vec<&Check> = checks.iter().collect();
            longest_first(&mut checks, &took);
            checks
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>()
                .concat()
        };
        // No history: the contract's order.
        assert_eq!(order(&[]), "abcde");
        // Whole seconds count: the three of about a second keep the
        // contract's order, whichever was a little slower.
        assert_eq!(
            order(&[
                ("a", 1_020),
                ("b", 1_090),
                ("c", 1_004),
                ("d", 3_050),
                ("e", 2_999)
            ]),
            "deabc"
        );
        // The ones never recorded first, in the contract's order; a time of
        // nothing is still a time; a check no longer in the contract is
        // ignored.
        assert_eq!(order(&[("a", 1_500), ("c", 0), ("x", 9_000)]), "bdeac");
    }

    #[test]
    fn only_checks_that_ran_out_of_memory_at_once_run_again_one_at_a_time() {
        assert_eq!(retry_one_at_a_time(Some(1), 2), Some(1));
        assert_eq!(retry_one_at_a_time(Some(3), 16), Some(3));
        // One at a time already: there is nothing left to try.
        assert_eq!(retry_one_at_a_time(Some(1), 1), None);
        // No kill: the checks' results stand.
        assert_eq!(retry_one_at_a_time(None, 2), None);
        assert_eq!(retry_one_at_a_time(None, 1), None);
    }

    #[test]
    fn running_out_of_memory_says_how_many_were_killed_and_what_to_try() {
        let text = out_of_memory(2, None).to_string();
        assert!(text.starts_with("the machine ran out of memory while the checks ran"));
        assert!(text.contains("killed 2 processes"), "{text}");
        // The checks ran one at a time, so fewer at once is nothing to try.
        assert!(!text.contains("--jobs"), "{text}");
        assert!(!text.contains('\n'), "{text}");
        let stopped = Stopped {
            id: "tests",
            why: check::CouldNotRun {
                reason: "stopped by SIGKILL (exit 137)".into(),
            },
            others_left: false,
        };
        let text = out_of_memory(1, Some(&stopped)).to_string();
        assert!(
            text.ends_with("Run again on a machine with more memory."),
            "{text}"
        );
        assert!(
            text.contains("killed 1 process to free memory (OOM), and check `tests` could not run (stopped by SIGKILL (exit 137))"),
            "{text}"
        );
    }
}
