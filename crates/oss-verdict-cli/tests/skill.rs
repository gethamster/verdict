//! The agent skill ships with the binary and stays true to it: `oss-verdict
//! skill` prints skills/oss-verdict/SKILL.md exactly, and the skill names every
//! command, every exit code, and every known kind and origin.

use oss_verdict_cli::{
    EXIT_ACCEPT, EXIT_ERROR, EXIT_REJECT, EXIT_UNAVAILABLE, EXIT_UNDECIDED, SKILL,
};
use oss_verdict_schema::obligation::{ObligationKind, ObligationOrigin, MAX_NAME_LEN};
use std::process::Command;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../skills/oss-verdict/SKILL.md"
);

fn oss_verdict(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
        .args(args)
        .env_remove("OSS_VERDICT_TENANT")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn printed_skill_is_the_file() {
    let file = std::fs::read_to_string(FILE).unwrap();
    assert_eq!(
        oss_verdict(&["skill"]),
        file,
        "the binary prints the file exactly"
    );
    assert_eq!(SKILL, file);

    // Agent Skills front matter: a name and a description, then the body.
    let front = file
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(front, _)| front)
        .expect("front matter between --- lines");
    assert!(front.lines().any(|l| l == "name: oss-verdict"), "{front}");
    let description = front
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .expect("a description");
    assert!(
        description.len() >= 40,
        "a description an agent can match on"
    );
}

#[test]
fn skill_names_every_command_and_exit_code() {
    let commands: Vec<String> = oss_verdict(&["-h"])
        .lines()
        .skip_while(|l| *l != "Commands:")
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect();
    assert!(commands.len() >= 7, "{commands:?}");
    for c in &commands {
        assert!(
            SKILL.contains(&format!("`oss-verdict {c}")),
            "the skill does not name `{c}`"
        );
    }
    // Each code on its own line, with its meaning, as `oss-verdict -h` states it.
    for (code, meaning) in [
        (EXIT_ACCEPT, "accept"),
        (EXIT_REJECT, "reject"),
        (EXIT_UNDECIDED, "undecided"),
        (EXIT_ERROR, "error"),
        (EXIT_UNAVAILABLE, "unavailable"),
    ] {
        assert!(
            SKILL.contains(&format!("   - `{code}` {meaning}:")),
            "exit code {code} is not listed as {meaning}"
        );
        assert!(
            oss_verdict(&["-h"]).contains(&format!("{code} {meaning}")),
            "-h does not call {code} {meaning}"
        );
    }
}

#[test]
fn skill_states_what_trips_agents_up() {
    for fact in [
        // A verdict does not change by running again.
        "**A verdict is final for its files in its environment.**",
        "Running again on unchanged files reprints it and runs nothing",
        // `expect` is plain text and does not count tests.
        "`test result: ok` still matches a run with zero tests",
        // `limitations` lives on an obligation; a top-level one is refused.
        "in the `limitations` of the closest obligation",
        // Scripts as commands, and what dash does otherwise.
        "Run tools and scripts as commands",
        // Build output is ignored, not committed.
        "Commit lock files, and git-ignore build output",
        // Every cause of exit 3.
        "not frozen, or edited without bumping `version`",
        "checks that changed the files being judged",
        // Only the server reads DATABASE_URL.
        "The `oss-verdict` command never reads `$DATABASE_URL`",
        "The server takes its store from `$DATABASE_URL`",
        "at least one obligation must be mandatory",
    ] {
        assert!(SKILL.contains(fact), "the skill no longer says: {fact}");
    }
    // A top-level `limitations` really is refused, so the advice matters.
    let dir = std::env::temp_dir().join(format!("oss-verdict-skill-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".oss-verdict")).unwrap();
    std::fs::write(
        dir.join(".oss-verdict/contract.toml"),
        "project = \"p\"\nthread = \"t\"\nversion = 1\nlimitations = \"x\"\n\n[[check]]\nid = \"c\"\nrun = \"true\"\n\n[[obligation]]\nid = \"o\"\nclaim = \"c\"\nfalsifier = \"f\"\ncheck = \"c\"\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
        .args(["freeze", "--store", "memory"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(EXIT_ERROR));
    assert!(String::from_utf8_lossy(&out.stderr).contains("limitations"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn skill_says_kinds_are_open_and_how_to_add_what_was_missed() {
    for name in ObligationKind::KNOWN.iter().chain(ObligationOrigin::KNOWN) {
        assert!(
            SKILL.contains(&format!("`{name}`")),
            "known name `{name}` is not listed"
        );
    }
    assert!(SKILL.contains("## Kinds and origins are yours"));
    assert!(SKILL.contains("define your own"));
    // The rule the skill states is the rule the schema enforces.
    assert!(SKILL.contains(&format!(
        "lowercase ASCII letters, digits and `_ - . : /`, starting with a letter, at most {MAX_NAME_LEN} characters"
    )));
    for example in [
        "security",
        "data-loss",
        "acme:perf",
        "review_finding",
        "bug_report",
        "signal",
    ] {
        assert!(SKILL.contains(&format!("`{example}`")), "{example}");
        assert!(
            ObligationKind::parse(example).is_ok(),
            "{example} must be valid"
        );
    }
    let missed = SKILL
        .split("## When something was missed")
        .nth(1)
        .expect("a section on misses")
        .split("\n## ")
        .next()
        .unwrap();
    for step in [
        "review",
        "bug report",
        "signal",
        "falsifier",
        "kind",
        "origin",
        "bump `version`",
        "reject",
    ] {
        assert!(
            missed.contains(step),
            "the misses section does not mention {step}"
        );
    }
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
