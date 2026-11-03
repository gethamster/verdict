use clap::{error::ErrorKind, Parser, Subcommand};
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE, TEMPLATE};
use oss_verdict_cli::flow::{self, Options, Report};
use oss_verdict_cli::{demo, exit_code, render, Error, Result, EXIT_ERROR, EXIT_GATHER};
use std::io::Write;
use std::path::PathBuf;

/// Check whether agent work stays done: freeze obligations, run the checks
/// that prove them, and get a verdict per artifact.
///
/// Exit codes: 0 accept, 1 reject, 2 more evidence needed or no verdict yet,
/// 3 error (including invalid arguments).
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
    /// Freeze the contract, run its checks on the current files and issue a
    /// verdict. If these files already have one, it is shown and nothing is
    /// run. If a check cannot run, nothing is recorded.
    Run {
        #[command(flatten)]
        target: Target,
        /// Keep nothing: use an in-memory store for this run only.
        #[arg(long, conflicts_with = "server")]
        ephemeral: bool,
        /// Do not copy check output to stderr.
        #[arg(long, short)]
        quiet: bool,
    },
    /// Show verdicts.
    Verdict {
        #[command(subcommand)]
        command: VerdictCommand,
    },
    /// Serve the HTTP API over Postgres (needs DATABASE_URL).
    Serve {
        /// The address to listen on.
        #[arg(long, default_value = "127.0.0.1:8080")]
        addr: String,
    },
}

#[derive(Subcommand)]
enum VerdictCommand {
    /// Show the verdict for the current files, as it was judged. Exits like
    /// `run`; 2 when there is no verdict yet.
    Show {
        #[command(flatten)]
        target: Target,
    },
}

#[derive(clap::Args)]
struct Target {
    /// The project directory (holds .oss-verdict/contract.toml).
    #[arg(long, default_value = ".")]
    dir: PathBuf,
    /// A running oss-verdict service. Without it, DATABASE_URL is used in process.
    #[arg(long)]
    server: Option<String>,
    /// The contract file, if not .oss-verdict/contract.toml under --dir.
    #[arg(long)]
    contract: Option<PathBuf>,
    /// The environment id this run's evidence is collected in. Defaults to
    /// $OSS_VERDICT_ENV, or the OS and architecture (e.g. macos-aarch64).
    #[arg(long)]
    env: Option<String>,
    /// Print the stored verdict record as JSON instead of Markdown.
    #[arg(long)]
    json: bool,
    /// Print the verdict as an unsigned in-toto Statement v1.
    #[arg(long, conflicts_with = "json")]
    in_toto: bool,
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
    let code = match cli.command {
        Command::Serve { addr } => serve(&addr).await.map(|()| 0),
        // On Ctrl-C the command is dropped, which stops any check still running.
        command => tokio::select! {
            r = run(command) => r,
            () = interrupted() => Err(Error::Local("interrupted".into())),
        },
    };
    std::process::exit(code.unwrap_or_else(|e| {
        eprintln!("oss-verdict: {e}");
        EXIT_ERROR
    }));
}

/// Resolves on Ctrl-C, or never if the handler cannot be installed.
async fn interrupted() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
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
                "wrote {}; edit it, then run `oss-verdict run`",
                path.display()
            );
            Ok(0)
        }
        Command::Run {
            target,
            ephemeral,
            quiet,
        } => {
            let p = target.project()?;
            let api = match ephemeral {
                true => Api::memory(),
                false => target.connect().await?,
            };
            let opts = Options {
                env: target.env.clone().unwrap_or_else(flow::default_env),
                source: Source::Auto,
                echo: !quiet,
            };
            let report = flow::run(&api, &p, &opts).await?;
            print(&report, target.format())
        }
        Command::Verdict {
            command: VerdictCommand::Show { target },
        } => {
            let p = target.project()?;
            let api = target.connect().await?;
            match flow::show(&api, &p, Source::Auto).await? {
                Some(report) => print(&report, target.format()),
                None => {
                    eprintln!("oss-verdict: no verdict for these files yet; run `oss-verdict run`");
                    Ok(EXIT_GATHER)
                }
            }
        }
        Command::Serve { addr } => serve(&addr).await.map(|()| 0),
    }
}

/// Print the report and return the exit code for its decision.
fn print(r: &Report, format: render::Format) -> Result<i32> {
    for note in &r.notes {
        eprintln!("oss-verdict: note: {note}");
    }
    let mut out = std::io::stdout().lock();
    out.write_all(render::output(r, format).as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| Error::Local(format!("writing the verdict: {e}")))?;
    Ok(exit_code(r.decision))
}

impl Target {
    fn format(&self) -> render::Format {
        match (self.json, self.in_toto) {
            (true, _) => render::Format::Json,
            (_, true) => render::Format::InToto,
            _ => render::Format::Markdown,
        }
    }

    fn project(&self) -> Result<Project> {
        match &self.contract {
            Some(path) => Project::load_from(&self.dir, path),
            None => Project::load(&self.dir),
        }
    }

    async fn connect(&self) -> Result<Api> {
        if let Some(url) = &self.server {
            return Api::remote(url);
        }
        match std::env::var("DATABASE_URL") {
            Ok(url) => Api::postgres(&url).await,
            Err(_) => Err(Error::Usage(
                "no store: set DATABASE_URL, pass --server URL, or use `run --ephemeral` \
                 for a one-off run that keeps nothing"
                    .into(),
            )),
        }
    }
}

async fn serve(addr: &str) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .json()
        .init();
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| Error::Usage("serve needs DATABASE_URL".into()))?;
    let unavailable = |e: oss_verdict_store::StoreError| Error::Unavailable(e.to_string());
    let store = oss_verdict_store::PgStore::connect(&url)
        .await
        .map_err(unavailable)?;
    store.migrate().await.map_err(unavailable)?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| Error::Local(format!("bind {addr}: {e}")))?;
    tracing::info!(%addr, "listening");
    eprintln!("oss-verdict serving on http://{addr}");
    axum::serve(
        listener,
        oss_verdict_server::app(std::sync::Arc::new(store)),
    )
    .with_graceful_shutdown(interrupted())
    .await
    .map_err(|e| Error::Unavailable(e.to_string()))
}
