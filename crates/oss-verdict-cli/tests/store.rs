//! Where records are kept: a local SQLite file by default, or any store named
//! with --store, with the same records whichever it is.

mod common;

use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// A committed git project whose check passes after `sleep`.
fn project(tag: &str, sleep: &str) -> Dir {
    let d = temp(tag);
    std::fs::write(
        d.join(oss_verdict_cli::contract::FILE),
        contract_text(1, "It works.", &format!("sleep {sleep}")),
    )
    .unwrap();
    git_repo(&d);
    d
}

async fn ov(args: &[&str], dir: &Path, home: &Path) -> Ran {
    let mut c = bin();
    c.args(args)
        .arg(dir)
        .env("HOME", home)
        .env("LOCALAPPDATA", home);
    ran(c).await
}

/// Where the default store lands for `home` on this platform.
fn default_db(home: &Path) -> PathBuf {
    let base = if cfg!(windows) {
        home.to_owned()
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".local/share")
    };
    base.join("oss-verdict/verdicts.db")
}

#[tokio::test]
async fn local_store_is_the_default() {
    let (home, dir) = (temp("home"), project("local", "0"));
    let status = || git(&dir, &["status", "--porcelain", "--ignored"]);
    assert_eq!(status(), "");

    let freeze = ov(&["freeze"], &dir, &home).await;
    assert_eq!(freeze.code, 0, "{}", freeze.stderr);
    let run = ov(&["run", "--quiet"], &dir, &home).await;
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.starts_with("## oss-verdict: ACCEPT"),
        "{}",
        run.stdout
    );
    assert!(
        default_db(&home).is_file(),
        "no store at {}",
        default_db(&home).display()
    );

    // A later process reads what this one stored, and reruns nothing.
    let show = ov(&["show"], &dir, &home).await;
    assert_eq!(
        (show.code, &show.stdout),
        (0, &run.stdout),
        "{}",
        show.stderr
    );
    let again = ov(&["run", "--quiet"], &dir, &home).await;
    assert_eq!(again.code, 0, "{}", again.stderr);
    assert!(again.stderr.contains("already judged"), "{}", again.stderr);

    // No record was written under the project.
    assert_eq!(status(), "", "the project changed");
}

/// The verdict record without what differs by design between stores: row ids,
/// times and the attempt named in runner_id.
fn comparable(mut v: Value) -> Value {
    let o = v.as_object_mut().unwrap();
    for k in ["id", "contract_id", "issued_at", "runner_id"] {
        assert!(o.remove(k).is_some(), "the record lacks {k}");
    }
    for row in o["obligations"].as_array_mut().unwrap() {
        let ids = row["evidence_ids"].as_array().unwrap().len();
        row["evidence_ids"] = ids.into();
    }
    v
}

#[tokio::test]
#[ignore = "needs Postgres via DATABASE_URL"]
async fn every_store_keeps_the_same_records() {
    let pg = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let dir = project("stores", "0");
    let home = temp("stores-home");
    let file = temp("stores-file");
    let sqlite = format!("sqlite://{}", file.join("verdicts.db").display());
    // A tenant of its own, since the Postgres database is shared.
    let tenant = format!(
        "t{}{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );

    let mut records = Vec::new();
    for store in ["memory", sqlite.as_str(), pg.as_str()] {
        let at = ["--store", store, "--tenant", &tenant];
        if store != "memory" {
            let f = ov(&[&["freeze"][..], &at].concat(), &dir, &home).await;
            assert_eq!(f.code, 0, "{store}: {}", f.stderr);
        }
        // run refuses a password in --store, so it reads the store from
        // $OSS_VERDICT_STORE, as anyone with a password in the URL must.
        let mut c = bin();
        c.args(["run", "--quiet", "--format", "json", "--tenant", &tenant])
            .arg(&*dir)
            .env("HOME", &*home)
            .env("LOCALAPPDATA", &*home)
            .env("OSS_VERDICT_STORE", store);
        let run = ran(c).await;
        assert_eq!(run.code, 0, "{store}: {}", run.stderr);
        let record: Value = serde_json::from_str(&run.stdout).unwrap();
        if store != "memory" {
            let show = ov(
                &[&["show", "--format", "json"][..], &at].concat(),
                &dir,
                &home,
            )
            .await;
            assert_eq!(show.code, 0, "{store}: {}", show.stderr);
            assert_eq!(
                serde_json::from_str::<Value>(&show.stdout).unwrap(),
                record,
                "{store}"
            );
        }
        records.push((store.to_owned(), comparable(record)));
    }
    for (store, record) in &records[1..] {
        assert_eq!(record, &records[0].1, "{store} differs from memory");
    }

    // An unrelated $DATABASE_URL is never opened: the default store is used.
    let mut c = bin();
    c.args(["show", "--tenant", &tenant])
        .arg(&*dir)
        .env("HOME", &*home)
        .env("DATABASE_URL", &pg);
    let r = ran(c).await;
    assert_eq!(r.code, 2, "the default store should be empty: {}", r.stderr);
}

#[tokio::test]
async fn concurrent_runs_share_one_file() {
    let dir = project("concurrent", "0.5");
    let (home, file) = (temp("concurrent-home"), temp("concurrent-file"));
    let store = format!("sqlite://{}", file.join("verdicts.db").display());
    let go = |args: Vec<String>| {
        let mut c = bin();
        c.args(&args).arg(&*dir).env("HOME", &*home);
        ran(c)
    };
    let at = |cmd: &[&str], env: Option<&str>| -> Vec<String> {
        let mut a: Vec<String> = cmd.iter().map(|s| s.to_string()).collect();
        a.extend(["--store".into(), store.clone()]);
        if let Some(env) = env {
            a.extend(["--env".into(), env.into()]);
        }
        a
    };
    let no_lock = |r: &Ran| {
        let e = r.stderr.to_lowercase();
        assert!(!e.contains("lock") && !e.contains("busy"), "{}", r.stderr);
    };

    // Two processes create the file and freeze at once.
    let (a, b) = tokio::join!(go(at(&["freeze"], None)), go(at(&["freeze"], None)));
    for r in [&a, &b] {
        assert_eq!(r.code, 0, "{}", r.stderr);
        no_lock(r);
    }

    // Two runs in one environment: one verdict, which both report.
    let (a, b) = tokio::join!(
        go(at(&["run", "-q"], Some("e"))),
        go(at(&["run", "-q"], Some("e")))
    );
    for r in [&a, &b] {
        assert!(matches!(r.code, 0 | 2), "{}", r.stderr);
        assert!(
            r.stdout.starts_with("## oss-verdict: ACCEPT"),
            "{}{}",
            r.stdout,
            r.stderr
        );
        no_lock(r);
    }
    assert!(
        a.code == 0 || b.code == 0,
        "neither run settled the verdict"
    );
    let id = |r: &Ran| {
        r.stdout
            .lines()
            .find(|l| l.starts_with("| Verdict |"))
            .unwrap()
            .to_owned()
    };
    assert_eq!(id(&a), id(&b), "two verdicts for one environment");

    // Two runs in two environments: one verdict each.
    let (c, d) = tokio::join!(
        go(at(&["run", "-q"], Some("f"))),
        go(at(&["run", "-q"], Some("g")))
    );
    for r in [&c, &d] {
        assert_eq!(r.code, 0, "{}", r.stderr);
        no_lock(r);
    }
    assert_ne!(id(&c), id(&d));

    // Two redos of one verdict: the first to record makes the next revision.
    // The other recorded nothing and says why, unless it started so late
    // that it redid that revision in turn.
    let redo = || {
        let mut a = at(&["run", "-q"], Some("e"));
        a.extend(["--redo".into(), "judged twice at once".into()]);
        go(a)
    };
    let (a, b) = tokio::join!(redo(), redo());
    let mut recorded = 0;
    for r in [&a, &b] {
        no_lock(r);
        match r.code {
            0 => recorded += 1,
            2 => assert!(
                r.stderr.contains("another run redid the verdict"),
                "{}",
                r.stderr
            ),
            code => panic!("a redo exited {code}: {}", r.stderr),
        }
    }
    assert!(recorded >= 1, "neither redo was recorded");
    let shown = go(at(&["show", "--format", "json"], Some("e"))).await;
    assert_eq!(shown.code, 0, "{}", shown.stderr);
    let shown: serde_json::Value = serde_json::from_str(&shown.stdout).unwrap();
    assert_eq!(shown["revision"], 1 + recorded, "{shown}");
    assert_eq!(shown["redo_reason"], "judged twice at once", "{shown}");
}

#[tokio::test]
async fn the_store_file_is_complete_on_its_own() {
    // After the commands finish, the database file alone holds every record:
    // a copy without its -wal and -shm files still shows the verdict.
    let (home, dir, kept) = (
        temp("whole-home"),
        project("whole", "0"),
        temp("whole-file"),
    );
    let store = format!("sqlite://{}", kept.join("verdicts.db").display());
    for args in [vec!["freeze"], vec!["run", "--quiet"]] {
        let r = ov(&[&args[..], &["--store", &store]].concat(), &dir, &home).await;
        assert_eq!(r.code, 0, "{args:?}: {}", r.stderr);
    }
    let copy = temp("whole-copy");
    std::fs::copy(kept.join("verdicts.db"), copy.join("verdicts.db")).unwrap();
    let copied = format!("sqlite://{}", copy.join("verdicts.db").display());
    let show = ov(&["show", "--store", &copied], &dir, &home).await;
    assert_eq!(
        show.code, 0,
        "the file alone lacks the verdict: {}",
        show.stderr
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_data_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (home, dir) = (temp("private-home"), project("private", "0"));
    let r = ov(&["freeze"], &dir, &home).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    let folder = default_db(&home).parent().unwrap().to_owned();
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "{}", folder.display());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn xdg_data_home_is_honored_when_absolute() {
    let (home, dir, xdg) = (temp("xdg-home"), project("xdg", "0"), temp("xdg-data"));
    let freeze = |xdg_value: String| {
        let mut c = bin();
        c.args(["freeze"])
            .arg(&*dir)
            .env("HOME", &*home)
            .env("XDG_DATA_HOME", xdg_value);
        ran(c)
    };
    let r = freeze(xdg.display().to_string()).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(xdg.join("oss-verdict/verdicts.db").is_file());
    // A relative XDG_DATA_HOME is ignored, as the spec says.
    let r = freeze("relative/data".into()).await;
    assert_eq!(r.code, 0, "{}", r.stderr);
    assert!(home.join(".local/share/oss-verdict/verdicts.db").is_file());
}
