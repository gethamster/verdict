//! A work tree with no git index, judged with the list of the files its
//! commit tracks: it has the digest of a checkout of that commit.

mod common;

use common::*;
use oss_verdict_cli::artifact::{self, Artifact, Source, TrackedList};
use oss_verdict_cli::contract::FILE;
use std::path::Path;

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repository whose commit tracks files its own rules ignore: one beside
/// other files, one in an ignored folder, and one alone in its folder. Its
/// check runs `run`.
fn repo(tag: &str, run: &str) -> Dir {
    let dir = temp(tag);
    write(&dir, FILE, &contract_text(1, "It works.", run));
    write(&dir, ".gitignore", "*.import\nout/\n");
    write(&dir, "a.txt", "a\n");
    write(&dir, "gen/data.import", "data\n");
    write(&dir, "gen/plain.txt", "plain\n");
    write(&dir, "out/keep/kept.bin", "kept\n");
    write(&dir, "only/x.import", "x\n");
    write(&dir, "tool.sh", "#!/bin/sh\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exec = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(dir.join("tool.sh"), exec).unwrap();
        std::os::unix::fs::symlink("gen/data.import", dir.join("link.import")).unwrap();
    }
    git(&dir, &["init", "-q"]);
    git(&dir, &["add", "--force", "--all"]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

/// The commit's files written out of `repo` into a new repository with no
/// index, as an unpacked `git archive` followed by `git init` is.
fn stage(repo: &Path, tag: &str) -> Dir {
    let to = temp(tag);
    let prefix = format!("--prefix={}/", sh_path(&to));
    git(repo, &["checkout-index", "--all", &prefix]);
    git(&to, &["init", "-q"]);
    assert!(!to.join(".git/index").exists());
    to
}

/// The files `repo`'s commit tracks, as a list, with `more` lines after
/// them.
fn list_of(repo: &Path, more: &str) -> (Dir, TrackedList) {
    let at = temp("list");
    let names = git(repo, &["ls-tree", "-r", "--name-only", "HEAD"]);
    let file = at.join("tracked");
    std::fs::write(&file, format!("{names}\n{more}")).unwrap();
    let list = TrackedList::read(&file).unwrap();
    (at, list)
}

fn digest(dir: &Path, cache: Option<&Path>, list: Option<&TrackedList>) -> Artifact {
    artifact::digest_with(dir, Source::Auto, cache, list).unwrap()
}

fn changes(before: &Artifact) -> Vec<String> {
    let changed = artifact::changed_since(before).unwrap();
    changed.iter().map(ToString::to_string).collect()
}

#[test]
fn a_listed_tree_has_the_digest_of_its_checkout() {
    let checkout = repo("tracked-r", "true");
    let staged = stage(&checkout, "tracked-t");
    let (_at, list) = list_of(&checkout, "");
    let want = digest(&checkout, None, None);
    let paths =
        |a: &Artifact| -> Vec<String> { a.entries().iter().map(|e| e.path.clone()).collect() };
    for tracked in ["gen/data.import", "out/keep/kept.bin", "only/x.import"] {
        assert!(paths(&want).iter().any(|p| p == tracked), "{tracked}");
    }

    // With no index, git calls the tracked files its rules match ignored.
    let bare = digest(&staged, None, None);
    assert_ne!(bare.digest(), want.digest());
    assert!(!paths(&bare).iter().any(|p| p == "gen/data.import"));

    // The list stands in for the index: the same entries, modes and hashes.
    let listed = digest(&staged, None, Some(&list));
    assert_eq!(listed.entries(), want.entries());
    assert_eq!(listed.digest(), want.digest());
    assert_eq!(listed.limitations(), want.limitations());
    // Where git has an index, the list says nothing new.
    assert_eq!(digest(&checkout, None, Some(&list)).digest(), want.digest());

    // Ignored files the list does not name are left out in both, and named
    // the same, also beside listed files in an ignored folder.
    for dir in [&checkout, &staged] {
        write(dir, "junk.import", "junk\n");
        write(dir, "out/x", "x\n");
        write(dir, "out/keep/built.bin", "built\n");
        write(dir, "out/deep/more/y", "y\n");
        write(dir, "only/y.import", "y\n");
    }
    let listed = digest(&staged, None, Some(&list));
    assert_eq!(listed.digest(), want.digest());
    let again = digest(&checkout, None, None);
    assert_eq!(again.digest(), want.digest());
    assert_eq!(listed.limitations(), again.limitations());
    let named = listed.limitations().join("\n");
    assert!(
        named.contains("junk.import") && named.contains("out/deep/"),
        "{named}"
    );
    assert!(
        !named.contains("data.import") && !named.contains("kept.bin"),
        "{named}"
    );

    // A listed file that changes changes the digest.
    write(&staged, "out/keep/kept.bin", "other\n");
    assert_ne!(digest(&staged, None, Some(&list)).digest(), want.digest());
}

#[test]
fn only_files_of_exactly_a_listed_name_are_judged() {
    let checkout = repo("tracked-exact-r", "true");
    let staged = stage(&checkout, "tracked-exact-t");
    let (_at, list) = list_of(&checkout, "");
    let want = digest(&staged, None, Some(&list));
    // A folder's name, a name nothing has, and a name under a file.
    let (_at, more) = list_of(
        &checkout,
        "out\nout/keep\r\nnot/there\n\ngen/data.import/x\n",
    );
    let more = digest(&staged, None, Some(&more));
    assert_eq!(more.entries(), want.entries());
    assert_eq!(more.limitations(), want.limitations());
    // The list is a file like any other when it lies among the files.
    let (_at, inside) = list_of(&checkout, "tracked.list\n");
    write(&staged, "tracked.list", "a.txt\n");
    let with_list = digest(&staged, None, Some(&inside));
    assert!(with_list.entries().iter().any(|e| e.path == "tracked.list"));
    assert_eq!(
        digest(&staged, None, Some(&list)).digest(),
        with_list.digest()
    );
}

#[test]
fn a_listed_file_in_a_nested_repository_is_named_from_the_judged_root() {
    let outer = temp("tracked-nested");
    write(&outer, FILE, &contract_text(1, "It works.", "true"));
    write(&outer, "sub/.gitignore", "*.gen\n");
    write(&outer, "sub/x.gen", "x\n");
    write(&outer, "sub/y.gen", "y\n");
    git(&outer.join("sub"), &["init", "-q"]);
    git(&outer, &["init", "-q"]);
    let at = temp("list");
    std::fs::write(at.join("tracked"), "sub/x.gen\nx.gen\n").unwrap();
    let list = TrackedList::read(&at.join("tracked")).unwrap();
    let has = |a: &Artifact, path: &str| a.entries().iter().any(|e| e.path == path);
    let bare = digest(&outer, None, None);
    assert!(!has(&bare, "sub/x.gen") && !has(&bare, "sub/y.gen"));
    let listed = digest(&outer, None, Some(&list));
    assert!(has(&listed, "sub/x.gen") && !has(&listed, "sub/y.gen"));
}

#[test]
fn outside_a_work_tree_a_list_changes_nothing() {
    let dir = temp("tracked-plain");
    write(&dir, ".gitignore", "*.import\n");
    write(&dir, "gen/data.import", "data\n");
    let at = temp("list");
    std::fs::write(at.join("tracked"), "gen/data.import\nnot/there\n").unwrap();
    let list = TrackedList::read(&at.join("tracked")).unwrap();
    let (listed, bare) = (digest(&dir, None, Some(&list)), digest(&dir, None, None));
    assert_eq!(listed, bare);
    assert!(bare.entries().iter().any(|e| e.path == "gen/data.import"));
}

#[test]
fn kept_hashes_serve_a_tree_with_and_without_its_list() {
    let checkout = repo("tracked-kept-r", "true");
    let staged = stage(&checkout, "tracked-kept-t");
    let (_at, list) = list_of(&checkout, "");
    let cache = temp("tracked-cache");
    let cache = Some(&*cache);
    // Old enough for a file's status to vouch for its bytes.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let (bare, listed) = (
        digest(&staged, None, None),
        digest(&staged, None, Some(&list)),
    );
    assert_ne!(bare.digest(), listed.digest());
    for _ in 0..2 {
        assert_eq!(
            digest(&staged, cache, Some(&list)).digest(),
            listed.digest()
        );
        assert_eq!(digest(&staged, cache, None).digest(), bare.digest());
    }
    assert_eq!(
        digest(&staged, cache, Some(&list)).digest(),
        listed.digest()
    );
    // A listed file rewritten while the list was not given is read again.
    write(&staged, "gen/data.import", "other\n");
    assert_eq!(digest(&staged, cache, None).digest(), bare.digest());
    let changed = digest(&staged, cache, Some(&list));
    assert_ne!(changed.digest(), listed.digest());
    assert_eq!(
        changed.digest(),
        digest(&staged, None, Some(&list)).digest()
    );
}

#[test]
fn after_the_checks_a_listed_file_is_a_judged_file() {
    let checkout = repo("tracked-after-r", "true");
    let staged = stage(&checkout, "tracked-after-t");
    write(&staged, ".gitignore", "*.import\nout/\nbuild/\n");
    let (_at, list) = list_of(
        &checkout,
        "out/later.bin\nmade/later.import\nbuild/deep/later.bin\n",
    );
    let before = digest(&staged, None, Some(&list));
    let none: [&str; 0] = [];
    assert_eq!(changes(&before), none);

    // What git ignores and the list does not name is a check's to write,
    // also beside listed files.
    write(&staged, "junk.import", "junk\n");
    write(&staged, "out/x", "x\n");
    write(&staged, "out/keep/built.bin", "built\n");
    write(&staged, "only/y.import", "y\n");
    write(&staged, "build/other.bin", "other\n");
    assert_eq!(changes(&before), none);

    // A listed file changed, deleted or made is named, wherever it lies.
    write(&staged, "gen/data.import", "more\n");
    std::fs::remove_file(staged.join("only/x.import")).unwrap();
    write(&staged, "out/later.bin", "later\n");
    write(&staged, "made/later.import", "later\n");
    write(&staged, "build/deep/later.bin", "later\n");
    assert_eq!(
        changes(&before),
        [
            "build/deep/later.bin (created)",
            "gen/data.import (changed)",
            "made/later.import (created)",
            "only/x.import (deleted)",
            "out/later.bin (created)",
        ]
    );
    // Without the list those files are ignored, as before.
    let staged = stage(&checkout, "tracked-after-u");
    let before = digest(&staged, None, None);
    write(&staged, "gen/data.import", "more\n");
    write(&staged, "out/later.bin", "later\n");
    assert_eq!(changes(&before), none);
}

async fn cli(args: &[&str], list: Option<&Path>) -> Ran {
    let mut c = bin();
    c.args(args);
    if let Some(list) = list {
        c.env("OSS_VERDICT_TRACKED_LIST", list);
    }
    ran(c).await
}

#[tokio::test]
async fn a_check_that_changes_a_listed_file_stops_the_run() {
    let checkout = repo("tracked-run-r", "echo more >> gen/data.import");
    let (at, _) = list_of(&checkout, "");
    let list = sh_path(&at.join("tracked"));
    let run = ["run", "--quiet", "--store", "memory"];
    let staged = stage(&checkout, "tracked-run-t");
    let dir = sh_path(&staged);
    let r = cli(&[&run[..], &["--tracked-list", &list, &dir]].concat(), None).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("gen/data.import (changed)"),
        "{}",
        r.stderr
    );
    // Without the list the file is ignored, and the check's to write.
    let staged = stage(&checkout, "tracked-run-u");
    let dir = sh_path(&staged);
    let r = cli(&[&run[..], &[&dir]].concat(), None).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
}

#[tokio::test]
async fn a_list_that_cannot_be_used_is_refused_before_anything_runs() {
    let checkout = repo("tracked-bad-r", "touch ran");
    let staged = stage(&checkout, "tracked-bad-t");
    let dir = sh_path(&staged);
    let at = temp("list");
    let file = |name: &str, text: &str| {
        std::fs::write(at.join(name), text).unwrap();
        sh_path(&at.join(name))
    };
    let absolute = if cfg!(windows) { "C:/x" } else { "/x" };
    let cases = [
        (
            file("up", "a.txt\n\n../x\n"),
            "line 3 (\"../x\") holds `.`, `..` or a drive",
        ),
        (
            file("here", "gen/./data.import\n"),
            "line 1 (\"gen/./data.import\") holds `.`",
        ),
        (file("abs", &format!("a.txt\r\n{absolute}\r\n")), "line 2"),
        (
            file("quoted", "a.txt\n\"caf\\303\\251.txt\"\n"),
            "line 2 (\"caf\\303\\251.txt\") starts with `\"`",
        ),
        (sh_path(&at.join("missing")), "cannot be read"),
    ];
    for (list, says) in &cases {
        for command in [&["run", "--quiet"][..], &["show"]] {
            let args = [
                command,
                &["--store", "memory", "--tracked-list", list, &dir],
            ]
            .concat();
            let r = cli(&args, None).await;
            assert_eq!(r.code, 3, "{list}: {}{}", r.stdout, r.stderr);
            assert!(r.stderr.contains(says), "{list}: {}", r.stderr);
            assert!(r.stderr.contains(list.as_str()), "{list}: {}", r.stderr);
            assert!(!staged.join("ran").exists(), "{list}");
        }
    }
    // The variable is read when the flag is not given, and an empty one is
    // refused like a file that is not there.
    let r = cli(
        &["run", "--quiet", "--store", "memory", &dir],
        Some(Path::new(&cases[0].0)),
    )
    .await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("line 3"), "{}", r.stderr);
    let r = cli(&["show", "--store", "memory", &dir], Some(Path::new(""))).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("$OSS_VERDICT_TRACKED_LIST"),
        "{}",
        r.stderr
    );
    // A commit has an index of its own.
    let (at, _) = list_of(&checkout, "");
    let list = sh_path(&at.join("tracked"));
    let repo = sh_path(&checkout);
    let show = ["show", "--store", "memory", "--commit", "HEAD"];
    let r = cli(
        &[&show[..], &["--tracked-list", &list, &repo]].concat(),
        None,
    )
    .await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("--commit"), "{}", r.stderr);
    let r = cli(&[&show[..], &[&repo]].concat(), Some(Path::new(&list))).await;
    assert_eq!(r.code, 3, "{}{}", r.stdout, r.stderr);
}
