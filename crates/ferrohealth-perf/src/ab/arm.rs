// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The instances of one arm, from what names them: the flags of `ab`, or
//! the values file an arm command of `gate` writes.

use std::path::{Path, PathBuf};

use ferrohealth_secret::secret_url::SecretUrl;
use thiserror::Error;

use crate::ab::Server;
use crate::ab::instances::Instances;
use crate::process::{ProcessError, Target, container_cgroup};

/// What names the instances of one arm, each list in instance order.
#[derive(Debug, Default)]
pub struct ArmFlags {
    /// The base URL of each instance.
    pub urls: Vec<String>,
    /// The process id of each instance.
    pub pids: Vec<u32>,
    /// The cgroup v2 directory of each instance, in place of the pids.
    pub cgroups: Vec<PathBuf>,
    /// The container id of each instance, in place of the pids.
    pub containers: Vec<String>,
    /// The database of each instance, or none.
    pub databases: Vec<SecretUrl>,
    /// The MLLP listener of each instance, `host:port`, or none.
    pub mllp: Vec<String>,
}

/// Flags that name no arm.
#[derive(Debug, Error)]
pub enum ArmError {
    /// A list names another count of instances than the URLs.
    #[error("the {arm} names {count} instance(s) by its url but {given} by its {what}")]
    Count {
        /// The arm.
        arm: String,
        /// What the list holds, as its flag names it after `--<arm>-`.
        what: &'static str,
        /// The instances the URLs name.
        count: usize,
        /// The entries of the list.
        given: usize,
    },
    /// No URL is given.
    #[error("the {0} names no instance")]
    Empty(String),
    /// A container's cgroup cannot be found.
    #[error("the {arm}'s container cannot be found")]
    Container {
        /// The arm.
        arm: String,
        /// The cause.
        #[source]
        source: ProcessError,
    },
}

/// The instances of the arm `arm`: one per URL, each with the process,
/// cgroup or container in the same place, and a database and an MLLP
/// listener when every instance has one.
///
/// # Errors
///
/// [`ArmError::Count`] when a list does not name one entry per URL (the
/// databases and MLLP listeners may also name none), [`ArmError::Empty`]
/// for no URL, and [`ArmError::Container`] for a container whose cgroup is
/// not under `cgroup_root`.
pub fn servers(
    arm: &str,
    flags: ArmFlags,
    cgroup_root: &Path,
) -> Result<Instances<Server>, ArmError> {
    let count = flags.urls.len();
    let each = |given: usize, what: &'static str, optional: bool| {
        if given == count || (optional && given == 0) {
            Ok(())
        } else {
            Err(ArmError::Count {
                arm: arm.to_owned(),
                what,
                count,
                given,
            })
        }
    };
    let targets: Vec<Target> = if !flags.pids.is_empty() {
        each(flags.pids.len(), "pid", false)?;
        flags.pids.into_iter().map(Target::Pid).collect()
    } else if !flags.cgroups.is_empty() {
        each(flags.cgroups.len(), "cgroup", false)?;
        flags.cgroups.into_iter().map(Target::Cgroup).collect()
    } else {
        each(flags.containers.len(), "container", false)?;
        flags
            .containers
            .iter()
            .map(|id| {
                container_cgroup(cgroup_root, id)
                    .map(Target::Cgroup)
                    .map_err(|source| ArmError::Container {
                        arm: arm.to_owned(),
                        source,
                    })
            })
            .collect::<Result<_, _>>()?
    };
    each(flags.databases.len(), "database-url", true)?;
    each(flags.mllp.len(), "mllp-address", true)?;
    let mut databases = flags.databases.into_iter();
    let mut mllp = flags.mllp.into_iter();
    let built = flags
        .urls
        .into_iter()
        .zip(targets)
        .map(|(url, target)| Server {
            target,
            url: SecretUrl::new(url),
            database_url: databases.next(),
            mllp_address: mllp.next(),
        })
        .collect();
    Instances::from_vec(built).ok_or_else(|| ArmError::Empty(arm.to_owned()))
}
