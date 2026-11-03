//! `oss-verdict demo`: the whole loop on a throwaway sample project, with no
//! database, network, account or toolchain. The sample's check is plain `sh`.

use crate::api::Api;
use crate::artifact::{nanos, Source};
use crate::contract::Project;
use crate::{flow, render, Error, Result};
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

/// Run the demo, writing to `out`. Returns true when the sample is accepted
/// and the broken sample is rejected.
pub async fn run(out: &mut impl Write) -> Result<bool> {
    let dir = std::env::temp_dir().join(format!(
        "oss-verdict-demo-{}-{}",
        std::process::id(),
        nanos()
    ));
    let result = in_dir(&dir, out).await;
    let _ = std::fs::remove_dir_all(&dir);
    result
}

async fn in_dir(dir: &Path, out: &mut impl Write) -> Result<bool> {
    let io = |e: std::io::Error| Error::Usage(format!("demo: {e}"));
    std::fs::create_dir_all(dir.join(".oss-verdict")).map_err(io)?;
    std::fs::write(dir.join("hello.sh"), HELLO).map_err(io)?;
    std::fs::write(dir.join("check.sh"), CHECK).map_err(io)?;
    std::fs::write(dir.join(crate::contract::FILE), CONTRACT).map_err(io)?;

    let api = Api::memory();
    let env = flow::default_env();
    let p = Project::load(dir)?;
    let say = |out: &mut dyn Write, s: String| writeln!(out, "{s}").map_err(io);

    say(
        out,
        format!(
            "Sample project in {} (deleted afterwards), held in memory.\n",
            dir.display()
        ),
    )?;
    say(out, "1. hello.sh prints \"hello, world\":\n".into())?;
    let good = flow::run(&api, &p, &env, Source::Manifest).await?;
    say(out, render::markdown(&p.contract, &good))?;

    std::fs::write(dir.join("hello.sh"), BROKEN).map_err(io)?;
    say(
        out,
        "2. Now hello.sh prints \"hello world\", without the comma:\n".into(),
    )?;
    let bad = flow::run(&api, &p, &env, Source::Manifest).await?;
    say(out, render::markdown(&p.contract, &bad))?;

    say(
        out,
        "Same contract, two artifacts, two verdicts. To try it on your own project: \
         `oss-verdict init`, edit .oss-verdict/contract.toml, then `oss-verdict run --ephemeral`."
            .into(),
    )?;
    Ok(good.decision() == "accept" && bad.decision() == "reject")
}
