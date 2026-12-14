// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The base of an A/B run: the commit a change's head is measured beside.
//!
//! With a reference, the base is the merge base of `HEAD` with it, as a
//! pull request's base branch gives. Without one, it is the newest `v*` tag
//! before `HEAD`, the previous release. A release that lacks a path the
//! gate needs (its contract, such as `perf/plan.toml`) gives way to the
//! oldest later commit on the first-parent path that carries every one,
//! the nearest point both arms can be served from. With no tag, it is the
//! first parent of `HEAD`. The rule runs `git` in the product's checkout,
//! which needs its full history. No specification governs this: our own
//! design (#657).

use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

/// The base of a run and why it is that commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// The commit, as a full object name.
    pub commit: String,
    /// Why the rule chose it.
    pub reason: String,
}

/// A base that cannot be resolved.
#[derive(Debug, Error)]
pub enum BaseError {
    /// `git` could not be started.
    #[error("cannot run git")]
    Spawn(#[source] std::io::Error),
    /// A `git` command failed.
    #[error("git {command} exited with {status}: {stderr}")]
    Git {
        /// The arguments.
        command: String,
        /// The exit status.
        status: std::process::ExitStatus,
        /// What it wrote to its standard error, trimmed.
        stderr: String,
    },
    /// The checkout is a shallow clone, whose missing history would move
    /// the base without a word.
    #[error(
        "the checkout is a shallow clone; fetch its full history (actions/checkout with fetch-depth: 0)"
    )]
    Shallow,
    /// No commit from the previous release up to `HEAD` carries the
    /// contract.
    #[error("no commit from {tag} up to HEAD carries {contract}")]
    NoContract {
        /// The previous release.
        tag: String,
        /// The contract paths, joined by `, `.
        contract: String,
    },
}

/// Resolves the base of `HEAD` in the checkout at `repo`.
///
/// That is the merge base with `reference` when there is one, else the
/// previous release moved to the oldest later commit carrying every path
/// of `contract`, else the first parent of `HEAD`.
///
/// A reference of all zeros, the commit before the push that created a
/// branch, counts as none.
///
/// # Errors
///
/// [`BaseError::Shallow`] for a shallow clone, [`BaseError::NoContract`]
/// when no commit from the previous release to `HEAD` carries the
/// contract, and [`BaseError::Spawn`] or [`BaseError::Git`] when `git`
/// cannot run or a command it needs fails.
pub fn resolve(
    repo: &Path,
    reference: Option<&str>,
    contract: &[PathBuf],
) -> Result<Base, BaseError> {
    if git(repo, &["rev-parse", "--is-shallow-repository"])? == "true" {
        return Err(BaseError::Shallow);
    }
    let reference = reference.filter(|name| !name.bytes().all(|b| b == b'0'));
    if let Some(reference) = reference {
        return Ok(Base {
            commit: git(repo, &["merge-base", "HEAD", reference])?,
            reason: format!("the merge base of HEAD with {reference}"),
        });
    }
    let tags = git(repo, &["tag", "--list", "v*", "--merged", "HEAD^"])?;
    if tags.is_empty() {
        return Ok(Base {
            commit: git(repo, &["rev-parse", "HEAD^1"])?,
            reason: "the first parent of HEAD".to_owned(),
        });
    }
    let tag = git(
        repo,
        &["describe", "--tags", "--abbrev=0", "--match", "v*", "HEAD^"],
    )?;
    let tagged = git(repo, &["rev-parse", &format!("{tag}^{{commit}}")])?;
    if carries(repo, &tagged, contract)? {
        return Ok(Base {
            commit: tagged,
            reason: format!("the previous release {tag}"),
        });
    }
    let range = format!("{tagged}..HEAD");
    let later = git(
        repo,
        &[
            "rev-list",
            "--reverse",
            "--first-parent",
            "--ancestry-path",
            &range,
        ],
    )?;
    let shown = contract
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    for commit in later.lines() {
        if carries(repo, commit, contract)? {
            return Ok(Base {
                commit: commit.to_owned(),
                reason: format!(
                    "the oldest commit after {tag} that carries {shown}, which {tag} lacks"
                ),
            });
        }
    }
    Err(BaseError::NoContract {
        tag,
        contract: shown,
    })
}

/// Whether `commit` holds every path of `contract`.
fn carries(repo: &Path, commit: &str, contract: &[PathBuf]) -> Result<bool, BaseError> {
    for path in contract {
        let path = path.display().to_string();
        // NOTE: git-ls-tree(1): a path pattern names the entry itself, so an empty listing is an absent path.
        if git(repo, &["ls-tree", "--name-only", commit, "--", &path])?.is_empty() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Runs `git` with `args` in `repo` and returns its standard output,
/// trimmed.
fn git(repo: &Path, args: &[&str]) -> Result<String, BaseError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(BaseError::Spawn)?;
    if !output.status.success() {
        return Err(failed(args, &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn failed(args: &[&str], output: &std::process::Output) -> BaseError {
    BaseError::Git {
        command: args.join(" "),
        status: output.status,
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}
