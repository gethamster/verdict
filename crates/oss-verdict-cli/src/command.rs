use crate::artifact::{self, Source};
use crate::contract::{self, ContractFile, Project};
use crate::flow::{self, Ended, Options, Report};
use crate::place::Place;
use crate::render::{self, Format};
use crate::status::{Status, StatusFormat};
use crate::{
    cache, check, demo, extends, init, Error, Result, EXIT_ACCEPT, EXIT_ERROR, EXIT_REJECT,
    EXIT_UNDECIDED,
};
use clap::{error::ErrorKind, CommandFactory, Parser, Subcommand};
use std::io::Write;
use std::path::PathBuf;

// Both executables use the same engine and storage. Only the public
// command selects all project contracts implicitly.
static PUBLIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn public() -> bool {
    PUBLIC.load(std::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn name() -> &'static str {
    if public() {
        "verdict"
    } else {
        "oss-verdict"
    }
}

const TOP: &str = "\
{about}

First steps
  verdict demo      See ACCEPT and REJECT
  verdict init      Make a contract for this project
  verdict freeze    Freeze the contract before you change the files
  verdict run       Run the checks after you change the files

{usage-heading} {usage}

{all-args}{after-help}";

const EXIT_CODES: &str =
    "Exit codes\n  0  Accept\n  1  Reject\n  2  No decision\n  3  Error\n  4  Store unavailable";
const EXTENDS_EXIT_CODES: &str = "Exit codes\n  0  NEW extends OLD\n  1  NEW does not extend OLD\n  3  Invalid input or incompatible contracts";
const TRACE_EXIT_CODES: &str = "Exit codes\n  0  Traces found\n  2  No traces for this thread\n  3  Error\n  4  Service unavailable";

/// Compare the files with the contract. See the result for each requirement.
#[derive(Parser)]
#[command(
    name = name(),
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
    /// See ACCEPT and REJECT in a sample project
    Demo,
    /// Make a contract for the tests in this project
    ///
    /// Verdict writes .verdict/contract.toml. It selects a test command for
    /// Rust, Go, Python or Node.js. Rust and Go projects must have at least one
    /// test. For other projects, set the command before you freeze the contract.
    /// Verdict keeps an existing file unchanged.
    Init {
        /// The project directory
        #[arg(value_name = "DIR", default_value = ".")]
        dir: PathBuf,
    },
    /// Validate the structure of each contract
    Validate {
        #[command(flatten)]
        at: At,
    },
    /// Freeze the contract before you change the files
    ///
    /// Verdict records the contract and the SHA-256 digest of each file in `files`.
    /// To change a frozen contract, increase its version number. Then freeze the
    /// new version.
    ///
    /// Use --all for the project contract and all change contracts. Use --contract
    /// once for each file you select.
    Freeze {
        #[command(flatten)]
        at: At,
    },
    /// Run the checks for these files
    ///
    /// Verdict uses the stored decision for the same contract, files and
    /// environment. Measurement checks and checks with an unavailable exit code can
    /// require a new decision. Use --redo to replace an existing decision.
    ///
    /// Use --no-reuse to run every selected check again, even on the same files.
    /// This records a new revision when a decision already exists.
    ///
    /// Checks operate in sequence unless the contract specifies `parallel = true`.
    /// Parallel checks must have independent resources. If Linux stops a parallel
    /// check because of insufficient memory, Verdict tries the checks in sequence
    /// once.
    ///
    /// A declared unavailable exit code gives an unknown result. If a check cannot
    /// start, Verdict stops the other checks. Correct the cause before you retry.
    ///
    /// With --all, freeze all contracts first. Verdict shows one decision per
    /// contract. Detailed results go to standard error unless you use --quiet. Exit
    /// code 0 requires all contracts to pass.
    #[command(after_help = EXIT_CODES)]
    Run {
        #[command(flatten)]
        at: At,
        /// With --all, include each contract from REV. Each contract must stay the same
        /// or have a higher version number. A missing contract stops the operation with
        /// exit code 3.
        #[arg(long, value_name = "REV", requires = "all")]
        base: Option<String>,
        /// For an ACCEPT decision, record a repair of the specified verdict in this
        /// project. The link does not prove the repair. To retry the link, use outcome
        /// VERDICT boomerang --corrected-by REPAIR.
        #[arg(long, value_name = "VERDICT", value_parser = verdict_number, conflicts_with = "all")]
        fixes: Option<i64>,
        /// Do not show progress or check output
        #[arg(long, short)]
        quiet: bool,
        /// Show progress. For each unsuccessful check, show the last 50 lines of
        /// output. Use $OSS_VERDICT_BRIEF to set the default (1 or true, 0 or false).
        /// The default is off. The --quiet option takes priority.
        #[arg(
            long,
            value_name = "BOOL",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "true"
        )]
        brief: Option<String>,
        /// Maximum number of parallel checks. Use $OSS_VERDICT_JOBS to set the default.
        /// Otherwise, Verdict uses the CPU count with a limit of one check per 2 GiB of
        /// memory.
        #[arg(long, short, value_name = "N")]
        jobs: Option<String>,
        /// Stop after the first mandatory failure. Verdict rejects the files and
        /// identifies the checks that did not finish. Use $OSS_VERDICT_FAIL_FAST to set
        /// the default (1 or true, 0 or false). The default is off.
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
        /// Environment ID. Verdict uses $OSS_VERDICT_ENV or the operating system and
        /// architecture.
        #[arg(
            long,
            value_name = "ID",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        env: Option<String>,
        /// Use verdict.thread.id or gen_ai.conversation.id from the agent traces. Send
        /// the records to the service that reads these traces. The service can link a
        /// subsequent correction to this verdict. The default is
        /// $OSS_VERDICT_TRACE_THREAD.
        #[arg(
            long,
            value_name = "ID",
            env = "OSS_VERDICT_TRACE_THREAD",
            hide_env = true,
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        trace_thread: Option<String>,
        /// Model ID for this attempt. The default is $OSS_VERDICT_MODEL.
        #[arg(
            long,
            value_name = "NAME",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        model: Option<String>,
        /// Name of the agent or tool for this attempt. The default is
        /// $OSS_VERDICT_HARNESS.
        #[arg(
            long,
            value_name = "NAME",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        harness: Option<String>,
        #[command(flatten)]
        work: Box<WorkArgs>,
        /// Repeat all checks for the same files. Give the reason for the new verdict.
        /// Verdict keeps all revisions and uses the latest one. The service requires
        /// verdict:redo permission. Exit code 3 indicates a missing verdict or
        /// permission. Exit code 2 indicates a concurrent revision.
        #[arg(
            long,
            value_name = "REASON",
            hide_short_help = true,
            help_heading = "Advanced",
            conflicts_with = "all"
        )]
        redo: Option<String>,
        /// Repeat all selected checks. An existing decision requires verdict:redo
        /// permission. Verdict keeps the previous result in the history.
        #[arg(long)]
        no_reuse: bool,
    },
    /// Show the verdict for these files
    ///
    /// Exit code 2 indicates that no verdict matches. For multiple contracts,
    /// standard output has one line per contract. The detailed results go to
    /// standard error. Use --checks to see which checks would operate.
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
        /// Environment ID. Verdict uses $OSS_VERDICT_ENV or the operating system and
        /// architecture.
        #[arg(
            long,
            value_name = "ID",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        env: Option<String>,
        /// Read the files and contract from REV in a temporary folder. DIR can be a
        /// bare repository. With --contract, specify the file path relative to the root
        /// of that commit.
        #[arg(
            long,
            value_name = "REV",
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        commit: Option<String>,
        /// Select a verdict from CALLER on an authenticated service. Other verdicts
        /// give exit code 2. The default is $OSS_VERDICT_ISSUED_BY.
        #[arg(
            long,
            value_name = "CALLER",
            env = "OSS_VERDICT_ISSUED_BY",
            hide_env = true,
            hide_short_help = true,
            help_heading = "Advanced"
        )]
        issued_by: Option<String>,
        /// Show the expected operation for each check in one contract. The values are
        /// judged, reuse and run. The verdict goes to standard error. Verdict makes no
        /// changes.
        #[arg(long, conflicts_with_all = ["all", "commit", "quiet"])]
        checks: bool,
        /// Use only the exit code. Errors go to standard error.
        #[arg(long, short)]
        quiet: bool,
    },
    /// Show the status of each requirement
    ///
    /// Read the verdict without a new check. With --input, the exit code applies
    /// only to the saved result. For a merge decision, use verdict show on the
    /// current files.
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
        /// Select one contract. By default verdict includes every contract.
        #[arg(long, value_name = "FILE")]
        contract: Option<PathBuf>,
        /// Check the status of every contract in this project.
        #[arg(long, conflicts_with_all = ["contract", "input"])]
        all: bool,
        /// Environment ID. Verdict uses $OSS_VERDICT_ENV or the operating system and
        /// architecture.
        #[arg(long, value_name = "ID")]
        env: Option<String>,
        #[command(flatten)]
        records: Records,
        #[command(flatten)]
        hashes: Hashes,
        #[command(flatten)]
        tracked: Tracked,
    },
    /// Propose requirements from a structured, accepted decision
    Derive {
        /// Accepted decision and its rules in JSON
        decision: PathBuf,
        /// Compare with an existing contract
        #[arg(long)]
        contract: Option<PathBuf>,
        /// Decision table to check in the proposed contract
        #[arg(long)]
        model: Option<PathBuf>,
        /// Print the proposals or a draft of the next contract
        #[arg(long, value_enum, default_value_t = crate::decision::DraftFormat::Text)]
        format: crate::decision::DraftFormat,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
    },
    /// Check all inputs of an ordered JSON decision table against an accepted decision
    #[command(
        after_help = "Exit codes: 0 model verified, 1 counterexample, 2 unreachable condition, 3 invalid input."
    )]
    Prove {
        decision: PathBuf,
        model: PathBuf,
        /// Check only this rule
        #[arg(long)]
        rule: Option<String>,
        /// Write one JSON object to standard output
        #[arg(long)]
        json: bool,
    },
    /// Compare the requirements in two contract versions
    ///
    /// Use TOML files or Markdown documents for OLD and NEW. NEW must have a higher
    /// version number. It must keep or increase each requirement. The report
    /// identifies additions and any decrease in protection. By default it reads
    /// only the two contracts. With --roots it also checks listed files and
    /// flags changes to the stated limits. It never runs a check.
    #[command(after_help = EXTENDS_EXIT_CODES)]
    Extends {
        /// The contract as it was
        #[arg(value_name = "OLD")]
        old: PathBuf,
        /// The contract as it is now
        #[arg(value_name = "NEW")]
        new: PathBuf,
        /// Compare the listed files in both project directories
        #[arg(long, num_args=2, value_names=["OLD_PROJECT", "NEW_PROJECT"])]
        roots: Vec<PathBuf>,
        /// How to print the result
        #[arg(long, value_enum, default_value_t = ExtendsFormat::Text)]
        format: ExtendsFormat,
        /// Write one JSON object to standard output
        #[arg(long, conflicts_with = "format")]
        json: bool,
    },
    /// Print a shell completion script
    ///
    /// For example, in zsh: `verdict completions zsh > ~/.zfunc/_verdict`.
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Show trace data for a thread
    ///
    /// The report includes model calls, tokens, cost, checks and corrections. Use
    /// --server for a service that reads ClickHouse. Use --store for the PostgreSQL
    /// database that contains the results.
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
    /// Record a result for accepted files
    ///
    /// Use boomerang for a correction. Use clean after a person confirms the
    /// result. Use the verdict number from verdict show. You cannot remove an
    /// outcome.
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
    /// Show accepted files with and without a correction report
    ///
    /// Each set of files counts once per contract version. The time since
    /// acceptance and the time of a clean check are separate. Use --window-days to
    /// set a minimum age.
    ///
    /// For JSON, so_far includes all ages. The top-level rate uses seven days by
    /// default. Both rates give the fraction with a correction report.
    ///
    /// Use --by to group attempts by model, harness or kind.
    Rate {
        /// Group attempts by this label. The group (none) includes attempts without a
        /// label.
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
    /// Find behavior changes by trying generated JSON inputs
    ///
    /// Only use trusted local programs with safe test data. Each program reads one
    /// JSON value from standard input and prints a JSON object. Verdict repeats
    /// each case twice per version. Programs run with your permissions.
    #[command(after_help = "Exit codes: 0 complete, 2 unstable or missing results, 3 error.")]
    Discover {
        before: PathBuf,
        after: PathBuf,
        /// Use one ordinary JSON input as the starting point
        #[arg(long, value_name = "FILE")]
        seed: Option<PathBuf>,
        /// Compare exit codes and UTF-8 output, including expected program errors
        #[arg(long)]
        capture_exit: bool,
        /// Label the two builds with their full commit IDs for review
        #[arg(long, num_args=2, value_names=["BASE", "HEAD"])]
        revisions: Vec<String>,
        /// Share inputs and results with the local review runner
        #[arg(long, requires = "revisions")]
        attach: bool,
        /// Print changed results, unresolved inputs and questions for review as JSON
        #[arg(long)]
        json: bool,
        /// Forward the same arguments to both programs
        #[arg(last = true, value_name = "ARG")]
        args: Vec<std::ffi::OsString>,
    },
    /// Compare results for the same inputs
    ///
    /// Use two saved JSON files. With --probe, Verdict starts the specified program
    /// twice for each version. Use only a trusted program. Its only argument is the
    /// subject path. Its output must be a JSON array of {"input": ..., "output":
    /// {...}}.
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
    /// Save the output in the skills directory for your agent.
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
    /// Type of work for this attempt. The default is $OSS_VERDICT_KIND.
    #[arg(
        long,
        value_name = "TEXT",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    kind: Option<String>,
    /// Cost in US dollars. Use zero or a positive number. The default is
    /// $OSS_VERDICT_COST_USD.
    #[arg(
        long,
        value_name = "NUMBER",
        allow_hyphen_values = true,
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    cost_usd: Option<String>,
    /// Time in seconds. Use zero or a positive number. The default is
    /// $OSS_VERDICT_DURATION_SECS.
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
    /// Use sqlite://PATH, postgres://… or memory. The default is $OSS_VERDICT_STORE
    /// or a SQLite file in your data directory.
    #[arg(
        long,
        value_name = "URL",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    store: Option<String>,
    /// Use verdict-server. The default is $OSS_VERDICT_SERVER. Set the service
    /// token in $OSS_VERDICT_TOKEN.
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
    /// Read each file without the local hash cache. A remote service always
    /// disables the cache.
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
    /// For files without a Git index, supply the output of git ls-tree -r
    /// --name-only HEAD. Include one relative path per line. Use the same list for
    /// run and show. The default is $OSS_VERDICT_TRACKED_LIST.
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
    /// Use sqlite://PATH, postgres://… or memory. The default is $OSS_VERDICT_STORE
    /// or a SQLite file in your data directory.
    #[arg(
        long,
        value_name = "URL",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    store: Option<String>,
    /// Use verdict-server. The default is $OSS_VERDICT_SERVER. Set the service
    /// token in $OSS_VERDICT_TOKEN.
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
    /// Select one contract. Without this option verdict includes all project contracts. A Markdown file must
    /// contain one verdict-contract TOML block. You can specify --contract more
    /// than once. Verdict reads the files in the specified sequence.
    #[arg(
        long,
        value_name = "FILE",
        hide_short_help = true,
        help_heading = "Advanced"
    )]
    contract: Vec<PathBuf>,
    /// Include the project and all change contracts. This is the default for verdict.
    #[arg(long, conflicts_with = "contract")]
    all: bool,
}

impl At {
    fn project(&self) -> Result<Project> {
        match self.contract.first() {
            Some(path) => Project::load_from(&self.dir, path, &self.tenant),
            None => {
                let project = Project::load(&self.dir, &self.tenant)?;
                match contract::change_files(&self.dir) {
                    Ok(files) if files.is_empty() => {}
                    Ok(_) => eprintln!(
                        "oss-verdict: Only the project contract is selected. Use verdict run --all to include the change contracts."
                    ),
                    Err(e) => eprintln!(
                        "oss-verdict: Only the project contract is selected. Check the change contracts with oss-verdict validate --all. {e}"
                    ),
                }
                Ok(project)
            }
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
    async fn connect(&self, p: &Project) -> Result<crate::api::Api> {
        let place = self.place()?;
        place.check_outside(&artifact::root(&p.dir)?)?;
        place.connect().await
    }
}

#[tokio::main]
pub async fn start(public: bool) {
    PUBLIC.store(public, std::sync::atomic::Ordering::Relaxed);
    crate::exit_on_panic();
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
        eprintln!("{}: {e}", name());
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
                "verdict: note: Ctrl-C cannot stop checks here ({e}); a check that hangs \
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

async fn run(mut command: Command) -> Result<i32> {
    if public() {
        match &mut command {
            Command::Validate { at }
            | Command::Freeze { at }
            | Command::Run { at, .. }
            | Command::Show { at, .. }
                if at.contract.is_empty() =>
            {
                at.all = true
            }
            _ => {}
        }
    }
    match command {
        Command::Demo => {
            let mut out = std::io::stdout().lock();
            demo::run(&mut out).await?;
            Ok(0)
        }
        Command::Init { dir } => {
            eprintln!("{}: {}", name(), init::write(&dir)?);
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
            let baseline = if at.all {
                Some(crate::baseline::Baseline::check(
                    &at.dir,
                    &at.tenant,
                    &at.place()?,
                )?)
            } else {
                None
            };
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
            if let Some(baseline) = baseline {
                baseline.remember(&projects)?;
            }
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
            if !public() && json && at.several() {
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
            } else if at.all {
                crate::baseline::Baseline::check(&at.dir, &at.tenant, &at.place()?)?;
            }
            let projects = at.projects()?;
            if fixes.is_some() && (multiple(&at, &projects) || at.place()?.keeps_nothing()) {
                return Err(Error::Usage(
                    "--fixes requires one contract and a persistent store".into(),
                ));
            }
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
            if multiple(&at, &projects) {
                let mut summary = Summary::default();
                let code = flow::run_all(&api, &projects, &opts, &mut |p, ended| {
                    if public() {
                        summary.add(p, ended, format, quiet)
                    } else {
                        print_one_of_all(p, ended, (!quiet).then_some(format), render::output)
                    }
                })
                .await;
                close(&api).await;
                if public() {
                    summary.finish(code?, format, quiet)
                } else {
                    code
                }
            } else {
                let report = match fixes {
                    Some(id) => flow::run_repair(&api, p, &opts, id).await,
                    None => flow::run(&api, p, &opts).await,
                };
                close(&api).await;
                print(&report?, format, render::output)
            }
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
            if !public() && json && at.several() {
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
                None => {
                    if at.all {
                        crate::baseline::Baseline::check(&at.dir, &at.tenant, &at.place()?)?;
                    }
                    (at.projects()?, None)
                }
                Some(rev) => {
                    // Resolved once, so the contracts and the files are the same commit's.
                    let tree = artifact::commit_tree(&at.dir, rev)?;
                    let projects = if at.all {
                        let held = artifact::contracts_in_tree(&at.dir, &tree, rev)?;
                        let origin = format!(" in {rev}");
                        Project::all_from_texts(&at.dir, &held, &origin, &at.tenant)?
                    } else {
                        let standing;
                        let paths = if at.contract.is_empty() {
                            let paths = artifact::contract_paths_in_tree(&at.dir, &tree)?;
                            standing = [PathBuf::from(contract::standing_in(
                                paths.iter().map(String::as_str),
                            )?)];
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
            if multiple(&at, &projects) {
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
                    let mut summary = Summary::default();
                    let mut codes = Vec::with_capacity(shown.len());
                    for (p, shown) in projects.iter().zip(shown) {
                        let ended = match shown {
                            Err(e) => Ended::Failed(e),
                            Ok(report) => match issued_or_not(report, issued_by.as_deref(), &env) {
                                Ok(report) => Ended::Judged(Box::new(report)),
                                Err(why) => Ended::NoVerdict(why),
                            },
                        };
                        if public() {
                            summary.add(p, &ended, format, quiet)?;
                        } else if !quiet {
                            print_one_of_all(p, &ended, Some(format), render::shown)?;
                        }
                        codes.push(ended.exit_code());
                    }
                    let code = flow::exit_code_of_all(codes);
                    if public() {
                        summary.finish(code, format, quiet)
                    } else {
                        Ok(code)
                    }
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
                            eprintln!("{}: note: {note}", name());
                        }
                        eprint!("{}", render::shown(&report, format));
                        report.exit_code()
                    }
                    Err(why) => {
                        eprintln!("{}: {why}", name());
                        EXIT_UNDECIDED
                    }
                };
                match lines {
                    Ok(lines) => emit(lines.as_bytes(), "the checks")?,
                    Err(why) => eprintln!(
                        "verdict: note: no check is listed, because a run would refuse: {why}"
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
                    eprintln!("{}: {why}", name());
                    Ok(EXIT_UNDECIDED)
                }
            }
        }
        Command::Status {
            dir,
            contract,
            all,
            records,
            env,
            hashes,
            tracked,
            input,
            format,
            json,
        } => {
            let format = if json { StatusFormat::Json } else { format };
            let project_scope =
                (public() || all) && input.is_none() && contract.is_none() && dir.is_dir();
            if project_scope {
                let place =
                    Place::choose(records.place.store.clone(), records.place.server.clone())?;
                crate::baseline::Baseline::check(&dir, &records.tenant, &place)?;
            }
            if project_scope && !contract::change_files(&dir)?.is_empty() {
                let at = At {
                    dir,
                    tenant: records.tenant,
                    contract: vec![],
                    store: records.place.store,
                    server: records.place.server,
                    all: true,
                };
                return project_status(at, env, hashes, tracked, format).await;
            }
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
                        eprintln!("{}: {e}", name());
                        Status::error(&e)
                    })
            };
            emit(status.render(format).as_bytes(), "the status")?;
            Ok(status.exit_code())
        }
        Command::Derive {
            decision,
            contract,
            model,
            format,
            json,
        } => {
            let format = if json {
                crate::decision::DraftFormat::Json
            } else {
                format
            };
            crate::decision::derive(&decision, contract.as_deref(), model.as_deref(), format)
        }
        Command::Prove {
            decision,
            model,
            rule,
            json,
        } => crate::decision::prove(&decision, &model, rule.as_deref(), json),
        Command::Extends {
            old,
            new,
            roots,
            format,
            json,
        } => {
            let format = if json { ExtendsFormat::Json } else { format };
            let was = ContractFile::read(&old)?;
            let is = ContractFile::read(&new)?;
            let found = match roots.as_slice() {
                [] => extends::compare(&was, &is),
                [a, b] => extends::compare_roots(&was, &is, a, b),
                _ => return Err(Error::Usage("Supply both project directories.".into())),
            }
            .map_err(|e| Error::Usage(format!("{} and {}: {e}", old.display(), new.display())))?;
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
            clap_complete::generate(shell, &mut Cli::command(), name(), &mut script);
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
            let path = format!("/v1/traces/threads/{}", crate::api::segment(&thread));
            let got = api.get(&path, "reading the thread's traces").await;
            close(&api).await;
            let Some(summary) = got? else {
                eprintln!("{}: no traces for thread {thread}.", name());
                return Ok(EXIT_UNDECIDED);
            };
            let text = match format {
                TraceFormat::Json => format!("{summary:#}\n"),
                TraceFormat::Markdown => render::thread_summary(&crate::api::parse(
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
                crate::api::Written::Done(reply) => {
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
                crate::api::Written::Conflict(m) => Err(Error::Usage(m)),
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
                crate::api::segment(&records.tenant),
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
                render::attempts_by(&crate::api::parse(&r, "counting the attempts")?)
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
                crate::api::segment(&records.tenant)
            );
            let got = api.get(&path, "reading the Boomerang Rate").await;
            close(&api).await;
            let r = got?.ok_or_else(|| Error::Usage("the service has no Boomerang Rate".into()))?;
            let text = if json {
                format!("{r:#}\n")
            } else {
                render::boomerang_rate(&crate::api::parse(&r, "reading the Boomerang Rate")?)
            };
            emit(text.as_bytes(), "the Boomerang Rate")?;
            Ok(0)
        }
        Command::Discover {
            before,
            after,
            seed,
            capture_exit,
            revisions,
            attach,
            json,
            args,
        } => {
            let destination = attach
                .then(crate::compare::discovery::destination)
                .transpose()?;
            let report = crate::compare::discovery::run(
                [&before, &after],
                seed.as_deref(),
                &args,
                capture_exit,
                revisions,
            )
            .await?;
            if let Some(file) = destination {
                report.attach(file)?;
            }
            let text = if json {
                format!(
                    "{}\n",
                    serde_json::to_string(&report).expect("a discovery report serializes")
                )
            } else {
                report.text()
            };
            emit(text.as_bytes(), "the discovery report")?;
            Ok(if report.complete() { 0 } else { EXIT_UNDECIDED })
        }
        Command::Compare {
            before,
            after,
            probe,
            json,
        } => {
            let report = crate::compare::compare(&before, &after, probe.as_deref()).await?;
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
            emit(crate::SKILL.as_bytes(), "the skill")?;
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
            std::fs::symlink_metadata(at.dir.join(contract::standing(&at.dir)?)),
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
    api: &crate::api::Api,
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
    api: &crate::api::Api,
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
            "no verdict for these files in {env} yet: nothing has run for them. This is not an error. Run `verdict run`, or pass --env to \
             show another environment's verdict."
        )),
    }
}

/// Say, on stderr, which Markdown document the contract was read from and
/// the SHA-256 of the whole document. Nothing for a TOML contract file.
fn contract_source(p: &Project) {
    if let Some(sha256) = &p.source {
        eprintln!("{}: contract source: {} sha256:{sha256}", name(), p.file);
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
                eprintln!("{}: note: {label}: {note}", name());
            }
            if let Some(format) = details {
                eprint!("{}", render(r, format));
            }
        }
        Ended::NoVerdict(why) => eprintln!("{}: {label}: {why}", name()),
        Ended::Failed(e) => eprintln!("{}: {label}: {e}", name()),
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
async fn close(api: &crate::api::Api) {
    if let Err(e) = api.close().await {
        eprintln!("{}: note: {e}", name());
    }
}

/// Print the report and return its exit code.
fn print(r: &Report, format: Format, render: fn(&Report, Format) -> String) -> Result<i32> {
    for note in &r.notes {
        eprintln!("{}: note: {note}", name());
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
fn multiple(at: &At, projects: &[Project]) -> bool {
    if public() {
        projects.len() > 1
    } else {
        at.several()
    }
}

#[derive(Default)]
struct Summary {
    rows: Vec<(String, String)>,
    records: Vec<serde_json::Value>,
}

fn decision(code: i32) -> &'static str {
    match code {
        0 => "accept",
        1 => "reject",
        2 => "undecided",
        4 => "unavailable",
        _ => "error",
    }
}

impl Summary {
    fn add(&mut self, project: &Project, end: &Ended, format: Format, quiet: bool) -> Result<()> {
        let label = project.label();
        self.rows.push((label.clone(), end.word().to_owned()));
        match end {
            Ended::Judged(report) => {
                for note in &report.notes {
                    eprintln!("verdict: {label}: {note}");
                }
                if format == Format::Json {
                    self.records.push(serde_json::json!({"contract":label,"decision":end.word(),"report":report.record}));
                } else if format == Format::InToto {
                    self.records.push(crate::intoto::statement(report));
                } else if !quiet
                    && (end.exit_code() != 0 || report.failure_output().next().is_some())
                {
                    eprint!("{}", render::shown(report, format));
                }
            }
            other => {
                let why = match other {
                    Ended::NoVerdict(reason) => reason.clone(),
                    Ended::Failed(e) => e.to_string(),
                    _ => end.word().to_owned(),
                };
                eprintln!("verdict: {label}: {why}");
                self.records
                    .push(serde_json::json!({"contract":label,"decision":end.word(),"reason":why}));
            }
        }
        Ok(())
    }
    fn finish(self, code: i32, format: Format, quiet: bool) -> Result<i32> {
        let word = decision(code);
        let text = match format {
            Format::Json => {
                serde_json::to_string_pretty(
                    &serde_json::json!({"decision":word,"contracts":self.records}),
                )
                .expect("project result serializes")
                    + "\n"
            }
            Format::InToto => {
                serde_json::to_string_pretty(&self.records).expect("statements serialize") + "\n"
            }
            Format::Markdown if quiet => return Ok(code),
            Format::Markdown => {
                use std::fmt::Write;
                let total = self.rows.len();
                let passed = self
                    .rows
                    .iter()
                    .filter(|(_, result)| result == "accept")
                    .count();
                let mut text = format!(
                    "{}    {passed} of {total} contracts passed.\n",
                    word.to_uppercase()
                );
                let width = self
                    .rows
                    .iter()
                    .map(|(key, _)| key.chars().count())
                    .max()
                    .unwrap_or(0)
                    .min(60);
                for (key, result) in self.rows {
                    let _ = writeln!(text, "{key:width$}    {result}");
                }
                text
            }
        };
        emit(text.as_bytes(), "the project decision")?;
        Ok(code)
    }
}

async fn project_status(
    at: At,
    env: Option<String>,
    hashes: Hashes,
    tracked: Tracked,
    format: StatusFormat,
) -> Result<i32> {
    let projects = at.projects()?;
    let env = flow::env_or_default(env)?;
    let tracked = flow::tracked_list(tracked.tracked_list)?;
    let cache = hashes.folder(&at)?;
    let api = at.connect(&projects[0]).await?;
    let mut snapshot = None;
    let mut summary = Summary::default();
    let mut codes = Vec::new();
    let json = matches!(format, StatusFormat::Json);
    let mut details = String::new();
    for p in projects {
        let status = Status::local_cached(
            &api,
            &p,
            &env,
            cache.as_deref(),
            tracked.as_ref(),
            &mut snapshot,
        )
        .await
        .unwrap_or_else(|e| Status::error(&e));
        let code = status.exit_code();
        codes.push(code);
        summary.rows.push((p.label(), decision(code).into()));
        if json {
            summary.records.push(
                serde_json::json!({"contract":p.label(),"decision":decision(code),"status":status}),
            );
        } else if code != 0 || matches!(format, StatusFormat::Full) {
            details.push('\n');
            details.push_str(&status.render(format));
        }
    }
    close(&api).await;
    let code = summary.finish(
        flow::exit_code_of_all(codes),
        if json { Format::Json } else { Format::Markdown },
        false,
    )?;
    if !details.is_empty() {
        emit(details.as_bytes(), "the requirement details")?;
    }
    Ok(code)
}
