use clap::{error::ErrorKind, Parser, Subcommand};
use oss_verdict_cli::api::{default_server, Api};
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE, TEMPLATE};
use oss_verdict_cli::flow::{self, Options, Report};
use oss_verdict_cli::render::{self, Format};
use oss_verdict_cli::{check, demo, Error, Result, EXIT_ERROR, EXIT_UNDECIDED};
use std::io::Write;
use std::path::PathBuf;

/// Check whether agent work stays done: freeze obligations before the work,
/// run the checks that prove them, and get a verdict per artifact.
///
/// Exit codes: 0 accept, 1 reject, 2 undecided (more evidence needed, no
/// verdict yet, or not settled by this run), 3 error (including invalid
/// arguments), 4 the service is unavailable (retry).
#[derive(Parser)]
#[command(name = "oss-verdict", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// See the whole loop on a sample project. Needs only a POSIX shell.
    Demo,
    /// Write a starter .oss-verdict/contract.toml.
    Init {
        /// The project directory to write it in.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Freeze the contract before the work. A frozen contract never changes;
    /// to change it, bump `version` and freeze again.
    Freeze {
        #[command(flatten)]
        at: At,
    },
    /// Judge the current files against the frozen contract: run its checks
    /// and issue a verdict. If these files already have one, it is shown and
    /// nothing is run. If a check cannot run, nothing is recorded.
    Run {
        #[command(flatten)]
        at: At,
        /// Keep nothing: freeze and judge in an in-memory store for this run
        /// only.
        #[arg(long, conflicts_with = "server")]
        ephemeral: bool,
        /// The environment this run's evidence is collected in. Defaults to
        /// $OSS_VERDICT_ENV, or the OS and architecture (e.g. macos-aarch64).
        #[arg(long)]
        env: Option<String>,
        /// Do not copy check output to stderr.
        #[arg(long, short)]
        quiet: bool,
        #[arg(long, value_enum, default_value_t = Format::Markdown)]
        format: Format,
    },
    /// Show verdicts.
    Verdict {
        #[command(subcommand)]
        command: VerdictCommand,
    },
}

#[derive(Subcommand)]
enum VerdictCommand {
    /// Show the verdict for the current files, as it was judged. Exits like
    /// `run`; 2 when there is no verdict yet.
    Show {
        #[command(flatten)]
        at: At,
        /// The environment whose verdict to show. Defaults to $OSS_VERDICT_ENV,
        /// or the OS and architecture.
        #[arg(long)]
        env: Option<String>,
        #[arg(long, value_enum, default_value_t = Format::Markdown)]
        format: Format,
    },
}

/// Which contract, files and service.
#[derive(clap::Args)]
struct At {
    /// The project directory whose files are judged (holds
    /// .oss-verdict/contract.toml).
    #[arg(long, default_value = ".")]
    dir: PathBuf,
    /// The contract file, if not .oss-verdict/contract.toml under --dir.
    #[arg(long)]
    contract: Option<PathBuf>,
    /// The oss-verdict service that keeps records. Defaults to
    /// $OSS_VERDICT_SERVER, or http://127.0.0.1:8080.
    #[arg(long)]
    server: Option<String>,
    /// The organization the contract belongs to.
    #[arg(long, env = "OSS_VERDICT_TENANT", default_value = "local")]
    tenant: String,
}

impl At {
    fn project(&self) -> Result<Project> {
        match &self.contract {
            Some(path) => Project::load_from(&self.dir, path, &self.tenant),
            None => Project::load(&self.dir, &self.tenant),
        }
    }

    fn service(&self) -> Result<Api> {
        Api::remote(&self.server.clone().unwrap_or_else(default_server))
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

#[cfg(not(unix))]
async fn stop_signal() -> &'static str {
    match tokio::signal::ctrl_c().await {
        Ok(()) => "Ctrl-C",
        Err(_) => std::future::pending().await,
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
            let path = dir.join(FILE);
            if path.exists() {
                return Err(Error::Usage(format!("{} already exists", path.display())));
            }
            let io = |e: std::io::Error| Error::Local(format!("{}: {e}", path.display()));
            std::fs::create_dir_all(path.parent().expect("FILE has a parent")).map_err(io)?;
            std::fs::write(&path, TEMPLATE).map_err(io)?;
            eprintln!(
                "wrote {}; edit it, then freeze it with `oss-verdict freeze`",
                path.display()
            );
            Ok(0)
        }
        Command::Freeze { at } => {
            let p = at.project()?;
            let stored = flow::freeze(&at.service()?, &p).await?;
            println!("{} {}", p.label(), stored.contract.digest);
            Ok(0)
        }
        Command::Run {
            at,
            ephemeral,
            env,
            quiet,
            format,
        } => {
            let p = at.project()?;
            let api = match ephemeral {
                true => Api::memory(),
                false => at.service()?,
            };
            let opts = Options {
                env: flow::env_or_default(env)?,
                source: Source::Auto,
                echo: !quiet,
                freeze: ephemeral,
            };
            let report = flow::run(&api, &p, &opts).await?;
            print(&report, format)
        }
        Command::Verdict {
            command: VerdictCommand::Show { at, env, format },
        } => {
            let p = at.project()?;
            let env = flow::env_or_default(env)?;
            match flow::show(&at.service()?, &p, Source::Auto, &env).await? {
                Some(report) => print(&report, format),
                None => {
                    eprintln!(
                        "oss-verdict: no verdict for these files in {env} yet. Run `oss-verdict \
                         run`, or pass --env to show another environment's verdict."
                    );
                    Ok(EXIT_UNDECIDED)
                }
            }
        }
    }
}

/// Print the report and return its exit code.
fn print(r: &Report, format: Format) -> Result<i32> {
    for note in &r.notes {
        eprintln!("oss-verdict: note: {note}");
    }
    let mut out = std::io::stdout().lock();
    out.write_all(render::output(r, format).as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| Error::Local(format!("writing the verdict: {e}")))?;
    Ok(r.exit_code())
}
