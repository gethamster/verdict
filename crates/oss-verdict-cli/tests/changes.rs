//! Contracts for individual changes: `files` on a check, `freeze --all`,
//! `run --all`, `show --all` and `--base`, through the binary.

mod common;

use common::*;
use oss_verdict_cli::contract::FILE;
use std::path::Path;

/// A contract for project `p` and `thread`, with one check and one mandatory
/// obligation on it. `extra` goes on the check, such as a `files` line.
fn text(thread: &str, version: u32, run: &str, extra: &str) -> String {
    format!(
        "project = \"p\"\nthread = \"{thread}\"\nversion = {version}\n\n[[check]]\nid = \"c\"\n\
         run = \"{run}\"\n{extra}\n[[obligation]]\nid = \"o\"\nclaim = \"It works.\"\n\
         falsifier = \"the check fails\"\ncheck = \"c\"\n"
    )
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn change(name: &str) -> String {
    format!(".verdict/changes/{name}/contract.toml")
}

fn commit(dir: &Path, message: &str) -> String {
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

/// The CLI on `dir` with the SQLite store `db`.
async fn ov(args: &[&str], dir: &Path, db: &Path) -> Ran {
    let mut c = bin();
    c.args(args)
        .arg("--store")
        .arg(format!("sqlite://{}", sh_path(db)))
        .arg(dir);
    ran(c).await
}

fn lines(r: &Ran) -> Vec<&str> {
    r.stdout.lines().collect()
}

#[tokio::test]
async fn a_checks_files_are_frozen_with_it_and_a_run_refuses_a_changed_one() {
    let d = temp("files");
    let store = temp("files-store");
    let db = store.join("s.db");
    let ran_log = store.join("ran");
    write(
        &d,
        "scripts/s.sh",
        &format!("echo x >> {}\n", sh_path(&ran_log)),
    );
    let files = "files = [\"scripts/s.sh\"]\n";
    write(&d, FILE, &text("main", 1, "sh scripts/s.sh", files));
    git_repo(&d);
    let times_ran = || std::fs::read_to_string(&ran_log).map_or(0, |t| t.lines().count());

    let frozen = ov(&["freeze"], &d, &db).await;
    assert_eq!(frozen.code, 0, "{}", frozen.stderr);
    // Unchanged, it freezes again to the same contract.
    assert_eq!(ov(&["freeze"], &d, &db).await.stdout, frozen.stdout);
    let first = ov(&["run", "-q"], &d, &db).await;
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(times_ran(), 1);

    // Edited: refused before the check runs, naming the file and the way on.
    let script = std::fs::read_to_string(d.join("scripts/s.sh")).unwrap();
    write(&d, "scripts/s.sh", &format!("{script}# more\n"));
    commit(&d, "edit");
    for command in ["run", "freeze"] {
        let r = ov(&[command], &d, &db).await;
        assert_eq!(r.code, 3, "{command}: {}", r.stderr);
        assert!(r.stdout.is_empty(), "{command}: {}", r.stdout);
        for says in [
            "scripts/s.sh",
            "estore the file",
            "bump `version`",
            "freeze",
        ] {
            assert!(r.stderr.contains(says), "{command}: {says}: {}", r.stderr);
        }
    }
    assert_eq!(times_ran(), 1);

    // Missing: refused too.
    std::fs::remove_file(d.join("scripts/s.sh")).unwrap();
    commit(&d, "gone");
    let r = ov(&["run", "-q"], &d, &db).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(r.stderr.contains("`scripts/s.sh`"), "{}", r.stderr);
    assert!(r.stderr.contains("does not exist"), "{}", r.stderr);
    assert_eq!(times_ran(), 1);

    // The edited file under a new version is a new contract.
    write(&d, "scripts/s.sh", &format!("{script}# more\n"));
    write(&d, FILE, &text("main", 2, "sh scripts/s.sh", files));
    commit(&d, "v2");
    let again = ov(&["freeze"], &d, &db).await;
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert_ne!(again.stdout, frozen.stdout);
    assert_eq!(ov(&["run", "-q"], &d, &db).await.code, 0);
    assert_eq!(times_ran(), 2);
}

#[tokio::test]
async fn a_listed_file_must_be_a_file_in_the_project() {
    let outside = temp("files-outside");
    std::fs::write(outside.join("s.sh"), "true\n").unwrap();
    let mut bad = vec![
        ("[\"none.sh\"]".to_owned(), "does not exist"),
        ("[\"../s.sh\"]".to_owned(), "project folder"),
        ("[\"a/../s.sh\"]".to_owned(), "project folder"),
        ("[\"\"]".to_owned(), "is empty"),
        ("[\"dir\"]".to_owned(), "not a regular file"),
        ("[\"s.sh\", \"s.sh\"]".to_owned(), "twice"),
        (
            format!("[\"{}\"]", sh_path(&outside.join("s.sh"))),
            "is absolute",
        ),
    ];
    if cfg!(unix) {
        bad.push(("[\"link.sh\"]".to_owned(), "symbolic link"));
        bad.push(("[\"out/s.sh\"]".to_owned(), "symbolic link"));
    }
    for (files, says) in bad {
        let d = temp("files-bad");
        std::fs::write(d.join("s.sh"), "true\n").unwrap();
        std::fs::create_dir(d.join("dir")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("s.sh"), d.join("link.sh")).unwrap();
            std::os::unix::fs::symlink(&*outside, d.join("out")).unwrap();
        }
        write(
            &d,
            FILE,
            &text("main", 1, "true", &format!("files = {files}\n")),
        );
        let mut c = bin();
        c.args(["freeze", "--store", "memory"]).arg(&*d);
        let r = ran(c).await;
        assert_eq!(r.code, 3, "{files}: {}", r.stderr);
        assert!(r.stderr.contains(says), "{files}: {says}: {}", r.stderr);
        assert!(r.stdout.is_empty(), "{files}: {}", r.stdout);
    }
}

#[tokio::test]
async fn all_judges_the_standing_contract_then_each_change_in_name_order() {
    let d = temp("all");
    let store = temp("all-store");
    let db = store.join("s.db");
    let log = store.join("log");
    let ok = store.join("ok");
    let logs = |name: &str| format!("echo {name} >> {}", sh_path(&log));
    write(&d, FILE, &text("main", 1, &logs("m"), ""));
    let b = format!("{}; test -e {}", logs("b"), sh_path(&ok));
    write(&d, &change("b"), &text("b", 1, &b, ""));
    write(&d, &change("a"), &text("a", 1, &logs("a"), ""));
    // A file beside the change folders is not a contract.
    write(&d, ".verdict/changes/README.md", "Change contracts.\n");
    write(&d, "n", "0\n");
    git_repo(&d);
    let ran_checks = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .replace('\n', ",")
    };
    let reset = || std::fs::write(&log, "").unwrap();

    // Nothing frozen: no check of any contract runs.
    let r = ov(&["run", "-q", "--all"], &d, &db).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(r.stderr.contains("is not frozen"), "{}", r.stderr);
    assert_eq!((r.stdout.as_str(), ran_checks().as_str()), ("", ""));

    // One not frozen is enough, wherever it is in the order.
    let all_but_one = ov(&["freeze"], &d, &db).await;
    assert_eq!(all_but_one.code, 0, "{}", all_but_one.stderr);
    let r = ov(&["run", "-q", "--all"], &d, &db).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(
        r.stderr.contains("local/p/a v1 is not frozen"),
        "{}",
        r.stderr
    );
    assert_eq!(ran_checks(), "");

    let frozen = ov(&["freeze", "--all"], &d, &db).await;
    assert_eq!(frozen.code, 0, "{}", frozen.stderr);
    let names: Vec<&str> = lines(&frozen)
        .iter()
        .map(|l| l.split(" sha256:").next().unwrap())
        .collect();
    assert_eq!(names, ["local/p/main v1", "local/p/a v1", "local/p/b v1"]);
    assert_eq!(
        ov(&["freeze", "--all"], &d, &db).await.stdout,
        frozen.stdout
    );

    // All accept: one line each on stdout, the verdicts on stderr.
    std::fs::write(&ok, "").unwrap();
    let r = ov(&["run", "--all"], &d, &db).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        lines(&r),
        [
            "local/p/main v1 accept",
            "local/p/a v1 accept",
            "local/p/b v1 accept"
        ]
    );
    assert_eq!(ran_checks(), "m,a,b,");
    assert_eq!(r.stderr.matches("| Verdict |").count(), 3, "{}", r.stderr);
    let shown = ov(&["show", "--all"], &d, &db).await;
    assert_eq!(
        (shown.code, &shown.stdout),
        (0, &r.stdout),
        "{}",
        shown.stderr
    );

    // One rejects: the others are still judged, and the run exits 1.
    std::fs::remove_file(&ok).unwrap();
    write(&d, "n", "1\n");
    commit(&d, "n1");
    reset();
    let r = ov(&["run", "-q", "--all"], &d, &db).await;
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(
        lines(&r),
        [
            "local/p/main v1 accept",
            "local/p/a v1 accept",
            "local/p/b v1 reject"
        ]
    );
    assert!(!r.stderr.contains("| Verdict |"), "{}", r.stderr);
    let shown = ov(&["show", "--all"], &d, &db).await;
    assert_eq!(
        (shown.code, &shown.stdout),
        (1, &r.stdout),
        "{}",
        shown.stderr
    );

    // A plain run judges the standing contract alone.
    write(&d, "n", "2\n");
    commit(&d, "n2");
    reset();
    let r = ov(&["run", "-q"], &d, &db).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(ran_checks(), "m,");
    // The others have no verdict for these files yet.
    let shown = ov(&["show", "--all"], &d, &db).await;
    assert_eq!(shown.code, 2, "{}", shown.stderr);
    assert_eq!(
        lines(&shown),
        [
            "local/p/main v1 accept",
            "local/p/a v1 no verdict",
            "local/p/b v1 no verdict"
        ]
    );

    // --all is every contract, so it takes no --contract; a redo is of one.
    for extra in [["--contract", "x.toml"], ["--redo", "why"]] {
        let mut args = vec!["run", "--all"];
        args.extend(extra);
        let r = ov(&args, &d, &db).await;
        assert_eq!(r.code, 3, "{extra:?}: {}", r.stderr);
        assert!(r.stderr.contains("--all"), "{extra:?}: {}", r.stderr);
    }
    let r = ov(&["run", "--base", "HEAD"], &d, &db).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(r.stderr.contains("--all"), "{}", r.stderr);
}

#[tokio::test]
async fn all_with_fail_fast_stops_at_the_first_contract_that_does_not_accept() {
    let d = temp("all-ff");
    let store = temp("all-ff-store");
    let db = store.join("s.db");
    let log = store.join("log");
    let logs = |name: &str, then: &str| format!("echo {name} >> {}; {then}", sh_path(&log));
    write(&d, FILE, &text("main", 1, &logs("m", "true"), ""));
    write(&d, &change("a"), &text("a", 1, &logs("a", "false"), ""));
    write(&d, &change("b"), &text("b", 1, &logs("b", "true"), ""));
    git_repo(&d);
    assert_eq!(ov(&["freeze", "--all"], &d, &db).await.code, 0);

    for by_variable in [false, true] {
        std::fs::write(&log, "").unwrap();
        write(&d, "n", &format!("{by_variable}\n"));
        commit(&d, "n");
        let mut c = bin();
        c.args(["run", "-q", "--all", "--store"])
            .arg(format!("sqlite://{}", sh_path(&db)));
        if by_variable {
            c.env("OSS_VERDICT_FAIL_FAST", "1");
        } else {
            c.arg("--fail-fast");
        }
        c.arg(&*d);
        let r = ran(c).await;
        assert_eq!(r.code, 1, "{}", r.stderr);
        assert_eq!(
            lines(&r),
            [
                "local/p/main v1 accept",
                "local/p/a v1 reject",
                "local/p/b v1 not judged"
            ]
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "m\na\n");
        // The one not judged has no verdict.
        let shown = ov(&["show", "--all"], &d, &db).await;
        assert_eq!(
            lines(&shown)[2],
            "local/p/b v1 no verdict",
            "{}",
            shown.stderr
        );
    }
}

#[tokio::test]
async fn a_change_folder_needs_a_contract_and_a_thread_of_its_own() {
    let d = temp("all-odd");
    write(&d, FILE, &text("main", 1, "true", ""));
    std::fs::create_dir_all(d.join(".verdict/changes/empty")).unwrap();
    let all = |d: &Path| {
        let mut c = bin();
        c.args(["run", "-q", "--all", "--store", "memory"]).arg(d);
        ran(c)
    };
    let r = all(&d).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(
        r.stderr
            .contains(".verdict/changes/empty holds no contract.toml"),
        "{}",
        r.stderr
    );

    write(&d, &change("empty"), &text("main", 1, "true", ""));
    let r = all(&d).await;
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert!(r.stderr.contains("thread of its own"), "{}", r.stderr);

    // A store that keeps nothing freezes for the run, as a plain run does.
    write(&d, &change("empty"), &text("one", 1, "true", ""));
    let r = all(&d).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        lines(&r),
        ["local/p/main v1 accept", "local/p/one v1 accept"]
    );
}

#[tokio::test]
async fn base_keeps_every_contract_the_revision_holds() {
    let d = temp("base");
    let store = temp("base-store");
    let db = store.join("s.db");
    let log = store.join("log");
    let logs = |name: &str| format!("echo {name} >> {}", sh_path(&log));
    write(&d, FILE, &text("main", 1, &logs("m"), ""));
    write(&d, &change("one"), &text("one", 1, &logs("o"), ""));
    git_repo(&d);
    let base = git(&d, &["rev-parse", "HEAD"]);
    assert_eq!(ov(&["freeze", "--all"], &d, &db).await.code, 0);
    let with_base = |rev: &str| {
        std::fs::write(&log, "").unwrap();
        let mut c = bin();
        c.args(["run", "-q", "--all", "--base", rev, "--store"])
            .arg(format!("sqlite://{}", sh_path(&db)))
            .arg(&*d);
        ran(c)
    };
    let refused = |r: &Ran, says: &[&str]| {
        assert_eq!(r.code, 3, "{}", r.stderr);
        for says in says {
            assert!(r.stderr.contains(says), "{says}: {}", r.stderr);
        }
        assert!(r.stdout.is_empty(), "{}", r.stdout);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "", "a check ran");
    };
    assert_eq!(with_base("HEAD").await.code, 0);

    // Deleted.
    let one = std::fs::read_to_string(d.join(change("one"))).unwrap();
    std::fs::remove_dir_all(d.join(".verdict/changes/one")).unwrap();
    commit(&d, "drop");
    refused(
        &with_base(&base).await,
        &[".verdict/changes/one/contract.toml", "is missing"],
    );
    // The full local freeze also protects the set without an explicit base.
    refused(
        &ov(&["run", "-q", "--all"], &d, &db).await,
        &["changes/one"],
    );

    // Changed under the same version, or a lower one, or as another thread.
    for (changed, says) in [
        (text("one", 1, "true", ""), "without a higher `version`"),
        (text("other", 2, "true", ""), "names another contract"),
        ("version = ".to_owned(), "cannot be read"),
    ] {
        write(&d, &change("one"), &changed);
        commit(&d, "weaken");
        refused(
            &with_base(&base).await,
            &[".verdict/changes/one/contract.toml", says],
        );
    }
    // The standing contract is held the same way.
    write(&d, &change("one"), &one);
    write(&d, FILE, &text("main", 1, "true", ""));
    commit(&d, "weaken main");
    refused(
        &with_base(&base).await,
        &[FILE, "without a higher `version`"],
    );

    // A higher version must be frozen, like any contract; then it is judged.
    write(&d, FILE, &text("main", 1, &logs("m"), ""));
    write(&d, &change("one"), &text("one", 2, "true", ""));
    write(&d, &change("two"), &text("two", 1, &logs("t"), ""));
    commit(&d, "bump and add");
    refused(&with_base(&base).await, &["local/p/one v2 is not frozen"]);
    assert_eq!(ov(&["freeze", "--all"], &d, &db).await.code, 0);
    let r = with_base(&base).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert_eq!(
        lines(&r),
        [
            "local/p/main v1 accept",
            "local/p/one v2 accept",
            "local/p/two v1 accept"
        ]
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "m\nt\n");

    // A revision git does not know, and a folder that is no repository.
    refused(
        &with_base("no-such-rev").await,
        &["no-such-rev is not a commit"],
    );
    let plain = temp("base-plain");
    write(&plain, FILE, &text("main", 1, "true", ""));
    let mut c = bin();
    c.args(["run", "--all", "--base", "HEAD", "--store", "memory"])
        .arg(&*plain);
    assert_eq!(ran(c).await.code, 3);
}

#[tokio::test]
async fn show_all_reads_a_commits_contracts_from_the_commit() {
    let d = temp("show-all");
    let store = temp("show-all-store");
    let db = store.join("s.db");
    write(&d, FILE, &text("main", 1, "true", ""));
    write(&d, &change("one"), &text("one", 1, "true", ""));
    git_repo(&d);
    let first = git(&d, &["rev-parse", "HEAD"]);
    assert_eq!(ov(&["freeze", "--all"], &d, &db).await.code, 0);
    let r = ov(&["run", "-q", "--all"], &d, &db).await;
    assert_eq!(r.code, 0, "{}", r.stderr);

    // Later files, with one contract fewer: the commit still has both.
    std::fs::remove_dir_all(d.join(".verdict/changes/one")).unwrap();
    commit(&d, "later");
    let now = ov(&["show", "--all"], &d, &db).await;
    assert_eq!(now.code, 3, "{}", now.stderr);
    assert!(now.stdout.is_empty(), "{}", now.stdout);
    assert!(now.stderr.contains("changes/one"), "{}", now.stderr);
    let then = ov(&["show", "--all", "--commit", &first], &d, &db).await;
    assert_eq!(then.code, 0, "{}", then.stderr);
    assert_eq!(then.stdout, r.stdout);
}
