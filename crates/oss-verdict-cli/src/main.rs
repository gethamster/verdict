use clap::{Parser, Subcommand};
use oss_verdict_cli::api::Api;
use oss_verdict_cli::artifact::Source;
use oss_verdict_cli::contract::{Project, FILE, TEMPLATE};
use oss_verdict_cli::{demo, exit_code, flow, render, Error, Result, EXIT_ERROR};
use std::path::PathBuf;

/// Check whether agent work stays done: freeze obligations, run the checks
/// that prove them, and get a verdict per artifact.
#[derive(Parser)]
#[command(name = "oss-verdict", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// See the whole loop on a sample project. Needs nothing installed.
    Demo,
    /// Write a starter .oss-verdict/contract.toml.
    Init {
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Freeze the contract, run its checks on the current files, issue a verdict.
    /// Exits 0 on accept, 1 on reject, 2 when more evidence is needed, 3 on error.
    Run {
        #[command(flatten)]
        target: Target,
        /// Keep nothing: use an in-memory store for this run only.
        #[arg(long, conflicts_with = "server")]
        ephemeral: bool,
    },
    /// Show the verdict for the current files.
    Verdict {
        #[command(subcommand)]
        command: VerdictCommand,
    },
    /// Serve the HTTP API (needs DATABASE_URL).
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        addr: String,
    },
}

#[derive(Subcommand)]
enum VerdictCommand {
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
    /// The environment id evidence and verdicts are bound to.
    #[arg(long)]
    env: Option<String>,
    /// Print the verdict record as JSON instead of Markdown.
    #[arg(long)]
    json: bool,
    /// Print the verdict as an in-toto Statement v1 (unsigned).
    #[arg(long, conflicts_with = "json")]
    in_toto: bool,
}

#[tokio::main]
async fn main() {
    let code = match run(Cli::parse()).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("oss-verdict: {e}");
            EXIT_ERROR
        }
    };
    std::process::exit(code);
}

async fn run(cli: Cli) -> Result<i32> {
    match cli.command {
        Command::Demo => {
            let ok = demo::run(&mut std::io::stdout()).await?;
            Ok(if ok { 0 } else { EXIT_ERROR })
        }
        Command::Init { dir } => {
            let path = dir.join(FILE);
            if path.exists() {
                return Err(Error::Usage(format!("{} already exists", path.display())));
            }
            let io = |e: std::io::Error| Error::Usage(format!("{}: {e}", path.display()));
            std::fs::create_dir_all(path.parent().expect("FILE has a parent")).map_err(io)?;
            std::fs::write(&path, TEMPLATE).map_err(io)?;
            eprintln!(
                "wrote {}; edit it, then run `oss-verdict run`",
                path.display()
            );
            Ok(0)
        }
        Command::Run { target, ephemeral } => {
            let p = target.project()?;
            let api = if ephemeral {
                Api::memory()
            } else {
                connect(&target).await?
            };
            let env = target.env.clone().unwrap_or_else(flow::default_env);
            let report = flow::run(&api, &p, &env, Source::Auto).await?;
            print(&p, &report, &target);
            Ok(exit_code(report.decision()))
        }
        Command::Verdict {
            command: VerdictCommand::Show { target },
        } => {
            let p = target.project()?;
            let api = connect(&target).await?;
            let env = target.env.clone().unwrap_or_else(flow::default_env);
            match flow::show(&api, &p, &env, Source::Auto).await? {
                Some(report) => {
                    print(&p, &report, &target);
                    Ok(exit_code(report.decision()))
                }
                None => Err(Error::Usage(
                    "no verdict for these files yet; run `oss-verdict run`".into(),
                )),
            }
        }
        Command::Serve { addr } => serve(&addr).await.map(|()| 0),
    }
}

fn print(p: &Project, r: &flow::Report, t: &Target) {
    print!("{}", render::output(&p.contract, r, t.format()));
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
}

async fn connect(t: &Target) -> Result<Api> {
    if let Some(url) = &t.server {
        return Ok(Api::remote(url));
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

async fn serve(addr: &str) -> Result<()> {
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| Error::Usage("serve needs DATABASE_URL".into()))?;
    let store = oss_verdict_store::PgStore::connect(&url)
        .await
        .map_err(|e| Error::Unavailable(e.to_string()))?;
    store
        .migrate()
        .await
        .map_err(|e| Error::Unavailable(e.to_string()))?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| Error::Usage(format!("bind {addr}: {e}")))?;
    eprintln!("oss-verdict serving on http://{addr}");
    axum::serve(
        listener,
        oss_verdict_server::app(std::sync::Arc::new(store)),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .map_err(|e| Error::Unavailable(e.to_string()))
}
