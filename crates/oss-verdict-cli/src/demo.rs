//! `oss-verdict demo`: the whole loop on a throwaway sample project, with no
//! database, network, account or toolchain. The sample's check is plain `sh`.

use crate::api::Api;
use crate::artifact::Source;
use crate::contract::Project;
use crate::flow::{self, Options};
use crate::{render, Error, Result};
use oss_verdict_schema::verdict::Decision;
use std::io::Write;
use std::path::Path;

const HELLO: &str = "#!/bin/sh\necho \"hello, world\"\n";
const BROKEN: &str = "#!/bin/sh\necho \"hello world\"\n";
const CHECK: &str = r#"#!/bin/sh
out=$(sh ./hello.sh)
if [ "$out" = "hello, world" ]; then echo "1 passed"; else echo "expected \"hello, world\", got \"$out\""; exit 1; fi
"#;
const CONTRACT: &str = r#"project = "demo"
thread = "hello"
version = 1
author = "oss-verdict demo"

[[check]]
id = "greeting"
run = "sh ./check.sh"
expect = "1 passed"

[[obligation]]
id = "greets"
claim = "hello.sh prints exactly \"hello, world\"."
falsifier = "it prints anything else"
check = "greeting"
"#;

/// Run the demo, writing to `out`: the sample is accepted, then the broken
/// sample is rejected. Anything else is an error.
pub async fn run(out: &mut impl Write) -> Result<()> {
    // Removed when dropped, whatever happens.
    let dir = crate::private_temp_dir("oss-verdict-demo-")?;
    in_dir(dir.path(), out).await
}

async fn in_dir(dir: &Path, out: &mut impl Write) -> Result<()> {
    let io = |e: std::io::Error| Error::Local(format!("demo: {e}"));
    std::fs::create_dir_all(dir.join(".oss-verdict")).map_err(io)?;
    std::fs::write(dir.join("hello.sh"), HELLO).map_err(io)?;
    std::fs::write(dir.join("check.sh"), CHECK).map_err(io)?;
    std::fs::write(dir.join(crate::contract::FILE), CONTRACT).map_err(io)?;

    let api = Api::memory();
    let opts = Options {
        env: flow::env_or_default(None)?,
        change: None,
        source: Source::Manifest,
        cache: None,
        tracked: None,
        echo: false,
        brief: false,
        jobs: flow::default_jobs(),
        jobs_given: false,
        fail_fast: false,
        freeze: true,
        trace_thread: None,
        model: None,
        harness: None,
        work: Default::default(),
        redo: None,
        reuse: false,
    };
    let p = Project::load(dir, "local")?;
    let mut say = |s: &str| writeln!(out, "{s}").map_err(io);

    say(&format!(
        "Sample project in {} (deleted afterwards), held in memory.\n",
        dir.display()
    ))?;
    say("1. hello.sh prints \"hello, world\":\n")?;
    let good = flow::run(&api, &p, &opts).await?;
    say(&render::markdown(&good))?;

    std::fs::write(dir.join("hello.sh"), BROKEN).map_err(io)?;
    say("2. Now hello.sh prints \"hello world\", without the comma:\n")?;
    let bad = flow::run(&api, &p, &opts).await?;
    say(&render::markdown(&bad))?;

    say(
        "Same contract, two artifacts, two verdicts. On your own project: `oss-verdict init`, \
         `oss-verdict freeze` before the work, and `oss-verdict run` after it.",
    )?;
    match (good.decision, bad.decision) {
        (Decision::Accept, Decision::Reject) => Ok(()),
        (g, b) => Err(Error::Local(format!(
            "demo: expected accept, then reject; got {}, then {}",
            g.as_str(),
            b.as_str()
        ))),
    }
}
