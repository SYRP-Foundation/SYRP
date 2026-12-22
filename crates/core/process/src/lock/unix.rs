// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Advisory `flock`s on files in a per-user folder.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use syrp_io::SpecialLocation;

use crate::error::Refusal;

/// The longest pause between two attempts.
const MAX_POLL: Duration = Duration::from_millis(10);

/// An open lock file with the lock on it.
pub(super) struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        // Closing the file is not enough: a child that is being started by another thread has a
        // copy of the descriptor until it runs its program, and would keep the lock that long.
        let _ = flock(&self.0, libc::LOCK_UN);
    }
}

/// Takes the lock called `name`, or returns `None` once `deadline` has passed.
pub(super) fn acquire(name: &str, deadline: Option<Instant>) -> Result<Option<Held>, Refusal> {
    let temp =
        syrp_io::File::special_location(SpecialLocation::TempDirectory).map_err(Refusal::new)?;
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let user = unsafe { libc::geteuid() };
    let folder = temp.full_path_name().join(format!("syrp-locks-{user}"));
    private_folder(&folder, user)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(folder.join(format!("{name}.lock")))?;
    let mut pause = Duration::from_millis(1);
    loop {
        match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(()) => return Ok(Some(Held(file))),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            return Ok(None);
        }
        std::thread::sleep(left.map_or(pause, |l| l.min(pause)));
        pause = (pause * 2).min(MAX_POLL);
    }
}

/// Makes sure that `folder` exists and that only `user` can put files in it. The temporary folder
/// may be shared, so somebody else could have made it first.
fn private_folder(folder: &Path, user: u32) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let found = folder.symlink_metadata()?;
    if found.is_dir() && found.uid() == user && found.mode() & 0o022 == 0 {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{} is not a folder that only this user can write to",
        folder.display()
    )))
}

fn flock(file: &File, operation: libc::c_int) -> io::Result<()> {
    // SAFETY: the descriptor is open for as long as `file` is borrowed, and `flock` accesses no
    // memory of ours.
    match unsafe { libc::flock(file.as_raw_fd(), operation) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn b2_lock_folder_must_be_private_to_the_user() {
        let root = std::env::temp_dir().join(format!("syrp-lock-dir-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let user = root.metadata().unwrap().uid();

        let good = root.join("good");
        private_folder(&good, user).unwrap();
        private_folder(&good, user).unwrap();
        assert_eq!(good.metadata().unwrap().mode() & 0o777, 0o700);
        assert!(private_folder(&good, user + 1).is_err());

        let link = root.join("link");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(private_folder(&link, user).is_err());

        std::fs::set_permissions(&good, PermissionsExt::from_mode(0o777)).unwrap();
        assert!(private_folder(&good, user).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
