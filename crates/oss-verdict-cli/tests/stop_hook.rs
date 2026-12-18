//! The Claude Code Stop hook in docs/coding-agents.md behaves as described:
//! it runs the frozen checks and blocks Claude once on a reject.

mod common;

use common::system_env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_oss-verdict");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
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

/// Runs the documented Stop hook in `project` with Claude Code's Stop input,
/// whose `stop_hook_active` field is written as `active`.
fn stop_hook(hook: &Path, project: &Path, home: &Path, active: &str) -> (i32, String) {
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let link = bin_dir.join(format!("oss-verdict{}", std::env::consts::EXE_SUFFIX));
    if !link.exists() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(BIN, &link).unwrap();
        #[cfg(windows)]
        std::fs::copy(BIN, &link).unwrap();
    }
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths([bin_dir].into_iter().chain(std::env::split_paths(&path)));
    let input = format!(
        r#"{{"session_id":"s","transcript_path":"/dev/null","cwd":"{}","hook_event_name":"Stop",{active}}}"#,
        project.display()
    );
    // Run as the docs install it: executable on Unix; on Windows through sh,
    // as Claude Code runs hooks there (in Git Bash).
    #[cfg(unix)]
    let mut hook = Command::new(hook);
    #[cfg(windows)]
    let mut hook = {
        let mut c = Command::new(common::sh());
        c.arg(hook);
        c
    };
    let mut child = hook
        .current_dir(project)
        .env_clear()
        .envs(system_env())
        .env("PATH", path.unwrap())
        .env("HOME", home)
        .env("LOCALAPPDATA", home)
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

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
    // The project passes, but a separate contract requires a receipt.
    let change = p.join(".oss-verdict/changes/receipt");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(
        change.join("contract.toml"),
        read(&p.join(".oss-verdict/contract.toml"))
            .replace("thread = \"t\"", "thread = \"receipt\"")
            .replace("answer.txt", "receipt.txt")
            .replace("says-yes", "has-receipt"),
    )
    .unwrap();
    std::fs::write(p.join("receipt.txt"), "no\n").unwrap();
    let freeze = Command::new(BIN)
        .args(["freeze", "--all"])
        .current_dir(p)
        .env_clear()
        .envs(system_env())
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", home.path())
        .env("LOCALAPPDATA", home.path())
        .output()
        .unwrap();
    assert!(
        freeze.status.success(),
        "{}",
        String::from_utf8_lossy(&freeze.stderr)
    );

    let (code, err) = stop_hook(&hook, p, home.path(), NOT_YET);
    assert_eq!(code, 2, "a failed change contract blocks: {err}");
    assert!(err.contains("has-receipt"), "{err}");
    std::fs::write(p.join("receipt.txt"), "yes\n").unwrap();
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
