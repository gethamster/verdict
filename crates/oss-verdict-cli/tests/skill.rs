//! The agent skill ships with the binary and stays true to it: `oss-verdict
//! skill` prints skills/oss-verdict/SKILL.md exactly, and the skill names every
//! command, every exit code, and every known kind and origin.

use oss_verdict_cli::{
    EXIT_ACCEPT, EXIT_ERROR, EXIT_REJECT, EXIT_UNAVAILABLE, EXIT_UNDECIDED, SKILL,
};
use oss_verdict_schema::obligation::{ObligationKind, ObligationOrigin};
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
    for code in [
        EXIT_ACCEPT,
        EXIT_REJECT,
        EXIT_UNDECIDED,
        EXIT_ERROR,
        EXIT_UNAVAILABLE,
    ] {
        assert!(
            SKILL.contains(&format!("   - `{code}` ")),
            "exit code {code} is not listed"
        );
    }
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
