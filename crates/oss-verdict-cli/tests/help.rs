//! The help is short, flat and pinned. Every help text has a pinned copy in
//! tests/cmd; after a deliberate change, refresh them with
//! `TRYCMD=overwrite cargo test -p oss-verdict-cli --test help`.

use std::process::Command;

#[test]
fn help_is_pinned() {
    // Every case must have its pinned copy, or trycmd would compare nothing.
    let refreshing = std::env::var("TRYCMD").as_deref() == Ok("overwrite");
    for case in std::fs::read_dir("tests/cmd")
        .unwrap()
        .filter(|_| !refreshing)
    {
        let path = case.unwrap().path();
        if path.extension().is_some_and(|e| e == "toml") {
            let pinned = path.with_extension("stdout");
            let text = std::fs::read_to_string(&pinned)
                .unwrap_or_else(|_| panic!("no pinned copy {}", pinned.display()));
            assert!(
                text.contains("Usage: oss-verdict"),
                "{} is empty",
                pinned.display()
            );
        }
    }
    trycmd::TestCases::new().case("tests/cmd/*.toml");
}

fn help(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_oss-verdict"))
        .args(args)
        .env_remove("OSS_VERDICT_TENANT")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The option lines under a heading, e.g. "Options:" or "Advanced:".
fn section(text: &str, heading: &str) -> Vec<String> {
    text.lines()
        .skip_while(|l| *l != heading)
        .skip(1)
        // A section runs to the next heading; long help spaces its entries.
        .take_while(|l| l.is_empty() || l.starts_with(' '))
        .filter(|l| l.trim_start().starts_with('-'))
        .map(|l| l.trim().to_owned())
        .collect()
}

const COMMANDS: [&str; 7] = [
    "demo",
    "init",
    "freeze",
    "run",
    "show",
    "completions",
    "skill",
];
const ADVANCED: [&str; 5] = ["--store", "--server", "--tenant", "--contract", "--env"];

#[test]
fn help_is_short_and_flat() {
    let top = help(&["-h"]);
    let lines: Vec<&str> = top.lines().collect();
    assert!(lines.len() <= 30, "{} lines:\n{top}", lines.len());
    let start = lines
        .iter()
        .position(|l| *l == "Start here:")
        .expect("a start-here list");
    assert!(start <= 3, "the start-here list comes first:\n{top}");
    let listed: Vec<&str> = top
        .lines()
        .skip_while(|l| *l != "Commands:")
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    assert_eq!(listed, COMMANDS, "the commands, in order, and nothing else");

    for command in COMMANDS {
        let short = help(&[command, "-h"]);
        assert!(!short.contains("Commands:"), "{command} has subcommands");
        let options: Vec<String> = section(&short, "Options:")
            .into_iter()
            .filter(|o| !o.starts_with("-h, --help"))
            .collect();
        assert!(options.len() <= 4, "{command} -h shows {options:?}");
        for flag in ADVANCED {
            assert!(!short.contains(flag), "{command} -h shows {flag}");
        }
        assert!(
            !short.contains("--dir"),
            "{command}: the directory is an argument"
        );
    }
    for command in ["freeze", "run", "show"] {
        let long = help(&[command, "--help"]);
        assert!(
            long.contains("[DIR]"),
            "{command} takes the directory as an argument"
        );
        let advanced = section(&long, "Advanced:").join("\n");
        for flag in ["--store", "--server", "--tenant", "--contract"] {
            assert!(advanced.contains(flag), "{command} --help lacks {flag}");
        }
    }
    for command in ["run", "show"] {
        assert!(section(&help(&[command, "--help"]), "Advanced:")
            .join("\n")
            .contains("--env"));
    }
}
