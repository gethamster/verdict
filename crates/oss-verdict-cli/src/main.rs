use clap::{error::ErrorKind, CommandFactory, Parser, Subcommand};
use oss_verdict_cli::artifact::{self, Source};
use oss_verdict_cli::contract::{self, ContractFile, Project, FILE};
use oss_verdict_cli::flow::{self, Ended, Options, Report};
use oss_verdict_cli::place::Place;
use oss_verdict_cli::render::{self, Format};
use oss_verdict_cli::status::{Status, StatusFormat};
use oss_verdict_cli::{
    cache, check, demo, extends, init, Error, Result, EXIT_ACCEPT, EXIT_ERROR, EXIT_REJECT,
    EXIT_UNDECIDED,
};
use std::io::Write;
use std::path::PathBuf;

const TOP: &str = "\
{about}

Start here:
  oss-verdict demo      See a check pass and fail
  oss-verdict init      Create a contract for this project
  oss-verdict freeze    Freeze the contract before you change the files
  oss-verdict run       Run the checks after you change the files

{usage-heading} {usage}

{all-args}{after-help}";

const EXIT_CODES: &str = "\
Exit codes: 0 accept, 1 reject, 2 undecided, 3 error, 4 unavailable (retry).";

const EXTENDS_EXIT_CODES: &str = "\
Exit codes: 0 NEW extends OLD, 1 it does not, 3 error (a file that cannot be \
read or is not a contract, or two contracts for different projects or threads).";

const TRACE_EXIT_CODES: &str = "\
Exit codes: 0 the thread has traces, 2 it has none, 3 error (including a store \
that keeps no traces), 4 unavailable (retry).";

/// Check the files against a contract. See which requirements pass.
#[derive(Parser)]
#[command(
    name = "oss-verdict",
    version,
    help_template = TOP,
    after_help = EXIT_CODES,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// See a check pass and fail in a sample project
    Demo,
    /// Write a starter contract that runs this project's tests
    ///
    /// Writes .oss-verdict/contract.toml with a check that runs `cargo test`,
    /// `go test ./...`, `pytest` or `npm test`, by the project's manifest. For
    /// Rust and Go, whose test runners pass with no tests, a second check
    /// requires at least one test. For any other project the check fails until
    /// you set it. Never overwrites a contract.
    Init {
        /// The project directory
        #[arg(value_name = "DIR", default_value = ".")]
        dir: PathBuf,
    },
    /// Validate contracts without running checks or freezing them
    Validate {
        #[command(flatten)]
        at: At,
    },
    /// Freeze the contract before you change the files
    ///
    /// A frozen contract never changes. To change it, bump `version` in the
    /// file and freeze again. The files a check lists (`files`) are frozen
    /// with it, by their SHA-256. With --all, freezes the standing contract
    /// and every change contract, and prints a line for each. With more
    /// than one --contract, freezes each of those files' contracts, and
    /// prints a line for each.
    Freeze {
        #[command(flatten)]
        at: At,
    },
    /// Run the frozen checks on these files and get a verdict
    ///
    /// If these files already have a verdict in this environment, it is shown
    /// and nothing runs, except contracts with unavailable or measurement
    /// checks, which refresh the verdict (requiring verdict:redo). A check
    /// that declares `inputs` is not run while the
    /// files they name are the same as when it last passed for this contract
    /// and environment: that pass is recorded again for these files, and the
    /// verdict names the checks that were not run. Use --no-reuse to
    /// disable this shortcut when judging new files.
    /// Checks run one at a time unless the contract says
    /// `parallel = true`, its promise that they share no ports, temporary
    /// files or other state; then they run at the same time. A declared
    /// unavailable exit records unknown evidence and other checks continue.
    /// If a check cannot run, the others are stopped and nothing is recorded: fix
    /// the cause and run again. With --fail-fast, the first fail of a check
    /// behind a mandatory obligation stops the others too, and the run
    /// rejects. Like any verdict, that reject stands for these files,
    /// contract and environment, so the stopped checks never run on them: to
    /// see every failure, run without --fail-fast first, or change the files.
    /// With --redo REASON, files that already have a verdict are judged
    /// again and the result recorded as a new revision of it, which then
    /// counts; on a service that authenticates this needs `verdict:redo`.
    /// On Linux, if the kernel killed a process because memory ran out while
    /// the checks ran at the same time, they all run again, once, one at a
    /// time. If memory ran out with one check at a time, nothing is recorded
    /// either: run again with more memory.
    ///
    /// With --all, judges the files against the standing contract and then
    /// every change contract (.oss-verdict/changes/<name>/contract.toml, in
    /// the order of the names), each with a verdict of its own. Every one
    /// must be frozen, or no check of any runs. Prints one line per contract,
    /// `TENANT/PROJECT/THREAD vN` and its decision; the verdicts themselves
    /// go to stderr unless --quiet. Exits 0 only when every contract accepts
    /// and 1 when any rejects; otherwise 3 if one could not be judged, else
    /// 4 if the service was unavailable for one, else 2. With --fail-fast,
    /// also stops at the first contract that does not accept: the later ones
    /// are not judged.
    ///
    /// With more than one --contract, judges the files against each of
    /// those files' contracts, in the order given, and prints and exits as
    /// with --all.
    #[command(after_help = EXIT_CODES)]
    Run {
        #[command(flatten)]
        at: At,
        /// With --all: also require every contract the commit REV holds
        /// (such as the branch the work started from) to be among the ones
        /// judged, unchanged or with a higher `version`. A contract that was
        /// deleted, or changed without a higher version, stops the run
        /// before any check, with exit 3
        #[arg(long, value_name = "REV", requires = "all")]
        base: Option<String>,
        /// If this run passes, declare a repair of an earlier acceptance in
        /// the same project. A link records a claim. To retry only the link,
        /// use outcome VERDICT boomerang --corrected-by REPAIR.
        #[arg(long, value_name = "VERDICT", value_parser = verdict_number, conflicts_with = "all")]
        fixes: Option<i64>,
        /// Do not show progress or check output
        #[arg(long, short)]
        quiet: bool,
        /// Show the progress, but of the checks' output only the last 50
        /// lines of each check that failed or could not run, once it has
        /// ended. Nothing a check that passed printed is shown. Default:
        /// $OSS_VERDICT_BRIEF (1 or true; 0 or false), else off. With
        /// --quiet, nothing is shown
        #[arg(
            long,
            value_name = "BOOL",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "true"
        )]
        brief: Option<String>,
        /// How many checks to run at once, when the contract says
        /// `parallel = true`. Default: $OSS_VERDICT_JOBS, else the number of
        /// CPUs, but no more than one per 2 GiB of memory
        #[arg(long, short, value_name = "N")]
        jobs: Option<String>,
        /// Stop at the first fail of a check behind a mandatory obligation:
        /// kill the checks still running, start no more, and reject. The
        /// verdict names the checks that did not run. Default:
        /// $OSS_VERDICT_FAIL_FAST (1 or true; 0 or false), else off
        #[arg(
            long,
            value_name = "BOOL",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "true"
        )]
        fail_fast: Option<String>,
        /// How to print the verdict
        #[arg(long, value_enum, default_value_t = Format::Markdown)]
        format: Format,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
        #[command(flatten)]
        hashes: Hashes,
        #[command(flatten)]
        tracked: Tracked,
        /// The environment this run's evidence is collected in. Default:
        /// $OSS_VERDICT_ENV, else the OS and architecture (e.g. macos-aarch64)
        #[arg(
            long,
            value_name = "ID",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        env: Option<String>,
        /// The trace thread of the agent doing this work: its spans'
        /// `verdict.thread.id`, else their `gen_ai.conversation.id`. Record the
        /// run to the service that reads those traces; a correction marked as
        /// coming after acceptance in that thread then becomes a boomerang on
        /// this verdict. Default: $OSS_VERDICT_TRACE_THREAD
        #[arg(
            long,
            value_name = "ID",
            env = "OSS_VERDICT_TRACE_THREAD",
            hide_env = true,
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        trace_thread: Option<String>,
        /// The model that did the work being judged, recorded on this run's
        /// attempt: a label of your choosing, such as the model's id.
        /// Default: $OSS_VERDICT_MODEL
        #[arg(
            long,
            value_name = "NAME",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        model: Option<String>,
        /// The harness (the agent or tooling) that did the work being
        /// judged, recorded on this run's attempt: a label of your choosing.
        /// Default: $OSS_VERDICT_HARNESS
        #[arg(
            long,
            value_name = "NAME",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        harness: Option<String>,
        #[command(flatten)]
        work: Box<WorkArgs>,
        /// Run every check again for files that already have a verdict in
        /// this environment, and record the result as a new revision of it,
        /// with REASON (say why, such as a flaky test or a missing tool).
        /// The newest revision is the one that counts; the earlier ones
        /// stay recorded. Exits 3, before any check runs, when the files
        /// have no verdict there or the token's credential does not allow
        /// `verdict:redo`; and 2 when another run redid the verdict first
        #[arg(
            long,
            value_name = "REASON",
            hide_short_help = true,
            help_heading = "Advanced",
            conflicts_with = "all"
        )]
        redo: Option<String>,
        /// Disable reuse of individual checks. An existing verdict for
        /// these exact files still stands. See --redo for re-evaluation.
        #[arg(long)]
        no_reuse: bool,
    },
    /// Show the verdict for these files
    ///
    /// Exits like `run`, and 2 when these files have no verdict yet. With
    /// --all, prints one line per contract as `run --all` does, the
    /// verdicts themselves on stderr, and exits as it does; so too with
    /// more than one --contract, for those files' contracts. With --checks,
    /// prints instead one line per check, `ID WORD`, saying what `run`
    /// would do with it now: `judged` (these files already have a verdict,
    /// so nothing would run), `reuse` (its recorded pass would be reused)
    /// or `run`; the verdict, if there is one, goes to stderr.
    #[command(after_help = EXIT_CODES)]
    Show {
        #[command(flatten)]
        at: At,
        /// How to print the verdict
        #[arg(long, value_enum, default_value_t = Format::Markdown)]
        format: Format,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
        #[command(flatten)]
        hashes: Hashes,
        #[command(flatten)]
        tracked: Tracked,
        /// The environment whose verdict to show. Default: $OSS_VERDICT_ENV,
        /// else the OS and architecture
        #[arg(
            long,
            value_name = "ID",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        env: Option<String>,
        /// Show the verdict for a commit's files instead of the files in
        /// DIR, reading its contract from that commit. DIR may be a bare
        /// repository. Your work tree is not touched: REV is checked out
        /// into a private temporary folder. With --contract, FILE is a path
        /// inside the commit, relative to DIR
        #[arg(
            long,
            value_name = "REV",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        commit: Option<String>,
        /// Show only a verdict that CALLER issued with its credential on a
        /// service that authenticates; any other is "no verdict" (exit 2). A
        /// merge gate always passes it. Default: $OSS_VERDICT_ISSUED_BY
        #[arg(
            long,
            value_name = "CALLER",
            env = "OSS_VERDICT_ISSUED_BY",
            hide_env = true,
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        issued_by: Option<String>,
        /// Print, instead of the verdict, one line per check that an
        /// obligation names, in the contract's order: the check's id, a
        /// space, and what `run` would do with it now: `judged`, `reuse` or
        /// `run`. The verdict, if there is one, goes to stderr. Nothing is
        /// recorded. Prints no line when a run would refuse: the contract
        /// is not frozen, or differs from the frozen one. For one contract
        /// and the files in DIR
        #[arg(long, conflicts_with_all = ["all", "commit", "quiet"])]
        checks: bool,
        /// Print nothing: the exit code alone says whether these files have
        /// an accepting verdict. Errors still go to stderr
        #[arg(long, short)]
        quiet: bool,
    },
    /// Group obligations by status and show the evidence behind them
    ///
    /// Reads one contract and its verdict for these files without running
    /// any checks. With --input, reads a saved status or MCP result instead.
    /// The exit code then describes that snapshot alone. Use show for gates.
    #[command(after_help = EXIT_CODES)]
    Status {
        /// The project directory
        #[arg(value_name = "DIR", default_value = ".")]
        dir: PathBuf,
        /// Read a saved status object or MCP result from FILE (- for stdin)
        #[arg(long, value_name = "FILE", conflicts_with_all = [
            "dir", "contract", "store", "server", "env", "tracked_list", "no_cache"
        ])]
        input: Option<PathBuf>,
        /// How to print the status
        #[arg(long, value_enum, default_value_t = StatusFormat::Text)]
        format: StatusFormat,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
        /// The contract file, if not .oss-verdict/contract.toml in DIR
        #[arg(long, value_name = "FILE")]
        contract: Option<PathBuf>,
        /// The environment whose verdict to show. Default: $OSS_VERDICT_ENV,
        /// else the OS and architecture
        #[arg(long, value_name = "ID")]
        env: Option<String>,
        #[command(flatten)]
        records: Records,
        #[command(flatten)]
        hashes: Hashes,
        #[command(flatten)]
        tracked: Tracked,
    },
    /// Check if the new contract keeps each requirement
    ///
    /// OLD and NEW are two versions of one contract, each a TOML contract
    /// file or a Markdown document that holds one. NEW extends OLD when it
    /// has a higher `version` and keeps every obligation and check of OLD
    /// with what it demands unchanged; it may add obligations and checks,
    /// and tighten the ones it keeps. Prints one line saying what NEW adds,
    /// or one line per reason it does not extend OLD. Reads only the two
    /// files: it needs no store and runs no check.
    #[command(after_help = EXTENDS_EXIT_CODES)]
    Extends {
        /// The contract as it was
        #[arg(value_name = "OLD")]
        old: PathBuf,
        /// The contract as it is now
        #[arg(value_name = "NEW")]
        new: PathBuf,
        /// How to print the result
        #[arg(long, value_enum, default_value_t = ExtendsFormat::Text)]
        format: ExtendsFormat,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
    },
    /// Print a shell completion script
    ///
    /// For example, in zsh: `oss-verdict completions zsh > ~/.zfunc/_oss-verdict`.
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Show what the traces say about a thread
    ///
    /// Spans, model calls with their tokens and cost, the checks the spans
    /// report, and events such as corrections after acceptance. Reads them
    /// from a service that follows ClickHouse (`--server`), or from the
    /// Postgres database such a service writes to (`--store postgres://…`).
    #[command(after_help = TRACE_EXIT_CODES)]
    Traces {
        /// The thread: its `gen_ai.conversation.id`, or `verdict.thread.id`
        /// where spans set it
        #[arg(value_name = "THREAD", value_parser = clap::builder::NonEmptyStringValueParser::new())]
        thread: String,
        /// How to print the summary
        #[arg(long, value_enum, default_value_t = TraceFormat::Markdown)]
        format: TraceFormat,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
        #[command(flatten)]
        place: Where,
    },
    /// Record what happened to accepted work afterwards
    ///
    /// `boomerang`: it had to be corrected. `clean`: it was looked at later and
    /// held. VERDICT is the number in the Verdict row `run` and `show` print
    /// (`1` for `#1`). Only accepted verdicts have outcomes, and an outcome
    /// cannot be withdrawn.
    Outcome {
        /// The verdict's number
        #[arg(value_name = "VERDICT", value_parser = verdict_number)]
        verdict: i64,
        #[arg(value_enum)]
        label: Label,
        /// Declare an accepted repair by its verdict ID. Use with boomerang.
        /// This retries only the original link, without running any checks.
        #[arg(long, value_name = "REPAIR", value_parser = verdict_number, conflicts_with_all = ["cites", "note"])]
        corrected_by: Option<i64>,
        /// What it cites, for example a decision or an issue URL
        #[arg(long, value_name = "TEXT")]
        cites: Option<String>,
        /// A short note
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        #[command(flatten)]
        records: Records,
    },
    /// Show how much accepted work has no reported correction
    ///
    /// Count each file set once per contract across environments. Show time
    /// since acceptance separately from clean checks. Use --window-days
    /// to compare work of a minimum age. In JSON, so_far covers the latest
    /// work and the original rate defaults to seven days.
    ///
    /// With --by, instead one row for each model, harness or kind recorded on
    /// the attempts started in the last --since-days days: how many attempts,
    /// how many were accepted and rejected, how many accepted ones came back,
    /// and what they cost and took in all.
    Rate {
        /// Count attempts by this label instead, one row per value; attempts
        /// without one are counted as (none)
        #[arg(long, value_name = "LABEL")]
        by: Option<RateBy>,
        /// With --by, count the attempts started in the last DAYS days
        /// (--last and --window-days do not apply)
        #[arg(long, value_name = "DAYS", default_value_t = 30, requires = "by",
              value_parser = clap::value_parser!(u32).range(1..=3650))]
        since_days: u32,
        /// Maximum number of eligible file sets to count
        #[arg(long, value_name = "N", default_value_t = 50, conflicts_with = "by",
              value_parser = clap::value_parser!(u32).range(1..=1000))]
        last: u32,
        /// Minimum age in days. Use 0 for all ages.
        #[arg(long, value_name = "DAYS", conflicts_with = "by",
              value_parser = clap::value_parser!(u32).range(0..=3650))]
        window_days: Option<u32>,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        records: Records,
    },
    /// Compare the results for the same inputs
    ///
    /// Use two saved JSON captures. With --probe, run a trusted program twice
    /// per subject instead. It receives the subject as its only argument.
    /// It must print a JSON array of {"input": ..., "output": {...}}.
    /// A difference does not select a winner.
    #[command(after_help = "Exit codes: 0 complete, 2 missing or inconsistent results, 3 error.")]
    Compare {
        before: PathBuf,
        after: PathBuf,
        /// Path to a trusted local executable. No shell is used.
        #[arg(long, value_name = "PROGRAM")]
        probe: Option<PathBuf>,
        /// Print all differences and unresolved inputs as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print the instructions for a coding agent
    ///
    /// The copy that matches this binary. Put it where your agent reads skills,
    /// for example `mkdir -p .claude/skills/oss-verdict && oss-verdict skill >
    /// .claude/skills/oss-verdict/SKILL.md`.
    Skill,
}

/// The attempt label `rate --by` counts by.
#[derive(Clone, Copy, clap::ValueEnum)]
enum RateBy {
    /// The model, from `run --model`
    Model,
    /// The harness, from `run --harness`
    Harness,
    /// The kind of work, from `run --kind`
    Kind,
}

impl RateBy {
    fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Harness => "harness",
            Self::Kind => "kind",
        }
    }
}

/// How to print what `extends` found.
#[derive(Clone, Copy, clap::ValueEnum)]
enum ExtendsFormat {
    /// One line saying what NEW adds, or one line per reason
    Text,
    /// One object with the same facts
    Json,
}

/// How to print a trace summary.
#[derive(Clone, Copy, clap::ValueEnum)]
enum TraceFormat {
    /// For people, terminals and GitHub
    Markdown,
    /// The summary as the service returned it
    Json,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Label {
    Boomerang,
    Clean,
}

/// What the work a run judges was and took, recorded on its attempt.
#[derive(clap::Args)]
struct WorkArgs {
    /// The kind of work being judged, recorded on this run's attempt: a
    /// label of your choosing, such as `fix` or `feature`.
    /// Default: $OSS_VERDICT_KIND
    #[arg(
        long,
        value_name = "TEXT",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    kind: Option<String>,
    /// What the work being judged cost, in US dollars, recorded on this
    /// run's attempt: a number of 0 or more, such as 0.25.
    /// Default: $OSS_VERDICT_COST_USD
    #[arg(
        long,
        value_name = "NUMBER",
        allow_hyphen_values = true,
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    cost_usd: Option<String>,
    /// How long the work being judged took, in seconds, recorded on this
    /// run's attempt: a number of 0 or more.
    /// Default: $OSS_VERDICT_DURATION_SECS
    #[arg(
        long,
        value_name = "NUMBER",
        allow_hyphen_values = true,
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    duration_secs: Option<String>,
}

/// Whose records, and where, for commands that judge no files.
#[derive(clap::Args)]
struct Records {
    /// The organization
    #[arg(
        long,
        env = "OSS_VERDICT_TENANT",
        hide_env_values = true,
        default_value = "local",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    tenant: String,
    #[command(flatten)]
    place: Where,
}

/// Where the records are.
#[derive(clap::Args)]
struct Where {
    /// Where records are kept: postgres://…, sqlite://PATH or memory.
    /// Default: $OSS_VERDICT_STORE, else a SQLite file in your data folder
    #[arg(
        long,
        value_name = "URL",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    store: Option<String>,
    /// Use a running oss-verdict-server instead of a local store, sent the
    /// token in $OSS_VERDICT_TOKEN. Default: $OSS_VERDICT_SERVER
    #[arg(
        long,
        value_name = "URL",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    server: Option<String>,
}

/// Whether to use the file hashes kept between runs.
#[derive(clap::Args)]
struct Hashes {
    /// Read every file, and keep no file hashes for later runs. Otherwise a
    /// file whose size, times and inode are unchanged since an earlier run
    /// hashed it is not read again; the hashes are kept in your cache
    /// folder, never with --server
    #[arg(long, hide_short_help = true, help_heading = "Advanced")]
    no_cache: bool,
}

impl Hashes {
    /// The folder that keeps file hashes for the files judged `at`, if one
    /// is used: never with --no-cache, and never when the records go to a
    /// service, whose verdicts gate merges.
    fn folder(&self, at: &At) -> Result<Option<PathBuf>> {
        let server = matches!(at.place()?, Place::Server(_));
        Ok((!self.no_cache && !server)
            .then(cache::default_dir)
            .flatten())
    }
}

/// Which files git tracks, where git has no index to say so.
#[derive(clap::Args)]
struct Tracked {
    /// For a work tree with no git index, such as an unpacked `git archive`
    /// with a new `.git`: FILE lists the files the commit tracks, one path
    /// per line from the top of the judged files, as `git ls-tree -r
    /// --name-only HEAD` prints them. A file it names is judged even when
    /// git ignores it, as a file in the index is, so the files get the
    /// digest a checkout of the commit has. Give `show` the list `run` was
    /// given. Default: $OSS_VERDICT_TRACKED_LIST
    #[arg(
        long,
        value_name = "FILE",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    tracked_list: Option<PathBuf>,
}

/// Which files, contract and records.
#[derive(clap::Args)]
struct At {
    /// The project directory
    #[arg(value_name = "DIR", default_value = ".")]
    dir: PathBuf,
    /// Where records are kept: sqlite://PATH, postgres://… or memory.
    /// Default: $OSS_VERDICT_STORE, else a SQLite file in your data folder
    #[arg(
        long,
        value_name = "URL",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    store: Option<String>,
    /// Use a running oss-verdict-server instead of a local store, sent the
    /// token in $OSS_VERDICT_TOKEN. Default: $OSS_VERDICT_SERVER
    #[arg(
        long,
        value_name = "URL",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    server: Option<String>,
    /// The organization the contract belongs to
    #[arg(
        long,
        env = "OSS_VERDICT_TENANT",
        hide_env_values = true,
        default_value = "local",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    tenant: String,
    /// The contract file, if not .oss-verdict/contract.toml in DIR. A file
    /// named *.md is a Markdown document holding the contract in its one
    /// "```toml oss-verdict-contract" block. May be given more than once:
    /// each FILE is then a contract of its own, taken in the order given
    /// and reported one line per contract, as with --all
    #[arg(
        long,
        value_name = "FILE",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    contract: Vec<PathBuf>,
    /// Every contract of the project: .oss-verdict/contract.toml, then each
    /// .oss-verdict/changes/<name>/contract.toml in the order of the names
    #[arg(long, conflicts_with = "contract")]
    all: bool,
}

impl At {
    fn project(&self) -> Result<Project> {
        match self.contract.first() {
            Some(path) => Project::load_from(&self.dir, path, &self.tenant),
            None => Project::load(&self.dir, &self.tenant),
        }
    }

    /// The contracts the command is about: the one [`At::project`] names,
    /// with --all the standing contract, then the change contracts, or the
    /// ones several --contract name, in the order given.
    fn projects(&self) -> Result<Vec<Project>> {
        if self.all {
            Project::load_all(&self.dir, &self.tenant)
        } else if self.contract.len() > 1 {
            Project::load_each(&self.dir, &self.contract, &self.tenant)
        } else {
            Ok(vec![self.project()?])
        }
    }

    /// Whether the command is about several contracts, each reported on a
    /// line of its own: with --all, or with more than one --contract.
    fn several(&self) -> bool {
        self.all || self.contract.len() > 1
    }

    fn place(&self) -> Result<Place> {
        Place::choose(self.store.clone(), self.server.clone())
    }

    /// Open the records for `p`, refusing a store among the judged files.
    async fn connect(&self, p: &Project) -> Result<oss_verdict_cli::api::Api> {
        let place = self.place()?;
        place.check_outside(&artifact::root(&p.dir)?)?;
        place.connect().await
    }
}

#[tokio::main]
async fn main() {
    oss_verdict_cli::exit_on_panic();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            let ok = matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion);
            std::process::exit(if ok { 0 } else { EXIT_ERROR });
        }
    };
    // On a stop signal the command is dropped and every running check is
    // killed, so nothing outlives the CLI.
    let code = tokio::select! {
        r = run(cli.command) => r,
        name = stop_signal() => {
            check::stop_all();
            artifact::stop_all();
            Err(Error::Local(format!("interrupted by {name}")))
        }
    };
    std::process::exit(code.unwrap_or_else(|e| {
        eprintln!("oss-verdict: {e}");
        e.exit_code()
    }));
}

/// Resolves with the signal's name on SIGINT, SIGTERM or SIGHUP; never if the
/// handlers cannot be installed.
#[cfg(unix)]
async fn stop_signal() -> &'static str {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut int), Ok(mut term), Ok(mut hup)) = (
        signal(SignalKind::interrupt()),
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = int.recv() => "SIGINT",
        _ = term.recv() => "SIGTERM",
        _ = hup.recv() => "SIGHUP",
    }
}

/// Resolves with the event's name on Ctrl-C, Ctrl-Break or the console
/// closing; never if the handlers cannot be installed, which it says.
#[cfg(windows)]
async fn stop_signal() -> &'static str {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
    let (mut c, mut brk, mut close) = match (ctrl_c(), ctrl_break(), ctrl_close()) {
        (Ok(c), Ok(brk), Ok(close)) => (c, brk, close),
        (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => {
            eprintln!(
                "oss-verdict: note: Ctrl-C cannot stop checks here ({e}); a check that hangs \
                 stops at its timeout"
            );
            return std::future::pending().await;
        }
    };
    tokio::select! {
        _ = c.recv() => "Ctrl-C",
        _ = brk.recv() => "Ctrl-Break",
        _ = close.recv() => "the console closing",
    }
}

async fn run(command: Command) -> Result<i32> {
    match command {
        Command::Demo => {
            let mut out = std::io::stdout().lock();
            demo::run(&mut out).await?;
            Ok(0)
        }
        Command::Init { dir } => {
            eprintln!("oss-verdict: {}", init::write(&dir)?);
            Ok(0)
        }
        Command::Validate { at } => {
            let projects = at.projects()?;
            for p in projects {
                println!("{}: valid", p.label());
                if init::has_placeholder(&p.contract) {
                    eprintln!("The example check always fails. Set the test command in {} before you freeze the contract.", p.file);
                }
                for rule in &p.contract.obligations {
                    if rule.applicability == "release" {
                        println!("  Release requirement {:?}  {:?}", rule.id, rule.scope);
                    }
                }
            }
            Ok(0)
        }
        Command::Freeze { at } => {
            let projects = at.projects()?;
            let api = at.connect(&projects[0]).await?;
            let mut frozen = Ok(());
            for p in &projects {
                frozen = match flow::freeze(&api, p).await {
                    Ok(stored) => {
                        contract_source(p);
                        let line = format!("{} {}\n", p.label(), stored.contract.digest);
                        emit(line.as_bytes(), "the frozen digest")
                    }
                    Err(e) => Err(e),
                };
                if frozen.is_err() {
                    break;
                }
            }
            close(&api).await;
            frozen?;
            Ok(0)
        }
        Command::Run {
            at,
            quiet,
            brief,
            jobs,
            fail_fast,
            format,
            json,
            hashes,
            tracked,
            env,
            trace_thread,
            model,
            harness,
            work,
            redo,
            base,
            fixes,
            no_reuse,
        } => {
            if json && at.several() {
                return Err(Error::Usage(
                    "--json requires one contract. Specify one file with --contract.".into(),
                ));
            }
            let format = if json { Format::Json } else { format };
            Place::no_password_in_flag(at.store.as_deref())?;
            let tracked = flow::tracked_list(tracked.tracked_list)?;
            let redo = flow::redo_reason(redo)?;
            let model = flow::label("--model", "OSS_VERDICT_MODEL", model)?;
            let harness = flow::label("--harness", "OSS_VERDICT_HARNESS", harness)?;
            let WorkArgs {
                kind,
                cost_usd,
                duration_secs,
            } = *work;
            let work = oss_verdict_store::AttemptWork {
                kind: flow::label("--kind", "OSS_VERDICT_KIND", kind)?,
                cost_usd: flow::amount("--cost-usd", "OSS_VERDICT_COST_USD", cost_usd)?,
                duration_secs: flow::amount(
                    "--duration-secs",
                    "OSS_VERDICT_DURATION_SECS",
                    duration_secs,
                )?,
            };
            let jobs = flow::jobs_given(jobs)?;
            let fail_fast = flow::fail_fast_or_default(fail_fast)?;
            let brief = flow::brief_or_default(brief)?;
            if let Some(rev) = &base {
                // Read from git's objects: the work tree is not touched.
                let tree = artifact::commit_tree(&at.dir, rev)?;
                let held = artifact::contracts_in_tree(&at.dir, &tree, rev)?;
                contract::still_judged(&at.dir, rev, &held)?;
            }
            if fixes.is_some() && (at.several() || at.place()?.keeps_nothing()) {
                return Err(Error::Usage(
                    "--fixes requires one contract and a persistent store".into(),
                ));
            }
            let projects = at.projects()?;
            let p = &projects[0];
            projects.iter().for_each(contract_source);
            let env = flow::env_or_default(env)?;
            let api = at.connect(p).await?;
            let keeps_nothing = at.place()?.keeps_nothing();
            let opts = Options {
                env,
                change: flow::change_from_env()?,
                source: Source::Auto,
                cache: hashes.folder(&at)?,
                tracked,
                echo: !quiet,
                brief,
                jobs: jobs.unwrap_or_else(flow::default_jobs),
                jobs_given: jobs.is_some(),
                fail_fast,
                // Only a store that keeps nothing may freeze for the run.
                freeze: keeps_nothing,
                trace_thread: trace_thread_of(trace_thread)?,
                model,
                harness,
                work,
                redo,
                reuse: !no_reuse && !keeps_nothing,
            };
            if at.several() {
                let code = flow::run_all(&api, &projects, &opts, &mut |p, ended| {
                    print_one_of_all(p, ended, (!quiet).then_some(format), render::output)
                })
                .await;
                close(&api).await;
                return code;
            }
            let report = match fixes {
                Some(id) => flow::run_repair(&api, p, &opts, id).await,
                None => flow::run(&api, p, &opts).await,
            };
            close(&api).await;
            print(&report?, format, render::output)
        }
        Command::Show {
            at,
            format,
            json,
            hashes,
            tracked,
            env,
            commit,
            issued_by,
            checks,
            quiet,
        } => {
            if json && at.several() {
                return Err(Error::Usage(
                    "--json requires one contract. Specify one file with --contract.".into(),
                ));
            }
            if json && (checks || quiet) {
                return Err(Error::Usage(
                    "Remove --quiet and --checks to use --json.".into(),
                ));
            }
            let format = if json { Format::Json } else { format };
            let tracked = flow::tracked_list(tracked.tracked_list)?;
            if tracked.is_some() && commit.is_some() {
                return Err(Error::Usage(
                    "--tracked-list (or $OSS_VERDICT_TRACKED_LIST) cannot be used with --commit: \
                     a commit's files are checked out with git's own index, so there is nothing \
                     for a list to stand in for"
                        .into(),
                ));
            }
            let tracked = tracked.as_ref();
            let env = flow::env_or_default(env)?;
            let issued_by = issued_by.filter(|c| !c.trim().is_empty());
            let (projects, artifact) = match &commit {
                None => (at.projects()?, None),
                Some(rev) => {
                    // Resolved once, so the contracts and the files are the same commit's.
                    let tree = artifact::commit_tree(&at.dir, rev)?;
                    let projects = if at.all {
                        let held = artifact::contracts_in_tree(&at.dir, &tree, rev)?;
                        let origin = format!(" in {rev}");
                        Project::all_from_texts(&at.dir, &held, &origin, &at.tenant)?
                    } else {
                        let standing = [PathBuf::from(FILE)];
                        let paths = if at.contract.is_empty() {
                            &standing[..]
                        } else {
                            &at.contract[..]
                        };
                        contract::named_once(paths, false)?;
                        let mut projects = Vec::with_capacity(paths.len());
                        for path in paths {
                            let text = artifact::file_in_tree(&at.dir, &tree, rev, path)?;
                            let name = format!("{} in {rev}", path.display());
                            projects.push(if contract::is_document(path) {
                                Project::from_document(&at.dir, &text, &name, &at.tenant)?
                            } else {
                                Project::from_text(&at.dir, &text, &name, &at.tenant)?
                            });
                        }
                        contract::distinct(&projects)?;
                        projects
                    };
                    // Off the async runtime, so a stop signal is still heard.
                    let (dir, rev) = (at.dir.clone(), rev.clone());
                    let exported =
                        tokio::task::spawn_blocking(move || artifact::at_commit(&dir, &tree, &rev))
                            .await
                            .map_err(|e| Error::Local(format!("exporting the commit: {e}")))??;
                    (projects, Some(exported))
                }
            };
            if checks && projects.len() > 1 {
                return Err(Error::Usage(
                    "--checks is about one contract: pass one --contract, not several".into(),
                ));
            }
            let p = &projects[0];
            let api = at.connect(p).await?;
            if at.several() {
                let code = show_all(
                    &api,
                    &projects,
                    artifact,
                    &hashes.folder(&at)?,
                    tracked,
                    &env,
                )
                .await
                .and_then(|shown| {
                    let mut codes = Vec::with_capacity(shown.len());
                    for (p, shown) in projects.iter().zip(shown) {
                        let ended = match shown {
                            Err(e) => Ended::Failed(e),
                            Ok(report) => match issued_or_not(report, issued_by.as_deref(), &env) {
                                Ok(report) => Ended::Judged(Box::new(report)),
                                Err(why) => Ended::NoVerdict(why),
                            },
                        };
                        if !quiet {
                            print_one_of_all(p, &ended, Some(format), render::shown)?;
                        }
                        codes.push(ended.exit_code());
                    }
                    Ok(flow::exit_code_of_all(codes))
                });
                close(&api).await;
                return code;
            }
            if checks {
                let cache = hashes.folder(&at)?;
                let shown = show_checks(&api, p, cache.as_deref(), tracked, &env).await;
                close(&api).await;
                let (shown, lines) = shown?;
                // The lines are all of stdout; the verdict is for the reader.
                let code = match issued_or_not(shown, issued_by.as_deref(), &env) {
                    Ok(report) => {
                        for note in &report.notes {
                            eprintln!("oss-verdict: note: {note}");
                        }
                        eprint!("{}", render::shown(&report, format));
                        report.exit_code()
                    }
                    Err(why) => {
                        eprintln!("oss-verdict: {why}");
                        EXIT_UNDECIDED
                    }
                };
                match lines {
                    Ok(lines) => emit(lines.as_bytes(), "the checks")?,
                    Err(why) => eprintln!(
                        "oss-verdict: note: no check is listed, because a run would refuse: {why}"
                    ),
                }
                return Ok(code);
            }
            let shown = match artifact {
                None => {
                    let cache = hashes.folder(&at)?;
                    flow::show(&api, p, Source::Auto, cache.as_deref(), tracked, &env).await
                }
                Some(a) => flow::show_artifact(&api, p, a, &env).await,
            };
            close(&api).await;
            match issued_or_not(shown?, issued_by.as_deref(), &env) {
                Ok(report) if quiet => Ok(report.exit_code()),
                Ok(report) => print(&report, format, render::shown),
                Err(_) if quiet => Ok(EXIT_UNDECIDED),
                Err(why) => {
                    eprintln!("oss-verdict: {why}");
                    Ok(EXIT_UNDECIDED)
                }
            }
        }
        Command::Status {
            dir,
            contract,
            records,
            env,
            hashes,
            tracked,
            input,
            format,
            json,
        } => {
            let format = if json { StatusFormat::Json } else { format };
            let status = if let Some(input) = input {
                Status::read(&input).await?
            } else {
                let at = At {
                    dir,
                    tenant: records.tenant,
                    contract: contract.into_iter().collect(),
                    store: records.place.store,
                    server: records.place.server,
                    all: false,
                };
                local_status(&at, env, hashes, tracked)
                    .await
                    .unwrap_or_else(|e| {
                        eprintln!("oss-verdict: {e}");
                        Status::error(&e)
                    })
            };
            emit(status.render(format).as_bytes(), "the status")?;
            Ok(status.exit_code())
        }
        Command::Extends {
            old,
            new,
            format,
            json,
        } => {
            let format = if json { ExtendsFormat::Json } else { format };
            let found = extends::compare(&ContractFile::read(&old)?, &ContractFile::read(&new)?)
                .map_err(|e| {
                    Error::Usage(format!("{} and {}: {e}", old.display(), new.display()))
                })?;
            let text = match format {
                ExtendsFormat::Text => found.text(),
                ExtendsFormat::Json => {
                    let json = serde_json::to_value(&found).expect("a comparison serializes");
                    format!("{json:#}\n")
                }
            };
            emit(text.as_bytes(), "the comparison")?;
            Ok(if found.extends {
                EXIT_ACCEPT
            } else {
                EXIT_REJECT
            })
        }
        Command::Completions { shell } => {
            // Generated into memory: the generator panics on a write error.
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "oss-verdict", &mut script);
            emit(&script, "the completion script")?;
            Ok(0)
        }
        Command::Traces {
            thread,
            format,
            json,
            place,
        } => {
            let format = if json { TraceFormat::Json } else { format };
            let api = Place::choose(place.store, place.server)?.connect().await?;
            let path = format!(
                "/v1/traces/threads/{}",
                oss_verdict_cli::api::segment(&thread)
            );
            let got = api.get(&path, "reading the thread's traces").await;
            close(&api).await;
            let Some(summary) = got? else {
                eprintln!("oss-verdict: no traces for thread {thread}.");
                return Ok(EXIT_UNDECIDED);
            };
            let text = match format {
                TraceFormat::Json => format!("{summary:#}\n"),
                TraceFormat::Markdown => render::thread_summary(&oss_verdict_cli::api::parse(
                    &summary,
                    "reading the thread's traces",
                )?),
            };
            emit(text.as_bytes(), "the traces")?;
            Ok(0)
        }
        Command::Outcome {
            verdict,
            label,
            corrected_by,
            cites,
            note,
            records,
        } => {
            let place = Place::choose(records.place.store, records.place.server)?;
            if corrected_by.is_some()
                && (!matches!(label, Label::Boomerang) || place.keeps_nothing())
            {
                return Err(Error::Usage(
                    "--corrected-by requires boomerang and a persistent store".into(),
                ));
            }
            let api = place.connect().await?;
            let body = oss_verdict_server::outcomes::RecordOutcome {
                tenant: records.tenant,
                verdict_id: verdict,
                corrected_by,
                label: match label {
                    Label::Boomerang => oss_verdict_store::OutcomeLabel::Boomerang,
                    Label::Clean => oss_verdict_store::OutcomeLabel::Clean,
                },
                cites,
                note,
                principal_issuer: "local".into(),
                principal_subject: "oss-verdict-cli".into(),
            };
            let written = api
                .post("/v1/outcomes", &body, "recording the outcome")
                .await
                .map_err(|e| match e {
                    Error::Api {
                        status: 404,
                        message,
                        ..
                    } => Error::Usage(format!(
                        "{message}. Use the number in the Verdict row, with the same \
                         --store or --server and --tenant as the run that made it"
                    )),
                    e => e,
                });
            close(&api).await;
            match written? {
                oss_verdict_cli::api::Written::Done(reply) => {
                    let already = if reply["replayed"] == true {
                        "already "
                    } else {
                        ""
                    };
                    if let Some(id) = corrected_by {
                        println!(
                            "verdict {verdict}: declared repair by verdict {id} {already}recorded"
                        );
                    } else {
                        println!(
                            "verdict {verdict}: {} {already}recorded",
                            body.label.as_str()
                        );
                    }
                    Ok(0)
                }
                oss_verdict_cli::api::Written::Conflict(m) => Err(Error::Usage(m)),
            }
        }
        Command::Rate {
            by: Some(by),
            since_days,
            json,
            records,
            ..
        } => {
            let api = Place::choose(records.place.store, records.place.server)?
                .connect()
                .await?;
            let path = format!(
                "/v1/metrics/attempts?tenant={}&by={}&since_days={since_days}",
                oss_verdict_cli::api::segment(&records.tenant),
                by.as_str()
            );
            let got = api.get(&path, "counting the attempts").await;
            close(&api).await;
            let r = got?.ok_or_else(|| {
                Error::Usage(
                    "the service cannot count attempts by label yet: `rate --by` needs a \
                     service of this version"
                        .into(),
                )
            })?;
            let text = if json {
                format!("{r:#}\n")
            } else {
                render::attempts_by(&oss_verdict_cli::api::parse(&r, "counting the attempts")?)
            };
            emit(text.as_bytes(), "the attempt counts")?;
            Ok(0)
        }
        Command::Rate {
            last,
            window_days,
            json,
            records,
            ..
        } => {
            let api = Place::choose(records.place.store, records.place.server)?
                .connect()
                .await?;
            // Existing JSON consumers rely on the original seven-day rate.
            // A zero-day query also works with servers predating so_far.
            let window_days = window_days.unwrap_or(if json { 7 } else { 0 });
            let path = format!(
                "/v1/metrics/boomerang-rate?tenant={}&last={last}&window_days={window_days}",
                oss_verdict_cli::api::segment(&records.tenant)
            );
            let got = api.get(&path, "reading the Boomerang Rate").await;
            close(&api).await;
            let r = got?.ok_or_else(|| Error::Usage("the service has no Boomerang Rate".into()))?;
            let text = if json {
                format!("{r:#}\n")
            } else {
                render::boomerang_rate(&oss_verdict_cli::api::parse(
                    &r,
                    "reading the Boomerang Rate",
                )?)
            };
            emit(text.as_bytes(), "the Boomerang Rate")?;
            Ok(0)
        }
        Command::Compare {
            before,
            after,
            probe,
            json,
        } => {
            let report =
                oss_verdict_cli::compare::compare(&before, &after, probe.as_deref()).await?;
            let text = if json {
                format!(
                    "{}\n",
                    serde_json::to_string_pretty(&report).expect("a comparison serializes")
                )
            } else {
                report.text()
            };
            emit(text.as_bytes(), "the comparison")?;
            Ok(if report.complete() { 0 } else { EXIT_UNDECIDED })
        }
        Command::Skill => {
            emit(oss_verdict_cli::SKILL.as_bytes(), "the skill")?;
            Ok(0)
        }
    }
}

async fn local_status(
    at: &At,
    env: Option<String>,
    hashes: Hashes,
    tracked: Tracked,
) -> Result<Status> {
    let env = flow::env_or_default(env)?;
    let tracked = flow::tracked_list(tracked.tracked_list)?;
    if at.contract.is_empty()
        && at.dir.is_dir()
        && matches!(
            std::fs::symlink_metadata(at.dir.join(FILE)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        )
    {
        return Ok(Status::no_contract());
    }
    let p = at.project()?;
    let cache = hashes.folder(at)?;
    let api = at.connect(&p).await?;
    let status = Status::local(&api, &p, &env, cache.as_deref(), tracked.as_ref()).await;
    close(&api).await;
    status
}

/// `show --all`: the verdict each of `projects` has for the files, which
/// are digested once: `artifact`, a commit's, or else the ones on disk.
async fn show_all(
    api: &oss_verdict_cli::api::Api,
    projects: &[Project],
    artifact: Option<artifact::Artifact>,
    cache: &Option<PathBuf>,
    tracked: Option<&artifact::TrackedList>,
    env: &str,
) -> Result<Vec<Result<Option<Report>>>> {
    let artifact = match artifact {
        Some(artifact) => artifact,
        None => flow::digest(&projects[0], Source::Auto, cache.as_deref(), tracked).await?,
    };
    let mut shown = Vec::with_capacity(projects.len());
    for p in projects {
        shown.push(flow::show_artifact(api, p, artifact.clone(), env).await);
    }
    Ok(shown)
}

/// `show --checks`: the verdict the project's files have in `env`, if any,
/// and one `ID WORD` line per check saying what a run would do with it now
/// ([`flow::would_run`]), or why a run would refuse.
async fn show_checks(
    api: &oss_verdict_cli::api::Api,
    p: &Project,
    cache: Option<&std::path::Path>,
    tracked: Option<&artifact::TrackedList>,
    env: &str,
) -> Result<(Option<Report>, std::result::Result<String, String>)> {
    let artifact = flow::digest(p, Source::Auto, cache, tracked).await?;
    let would = flow::would_run(api, p, &artifact, env).await?;
    let shown = flow::show_artifact(api, p, artifact, env).await?;
    let lines = would.map(|checks| {
        let mut lines = String::new();
        for (id, would) in &checks {
            lines += &format!("{id} {}\n", would.as_str());
        }
        lines
    });
    Ok((shown, lines))
}

/// The verdict `show` found, if it counts: there is one, and `caller`, when
/// given, issued it. Otherwise what to say instead.
fn issued_or_not(
    report: Option<Report>,
    caller: Option<&str>,
    env: &str,
) -> std::result::Result<Report, String> {
    match (report, caller) {
        (Some(report), Some(caller)) if !issued(&report, caller) => {
            let by = |k: &str| report.record[k].as_str().unwrap_or("?").to_owned();
            Err(format!(
                "no verdict issued by {caller} for these files in {env}: the one there was \
                 issued by {}/{}.",
                by("principal_issuer"),
                by("principal_subject")
            ))
        }
        (Some(report), _) => Ok(report),
        (None, Some(caller)) => Err(format!(
            "no verdict issued by {caller} for these files in {env} yet."
        )),
        (None, None) => Err(format!(
            "no verdict for these files in {env} yet: nothing has run for them. This is not an error. Run `oss-verdict run`, or pass --env to \
             show another environment's verdict."
        )),
    }
}

/// Say, on stderr, which Markdown document the contract was read from and
/// the SHA-256 of the whole document. Nothing for a TOML contract file.
fn contract_source(p: &Project) {
    if let Some(sha256) = &p.source {
        eprintln!("oss-verdict: contract source: {} sha256:{sha256}", p.file);
    }
}

/// One contract of several (`run` or `show` with --all, or with more than
/// one --contract): its line on stdout, and on
/// stderr its notes, what stopped it, and its verdict in `details`' format
/// if that is wanted, as `render` renders it.
fn print_one_of_all(
    p: &Project,
    ended: &Ended,
    details: Option<Format>,
    render: fn(&Report, Format) -> String,
) -> Result<()> {
    let label = p.label();
    match ended {
        Ended::Judged(r) => {
            for note in &r.notes {
                eprintln!("oss-verdict: note: {label}: {note}");
            }
            if let Some(format) = details {
                eprint!("{}", render(r, format));
            }
        }
        Ended::NoVerdict(why) => eprintln!("oss-verdict: {label}: {why}"),
        Ended::Failed(e) => eprintln!("oss-verdict: {label}: {e}"),
        Ended::NotJudged => {}
    }
    let line = format!("{label} {}\n", ended.word());
    emit(line.as_bytes(), "the contract's line")
}

/// Whether `caller` issued the verdict in `report` with its credential: the
/// principal a service that authenticates records.
fn issued(report: &flow::Report, caller: &str) -> bool {
    report.record["principal_issuer"].as_str() == Some(oss_verdict_server::auth::ISSUER)
        && report.record["principal_subject"].as_str() == Some(caller)
}

/// The trace thread given: none when empty (such as an exported empty
/// variable), and refused when padded, since a padded id never matches.
fn trace_thread_of(t: Option<String>) -> Result<Option<String>> {
    match t {
        Some(t) if t.trim().is_empty() => Ok(None),
        Some(t) if t != t.trim() => Err(Error::Usage(format!(
            "--trace-thread {t:?} has spaces around it; pass the id exactly as your spans \
             carry it"
        ))),
        t => Ok(t),
    }
}

/// A verdict's number, as the Verdict row prints it (`#1` or `1`).
fn verdict_number(s: &str) -> std::result::Result<i64, String> {
    s.strip_prefix('#')
        .unwrap_or(s)
        .parse()
        .map_err(|_| format!("{s:?} is not a verdict number; use the number in the Verdict row"))
}

/// Release the store. The records are already kept, so a failure here is a
/// note, not the command's result.
async fn close(api: &oss_verdict_cli::api::Api) {
    if let Err(e) = api.close().await {
        eprintln!("oss-verdict: note: {e}");
    }
}

/// Print the report and return its exit code.
fn print(r: &Report, format: Format, render: fn(&Report, Format) -> String) -> Result<i32> {
    for note in &r.notes {
        eprintln!("oss-verdict: note: {note}");
    }
    emit(render(r, format).as_bytes(), "the verdict")?;
    Ok(r.exit_code())
}

/// Write to stdout. A reader that went away (`| head`, `| true`) is not an
/// error: the command still exits with its own code.
fn emit(bytes: &[u8], what: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(Error::Local(format!("writing {what}: {e}")))
        }
        _ => Ok(()),
    }
}
