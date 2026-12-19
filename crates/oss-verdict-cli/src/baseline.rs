//! A project check must not silently turn into a narrower check. Git supplies
//! tracked names. SQLite freezes also remember changes in an untracked project.
//! These are local guardrails. A gate must still supply its trusted base.
use crate::artifact::{contract_paths_in_tree, finish, git_out, in_work_tree, run_git};
use crate::contract::{self, Project};
use crate::place::{create_private_dir, Place};
use crate::{Error, Result};
use oss_verdict_store::StoreUrl;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn optional_git(dir: &Path, args: &[&str]) -> Result<Option<String>> {
    let output = run_git(dir, args)?;
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    Ok(Some(finish(output, args)?.trim().to_owned()))
}

// Treat a supported directory migration as the same contract.
fn relative(path: &str) -> &str {
    path.split_once('/').map_or(path, |(_, tail)| tail)
}

fn tracked(dir: &Path, required: &mut BTreeSet<String>) -> Result<String> {
    if !in_work_tree(dir) {
        return Ok(String::new());
    }
    let branch = optional_git(dir, &["symbolic-ref", "-q", "HEAD"])?;
    let Some(head) = optional_git(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])? else {
        return Ok(branch.unwrap_or_default());
    };
    let mut include = |rev: &str| -> Result<()> {
        for path in contract_paths_in_tree(dir, rev)? {
            required.insert(relative(&path).to_owned());
        }
        Ok(())
    };
    include(&head)?;
    // A topic can already contain the deletion. Compare with its fork
    // point, not a newer tip that might include unrelated additions.
    let targets = [
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        "refs/remotes/origin/master",
        "refs/heads/main",
        "refs/heads/master",
    ];
    let mut args = vec!["for-each-ref", "--format=%(refname)"];
    args.extend(targets);
    let refs = git_out(dir, &args)?;
    if let Some(target) = targets
        .iter()
        .find(|target| refs.lines().any(|r| r == **target))
    {
        if let Some(base) = optional_git(dir, &["merge-base", &head, target])? {
            if base != head {
                include(&base)?;
            }
        }
    }
    Ok(branch.unwrap_or(head))
}

fn storage(err: std::io::Error) -> Error {
    Error::Local(format!(
        "Cannot read or save the list of frozen contracts. {err}"
    ))
}

pub(crate) struct Baseline {
    folder: Option<PathBuf>,
}

impl Baseline {
    pub(crate) fn check(dir: &Path, tenant: &str, place: &Place) -> Result<Self> {
        let mut required = BTreeSet::new();
        let branch = tracked(dir, &mut required)?;
        let folder = if let Place::Local(StoreUrl::Sqlite(db)) = place {
            let root = dir.canonicalize().map_err(storage)?;
            let mut key = Sha256::new();
            key.update(root.as_os_str().as_encoded_bytes());
            key.update([0]);
            key.update(tenant);
            key.update([0]);
            key.update(branch);
            let mut path = crate::tools::absolute(db)
                .map_err(storage)?
                .into_os_string();
            path.push(".projects");
            let folder = PathBuf::from(path).join(hex::encode(key.finalize()));
            match fs::read_dir(&folder) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry.map_err(storage)?;
                        if !entry.file_type().map_err(storage)?.is_file() {
                            return Err(Error::Local(
                                "Invalid entry in the list of frozen contracts.".into(),
                            ));
                        }
                        let name = fs::read_to_string(entry.path()).map_err(storage)?;
                        if !contract::is_contract_path(&format!("{}/{name}", contract::ROOT))
                            || Path::new(&name)
                                .components()
                                .any(|c| !matches!(c, std::path::Component::Normal(_)))
                            || entry.file_name()
                                != std::ffi::OsStr::new(&hex::encode(Sha256::digest(
                                    name.as_bytes(),
                                )))
                        {
                            return Err(Error::Local(
                                "The list of frozen contracts is damaged.".into(),
                            ));
                        }
                        required.insert(name);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(storage(e)),
            }
            Some(folder)
        } else {
            None
        };
        if !required.is_empty() {
            let standing = contract::standing(dir)?;
            let root = standing.split_once('/').unwrap().0;
            for name in required {
                let path = format!("{root}/{name}");
                if !dir.join(&path).is_file() {
                    return Err(Error::Usage(format!(
                        "{path} is missing. Restore the contract before you check the project. No check ran."
                    )));
                }
            }
        }
        Ok(Self { folder })
    }

    // Record only a successful full freeze. Publish each name atomically
    // outside the work tree. Concurrent freezes cannot erase each other.
    pub(crate) fn remember(&self, projects: &[Project]) -> Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        for project in projects.iter().skip(1) {
            let name = relative(&project.file);
            let path = folder.join(hex::encode(Sha256::digest(name.as_bytes())));
            if path.is_file() {
                continue;
            }
            create_private_dir(folder).map_err(storage)?;
            let mut temp =
                tempfile::NamedTempFile::new_in(folder.parent().unwrap()).map_err(storage)?;
            temp.write_all(name.as_bytes()).map_err(storage)?;
            if let Err(e) = temp.persist_noclobber(path) {
                if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(storage(e.error));
                }
            }
        }
        Ok(())
    }
}
