// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The base of an A/B run, resolved over a repository each test builds.

use std::path::{Path, PathBuf};
use std::process::Command;

use ferrohealth_perf::base::{BaseError, resolve};

/// Runs `git` in `repo` with signing off and a fixed identity.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "user.name=perf",
            "-c",
            "user.email=perf@example.invalid",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A commit in `repo` that writes each of `files`, returning its name.
fn commit(repo: &Path, files: &[&str], message: &str) -> String {
    for file in files {
        let path = repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, message).unwrap();
    }
    git(repo, &["add", "--all"]);
    git(repo, &["commit", "--allow-empty", "--quiet", "-m", message]);
    git(repo, &["rev-parse", "HEAD"])
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--quiet"]);
    dir
}

fn plan() -> Vec<PathBuf> {
    vec![PathBuf::from("perf/plan.toml")]
}

#[test]
fn with_no_release_the_base_is_the_first_parent() {
    let dir = repo();
    let first = commit(dir.path(), &["a"], "one");
    commit(dir.path(), &["b"], "two");
    let base = resolve(dir.path(), None, &plan()).unwrap();
    assert_eq!(first, base.commit);
    assert_eq!("the first parent of HEAD", base.reason);
    let zeros = "0000000000000000000000000000000000000000";
    assert_eq!(
        first,
        resolve(dir.path(), Some(zeros), &[]).unwrap().commit,
        "the all-zeros ref of a new branch counts as none"
    );
}

#[test]
fn a_release_that_carries_the_contract_is_the_base() {
    let dir = repo();
    let released = commit(dir.path(), &["perf/plan.toml"], "one");
    git(dir.path(), &["tag", "v1.0.0"]);
    commit(dir.path(), &["b"], "two");
    commit(dir.path(), &["c"], "three");
    let base = resolve(dir.path(), None, &plan()).unwrap();
    assert_eq!(released, base.commit);
    assert_eq!("the previous release v1.0.0", base.reason);
}

#[test]
fn a_release_without_the_contract_gives_way_to_the_oldest_commit_with_it() {
    let dir = repo();
    commit(dir.path(), &["a"], "one");
    git(dir.path(), &["tag", "v1.0.0"]);
    commit(dir.path(), &["b"], "two");
    let gated = commit(dir.path(), &["perf/plan.toml"], "three");
    commit(dir.path(), &["c"], "four");
    let base = resolve(dir.path(), None, &plan()).unwrap();
    assert_eq!(gated, base.commit);
    assert!(base.reason.contains("v1.0.0 lacks"), "{}", base.reason);
}

#[test]
fn no_commit_with_the_contract_after_the_release_is_refused() {
    let dir = repo();
    commit(dir.path(), &["a"], "one");
    git(dir.path(), &["tag", "v1.0.0"]);
    commit(dir.path(), &["b"], "two");
    assert!(matches!(
        resolve(dir.path(), None, &plan()),
        Err(BaseError::NoContract { tag, .. }) if tag == "v1.0.0"
    ));
}

#[test]
fn a_reference_gives_its_merge_base() {
    let dir = repo();
    let fork = commit(dir.path(), &["a"], "one");
    git(dir.path(), &["branch", "trunk"]);
    commit(dir.path(), &["b"], "two");
    git(dir.path(), &["tag", "v1.0.0"]);
    let base = resolve(dir.path(), Some("trunk"), &plan()).unwrap();
    assert_eq!(fork, base.commit);
    assert_eq!("the merge base of HEAD with trunk", base.reason);
    assert!(matches!(
        resolve(dir.path(), Some("no-such-ref"), &[]),
        Err(BaseError::Git { .. })
    ));
}

#[test]
fn a_shallow_clone_is_refused() {
    let dir = repo();
    commit(dir.path(), &["a"], "one");
    commit(dir.path(), &["b"], "two");
    let clone = tempfile::tempdir().unwrap();
    let source = format!("file://{}", dir.path().display());
    let target = clone.path().join("shallow");
    git(
        clone.path(),
        &[
            "clone",
            "--quiet",
            "--depth",
            "1",
            &source,
            target.to_str().unwrap(),
        ],
    );
    assert!(matches!(
        resolve(&target, None, &[]),
        Err(BaseError::Shallow)
    ));
}
