//! The README and the docs say true things: the demo shown is the real one,
//! every relative link resolves, the reference moved out of the README is
//! still documented, and the Claude Code Stop hook behaves as described.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_oss-verdict");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn readme() -> String {
    read(&repo().join("README.md"))
}

fn docs() -> Vec<PathBuf> {
    let mut pages: Vec<PathBuf> = std::fs::read_dir(repo().join("docs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    pages.sort();
    pages
}

/// The lines of `text` that are not inside a fenced code block.
fn outside_fences(text: &str) -> Vec<(usize, &str)> {
    let mut fenced = false;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            out.push((n + 1, line));
        }
    }
    out
}

/// The body of the first fenced block after `<!-- name -->`.
fn marked_block(text: &str, name: &str) -> String {
    let start = text
        .find(&format!("<!-- {name} -->"))
        .unwrap_or_else(|| panic!("no <!-- {name} --> marker"));
    let end = text[start..]
        .find(&format!("<!-- /{name} -->"))
        .unwrap_or_else(|| panic!("no <!-- /{name} --> marker"))
        + start;
    let block = &text[start..end];
    let body = block.split_once("```").expect("a fenced block").1;
    let body = body.split_once('\n').expect("a fence line").1;
    body.rsplit_once("```")
        .expect("a closed block")
        .0
        .to_owned()
}

#[test]
fn readme_is_scannable() {
    let readme = readme();
    let lines: Vec<&str> = readme.lines().collect();
    assert!(lines.len() <= 180, "README is {} lines", lines.len());
    assert_eq!(lines[0], "# oss-verdict", "the title comes first");

    let top = &lines[..8];
    let badges = top.iter().filter(|l| l.starts_with("[![")).count();
    assert!(badges >= 2, "badges under the title");
    let pitch = top.iter().any(|l| {
        !l.is_empty() && !l.starts_with('#') && !l.starts_with("[![") && !l.starts_with('>')
    });
    assert!(pitch, "a one-line pitch under the badges");

    let demo = readme.find("<!-- demo -->").expect("the demo");
    let install = readme.find("## Install").expect("an Install section");
    assert!(demo < install, "the demo comes before install");

    for (n, line) in outside_fences(&readme) {
        if line.starts_with('|') {
            continue;
        }
        assert!(
            line.chars().count() <= 400,
            "README line {n} is a wall of text ({} characters)",
            line.chars().count()
        );
    }
}

/// GitHub's anchor for a heading: lowercase, punctuation dropped, spaces
/// turned into hyphens.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

fn anchors(text: &str) -> Vec<String> {
    outside_fences(text)
        .into_iter()
        .filter(|(_, l)| l.starts_with('#'))
        .map(|(_, l)| slug(l.trim_start_matches('#')))
        .collect()
}

/// Every `](target)` in `text` that is not a URL.
fn relative_links(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (n, line) in outside_fences(text) {
        let mut rest = line;
        while let Some(i) = rest.find("](") {
            rest = &rest[i + 2..];
            let Some(end) = rest.find(')') else { break };
            let target = &rest[..end];
            if !target.contains("://") && !target.starts_with("mailto:") {
                out.push((n, target.to_owned()));
            }
            rest = &rest[end..];
        }
    }
    out
}

#[test]
fn docs_links_resolve() {
    let mut pages = vec![
        repo().join("README.md"),
        repo().join("skills/oss-verdict/SKILL.md"),
    ];
    pages.extend(docs());
    let mut checked = 0;
    for page in pages {
        let text = read(&page);
        for (n, target) in relative_links(&text) {
            let (path, anchor) = match target.split_once('#') {
                Some((p, a)) => (p, Some(a)),
                None => (target.as_str(), None),
            };
            let file = if path.is_empty() {
                page.clone()
            } else {
                page.parent().unwrap().join(path)
            };
            let at = format!("{}:{n}: {target}", page.display());
            assert!(file.exists(), "{at}: no such file");
            if let Some(anchor) = anchor {
                assert!(
                    anchors(&read(&file)).iter().any(|a| a == anchor),
                    "{at}: no heading makes #{anchor}"
                );
            }
            checked += 1;
        }
    }
    assert!(
        checked >= 20,
        "only {checked} links found; is the scan broken?"
    );
}

/// One line of demo output with what changes between runs replaced: the
/// temporary path, digests, the environment and timings. In the demo's
/// output a bare number is always a timing ("13 ms)"); verdict and evidence
/// numbers carry a `#`.
fn normalized(line: &str) -> String {
    if line.starts_with("| Environment |") {
        return "| Environment | <env> |".into();
    }
    let mut words: Vec<String> = Vec::new();
    for word in line.split(' ') {
        let word = if word.contains("oss-verdict-demo-") {
            "<tmp>".to_owned()
        } else if let Some(i) = word.find("sha256:") {
            let hex = &word[i + 7..];
            let len = hex.chars().take_while(|c| c.is_ascii_hexdigit()).count();
            assert_eq!(len, 64, "a full digest in {line:?}");
            format!("{}sha256:<digest>{}", &word[..i], &hex[64..])
        } else if word.chars().all(|c| c.is_ascii_digit()) && !word.is_empty() {
            "<n>".to_owned()
        } else {
            word.to_owned()
        };
        words.push(word);
    }
    words.join(" ")
}

#[test]
fn readme_demo_is_real() {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(BIN)
        .arg("demo")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", home.path())
        .env("TMPDIR", home.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let real = String::from_utf8(out.stdout).unwrap();

    let shown = marked_block(&readme(), "demo");
    let shown = shown
        .strip_prefix("$ oss-verdict demo\n")
        .expect("the block starts with the command");
    let real: Vec<String> = real.lines().map(normalized).collect();
    let shown: Vec<String> = shown.lines().map(normalized).collect();
    assert_eq!(
        shown, real,
        "the README's demo differs from `oss-verdict demo`"
    );
}

#[test]
fn reference_is_documented() {
    let text: String = docs().iter().map(|p| read(p)).collect();
    let facts = [
        // the contract file
        "author",
        "decision_refs",
        "decision_ref",
        "acceptance_rule",
        "applicability",
        "scope",
        "limitations",
        "required_coverage",
        "timeout_secs = 600",
        "mandatory = true",
        "Unknown fields are refused",
        "bump `version`",
        // checks
        "sh -c <run>",
        "126, 127",
        "129, 130, 137, 143",
        "process group is killed",
        "./check.sh",
        // the artifact
        "HEAD^{tree}",
        "manifest of every file's hash",
        "nested repository",
        "limitations",
        // environments and stores
        "$OSS_VERDICT_ENV",
        "$OSS_VERDICT_STORE",
        "$OSS_VERDICT_SERVER",
        "$OSS_VERDICT_TENANT",
        "default `local`",
        "sqlite://PATH",
        "postgres://",
        "--store memory",
        "`oss_verdict` schema",
        "$DATABASE_URL",
        "XDG_DATA_HOME",
        "Library/Application Support",
        "a store inside the judged files is refused",
        // output and exit codes
        "--format markdown",
        "--format json",
        "--format in-toto",
        "| 0 | accept",
        "| 1 | reject",
        "| 2 | undecided",
        "| 3 | error",
        "| 4 | the store or service is unavailable",
        "completions",
        // the service
        "OSS_VERDICT_ADDR",
        "Idempotency-Key",
        "a replay returns 200",
        "a changed body returns 409",
        "insert-only",
        "/v1/contracts/{tenant}/{project}/{thread}/{version}",
        "/v1/attempts/{tenant}/{id}",
        "/v1/evidence?tenant=&contract=",
        "/v1/verdicts/{tenant}/{project}/{thread}/{version}/{artifact_digest}/{environment_id}",
        "/v1/verdicts?tenant=&decision_ref=",
        "docker compose -f deploy/local/docker-compose.yml up -d",
        // what the README used to carry
        "Boomerang Rate",
        "GenAI semantic conventions",
        "no vendor integration or endorsement",
    ];
    let missing: Vec<&str> = facts.into_iter().filter(|f| !text.contains(f)).collect();
    assert!(missing.is_empty(), "not documented in docs/: {missing:?}");
}

/// Runs the documented Stop hook in `project` with Claude Code's Stop input,
/// whose `stop_hook_active` field is written as `active`.
fn stop_hook(hook: &Path, project: &Path, home: &Path, active: &str) -> (i32, String) {
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let link = bin_dir.join("oss-verdict");
    if !link.exists() {
        std::os::unix::fs::symlink(BIN, &link).unwrap();
    }
    let path = format!("{}:{}", bin_dir.display(), std::env::var("PATH").unwrap());
    let input = format!(
        r#"{{"session_id":"s","transcript_path":"/dev/null","cwd":"{}","hook_event_name":"Stop",{active}}}"#,
        project.display()
    );
    let mut child = Command::new(hook)
        .current_dir(project)
        .env_clear()
        .env("PATH", path)
        .env("HOME", home)
        .env("CLAUDE_PROJECT_DIR", project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().expect("the hook exited"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const NOT_YET: &str = r#""stop_hook_active":false"#;

#[test]
fn claude_code_stop_hook_works() {
    let script = marked_block(&read(&repo().join("docs/coding-agents.md")), "stop-hook");
    let home = tempfile::tempdir().unwrap();
    let hook = home.path().join("verdict-stop.sh");
    std::fs::write(&hook, &script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    // A project whose one obligation holds while answer.txt says yes.
    let project = tempfile::tempdir().unwrap();
    let p = project.path();
    std::fs::create_dir_all(p.join(".oss-verdict")).unwrap();
    std::fs::write(
        p.join(".oss-verdict/contract.toml"),
        r#"project = "p"
thread = "t"
version = 1

[[check]]
id = "answer"
run = "grep -qx yes answer.txt"

[[obligation]]
id = "says-yes"
claim = "answer.txt says yes."
falsifier = "answer.txt says anything else"
check = "answer"
"#,
    )
    .unwrap();
    std::fs::write(p.join("answer.txt"), "yes\n").unwrap();
    let freeze = Command::new(BIN)
        .arg("freeze")
        .current_dir(p)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(
        freeze.status.success(),
        "{}",
        String::from_utf8_lossy(&freeze.stderr)
    );

    let (code, err) = stop_hook(&hook, p, home.path(), NOT_YET);
    assert_eq!(code, 0, "an accept lets Claude stop: {err}");

    std::fs::write(p.join("answer.txt"), "no\n").unwrap();
    let (code, err) = stop_hook(&hook, p, home.path(), NOT_YET);
    assert_eq!(code, 2, "a reject blocks: {err}");
    assert!(err.contains("REJECT"), "the verdict is on stderr: {err}");
    assert!(err.contains("says-yes"), "naming the obligation: {err}");

    // After one block Claude may stop, however the JSON is spaced.
    for again in [r#""stop_hook_active":true"#, r#""stop_hook_active" : true"#] {
        let (code, err) = stop_hook(&hook, p, home.path(), again);
        assert_eq!(code, 0, "after one block, Claude may stop ({again}): {err}");
    }

    // An error is a notice, never a block: here, a contract edited without
    // a new version.
    std::fs::write(
        p.join(".oss-verdict/contract.toml"),
        read(&p.join(".oss-verdict/contract.toml")).replace("says yes.", "says yes!"),
    )
    .unwrap();
    let (code, err) = stop_hook(&hook, p, home.path(), NOT_YET);
    assert_eq!(code, 1, "an error is a non-blocking notice: {err}");
    assert!(err.contains("version"), "naming the reason: {err}");

    let bare = tempfile::tempdir().unwrap();
    let (code, err) = stop_hook(&hook, bare.path(), home.path(), NOT_YET);
    assert_eq!(code, 0, "a project without a contract never blocks: {err}");
}
