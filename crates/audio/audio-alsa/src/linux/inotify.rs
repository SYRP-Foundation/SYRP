// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! An inotify watch on the sound device directory (`/dev/snd`).

use std::ffi::{CString, c_int};
use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::pcm::Errno;
use crate::watch::CardWatch;

/// Bytes of `struct inotify_event` before the name: wd, mask, cookie and the name's length.
const HEADER: usize = 16;

fn errno(e: &io::Error) -> Errno {
    Errno(e.raw_os_error().map_or(Errno::INVAL.0, |code| -code))
}

/// Watches `<dev>/snd`. That directory does not exist until the first card appears, so `dev`
/// is watched too, for `snd` only.
pub(crate) struct DirWatch {
    file: File,
    snd: PathBuf,
    parent: c_int,
}

impl DirWatch {
    pub fn new(dev: &Path) -> Result<Self, Errno> {
        // SAFETY: no pointers are passed.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(errno(&io::Error::last_os_error()));
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        let file = unsafe { File::from_raw_fd(fd) };
        let mut watch = DirWatch {
            file,
            snd: dev.join("snd"),
            parent: -1,
        };
        watch.parent = watch.add(dev, libc::IN_CREATE | libc::IN_MOVED_TO)?;
        watch.add_snd();
        Ok(watch)
    }

    fn add(&self, path: &Path, mask: u32) -> Result<c_int, Errno> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| Errno::INVAL)?;
        // SAFETY: the descriptor is open and `path` is NUL-terminated and outlives the call.
        let id = unsafe { libc::inotify_add_watch(self.file.as_raw_fd(), path.as_ptr(), mask) };
        if id < 0 {
            return Err(errno(&io::Error::last_os_error()));
        }
        Ok(id)
    }

    /// Watches the sound directory if it exists. Attribute changes count, because a device
    /// file becomes usable only when udev has set its permissions.
    fn add_snd(&self) {
        let _ = self.add(
            &self.snd,
            libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB,
        );
    }

    /// Reads the queued events and says whether any concerns the sound directory.
    fn read_events(&mut self) -> Result<bool, Errno> {
        let mut buf = [0_u8; 4096];
        let mut relevant = false;
        loop {
            let len = match self.file.read(&mut buf) {
                Ok(0) => return Ok(relevant),
                Ok(len) => len,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(relevant),
                Err(e) => return Err(errno(&e)),
            };
            let mut rest = &buf[..len];
            while let Some((header, tail)) = rest.split_first_chunk::<HEADER>() {
                let word = |at: usize| {
                    let bytes = [header[at], header[at + 1], header[at + 2], header[at + 3]];
                    u32::from_ne_bytes(bytes)
                };
                let (name, next) = tail.split_at((word(12) as usize).min(tail.len()));
                rest = next;
                let name = name.split(|b| *b == 0).next().unwrap_or_default();
                if word(0).cast_signed() != self.parent {
                    relevant = true;
                } else if name == b"snd" {
                    self.add_snd();
                    relevant = true;
                }
                // A full queue lost events, so anything may have happened.
                relevant |= word(4) & libc::IN_Q_OVERFLOW != 0;
            }
        }
    }
}

impl CardWatch for DirWatch {
    fn wait(&mut self, timeout: Duration) -> Result<bool, Errno> {
        let mut poll = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: `poll` is one valid `pollfd` that outlives the call.
        match unsafe { libc::poll(&mut poll, 1, ms) } {
            0 => Ok(false),
            n if n < 0 => Err(errno(&io::Error::last_os_error())),
            _ => self.read_events(),
        }
    }
}
