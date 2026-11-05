//! The agent skill ships with the binary and works: `oss-verdict skill`
//! prints skills/oss-verdict/SKILL.md, and the contract the skill tells an
//! agent to write freezes.

use oss_verdict_cli::{EXIT_ACCEPT, EXIT_ERROR, SKILL};
use std::process::Command;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/oss-verdict/SKILL.md"
);

#[test]
fn printed_skill_is_the_file() {
    let out = Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
        .arg("skill")
        .output()
        .unwrap();
    assert!(out.status.success());
    let file = std::fs::read_to_string(FILE).unwrap();
    assert_eq!(String::from_utf8(out.stdout).unwrap(), file);
    assert_eq!(SKILL, file);
    // Agent Skills loads a skill by its front matter name.
    assert!(
        file.starts_with(
            "---
name: oss-verdict
"
        ),
        "front matter"
    );
}

#[test]
fn top_level_limitations_is_refused() {
    // The skill puts limitations on an obligation because this is refused.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".oss-verdict")).unwrap();
    std::fs::write(
        dir.path().join(".oss-verdict/contract.toml"),
        "project = \"p\"\nthread = \"t\"\nversion = 1\nlimitations = \"x\"\n\n[[check]]\nid = \"c\"\nrun = \"true\"\n\n[[obligation]]\nid = \"o\"\nclaim = \"c\"\nfalsifier = \"f\"\ncheck = \"c\"\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
        .args(["freeze", "--store", "memory"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(EXIT_ERROR));
    assert!(String::from_utf8_lossy(&out.stderr).contains("limitations"));
}

#[test]
fn skill_example_freezes_after_init() {
    // The skill says to add its example to the contract `init` wrote.
    let example = SKILL
        .split("## Writing obligations")
        .nth(1)
        .and_then(|s| s.split_once("```toml\n"))
        .and_then(|(_, s)| s.split_once("```"))
        .map(|(block, _)| block)
        .expect("a toml example under Writing obligations");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
            .args(args)
            .arg(dir.path())
            .env_remove("OSS_VERDICT_TENANT")
            .output()
            .unwrap()
    };
    let init = run(&["init"]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let file = dir.path().join(".oss-verdict/contract.toml");
    let written = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{written}\n{example}")).unwrap();
    let freeze = run(&["freeze", "--store", "memory"]);
    assert_eq!(
        freeze.status.code(),
        Some(EXIT_ACCEPT),
        "init's contract plus the skill's example must freeze: {}",
        String::from_utf8_lossy(&freeze.stderr)
    );
}
