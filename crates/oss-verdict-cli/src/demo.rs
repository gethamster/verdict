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
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("oss-verdict-demo-{}-{n}", std::process::id()));
    let result = in_dir(&dir, out).await;
    let _ = std::fs::remove_dir_all(&dir);
    result
}

async fn in_dir(dir: &Path, out: &mut impl Write) -> Result<()> {
    let io = |e: std::io::Error| Error::Local(format!("demo: {e}"));
    std::fs::create_dir_all(dir.join(".oss-verdict")).map_err(io)?;
    std::fs::write(dir.join("hello.sh"), HELLO).map_err(io)?;
    std::fs::write(dir.join("check.sh"), CHECK).map_err(io)?;
    std::fs::write(dir.join(crate::contract::FILE), CONTRACT).map_err(io)?;

    let api = Api::memory();
    let opts = Options {
        env: flow::default_env(),
        source: Source::Manifest,
        echo: false,
    };
    let p = Project::load(dir)?;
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
        "Same contract, two artifacts, two verdicts. To try it on your own project: \
         `oss-verdict init`, edit .oss-verdict/contract.toml, then `oss-verdict run --ephemeral`.",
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
