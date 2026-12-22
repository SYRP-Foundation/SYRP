//! [`PropertiesFile`]: a [`PropertySet`] kept in a file.

use std::cell::RefCell;
use std::fmt;
use std::fs;
use std::io;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use syrp_events::{Broadcaster, Subscription, call_after_delay};
use syrp_io::{File, IoError, TemporaryFile, TemporaryFileOptions};
use syrp_loop_api::{MessageLoop, MessageThread, TimerGuard};

use crate::properties_format::{MAX_BYTES, decode, encode};
use crate::property_set::Pairs;
use crate::{PropertiesFileOptions, PropertySet, StateError, StateErrorKind, StreamError};

/// The part any thread may reach through the property set's change hook.
struct Shared {
    file: File,
    options: PropertiesFileOptions,
    properties: Arc<PropertySet>,
    valid: AtomicBool,
    needs_saving: AtomicBool,
    /// Held while the file is read or written. No user code runs under it.
    file_access: Mutex<()>,
    changed: Broadcaster<()>,
}

impl Shared {
    fn access(&self) -> MutexGuard<'_, ()> {
        (self.file_access.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    fn on_change(&self) {
        self.needs_saving.store(true, Ordering::SeqCst);
        self.changed.send(());
        if self.options.milliseconds_before_saving() == 0 {
            // The set stays marked as needing a save if this fails.
            let _ = self.save_if_needed();
        }
    }

    fn save_if_needed(&self) -> Result<(), StreamError> {
        let _access = self.access();
        if self.needs_saving.load(Ordering::SeqCst) {
            self.write()?;
        }
        Ok(())
    }

    /// Call with `file_access` held.
    fn write(&self) -> Result<(), StreamError> {
        // Cleared before the values are copied, so a change made meanwhile marks it again.
        self.needs_saving.store(false, Ordering::SeqCst);
        let result = self.write_file();
        if result.is_err() {
            self.needs_saving.store(true, Ordering::SeqCst);
        }
        result
    }

    fn write_file(&self) -> Result<(), StreamError> {
        if self.options.do_not_save() {
            return Ok(());
        }
        let bytes = encode(
            &self.properties.all_properties(),
            self.options.storage_format(),
        )?;
        let target = resolve_links(&self.file)?;
        target.parent_directory().create_directory()?;
        let _lock = match self.options.process_lock() {
            true => Some(lock(&target).map_err(IoError::from)?),
            false => None,
        };
        if !target.has_write_access()? {
            return Err(IoError::from(io::Error::from(io::ErrorKind::PermissionDenied)).into());
        }
        let next = TemporaryFile::for_target(&target, TemporaryFileOptions::default())?;
        next.file().append_data(&bytes)?;
        prepare(next.file(), &target).map_err(IoError::from)?;
        next.overwrite_target_file_with_temporary()?;
        Ok(())
    }

    /// The stored values, none if there is no file. Call with `file_access` held.
    fn read_file(&self) -> Result<Pairs, StreamError> {
        let target = resolve_links(&self.file)?;
        if !target.exists()? {
            return Ok(Pairs::new());
        }
        let _lock = match self.options.process_lock() {
            true => match lock(&target) {
                Ok(lock) => Some(lock),
                // A user who may not write beside a shared file can still read it. The file is
                // only ever replaced whole, so this sees one complete version.
                Err(e) if cannot_write(&e) => None,
                Err(e) => return Err(IoError::from(e).into()),
            },
            false => None,
        };
        if target.size()? > MAX_BYTES as u64 {
            return Err(StateError::new(StateErrorKind::ReadLimitExceeded).into());
        }
        Ok(decode(&target.load_file_as_data()?)?)
    }
}

/// Follows links to the file itself, so that a save does not replace a link.
fn resolve_links(file: &File) -> Result<File, IoError> {
    let mut file = file.clone();
    for _ in 0..40 {
        if !file.is_symbolic_link()? {
            return Ok(file);
        }
        file = file.linked_target()?;
    }
    Err(io::Error::other("too many symbolic links").into())
}

/// Locks `<file>.lock` until the result is dropped. The lock file stays, because deleting it
/// could let two processes lock different files.
fn lock(target: &File) -> io::Result<fs::File> {
    let mut name = target.file_name().to_owned();
    name.push(".lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(target.sibling_file(name))?;
    file.lock()?;
    Ok(file)
}

fn cannot_write(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

/// Gives the new file the permissions of the one it replaces, and puts it on the disk.
fn prepare(next: &File, target: &File) -> io::Result<()> {
    let file = fs::OpenOptions::new().write(true).open(next)?;
    #[cfg(unix)]
    match fs::metadata(target) {
        Ok(old) => file.set_permissions(old.permissions())?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    #[cfg(not(unix))]
    let _ = target;
    file.sync_all()
}

/// Restarts the delay before the file is saved. Lives on the message thread.
struct AutoSave {
    message_loop: Rc<dyn MessageLoop>,
    shared: Arc<Shared>,
    delay: Duration,
    pending: RefCell<Option<TimerGuard>>,
}

impl AutoSave {
    fn restart(this: &Weak<Self>, mt: &MessageThread<'_>) {
        let Some(this) = this.upgrade() else { return };
        let shared = Arc::downgrade(&this.shared);
        let timer = call_after_delay(&*this.message_loop, mt, this.delay, move |_mt| {
            if let Some(shared) = shared.upgrade() {
                // The set stays marked as needing a save if this fails.
                let _ = shared.save_if_needed();
            }
        });
        let old = this.pending.replace(Some(timer));
        drop(old);
    }
}

/// A [`PropertySet`] that is loaded from a file and saved to it, such as an application's
/// settings.
///
/// Read and change the values through [`properties`](Self::properties), from any thread. Each
/// change marks the file as needing a save and sends on
/// [`change_broadcaster`](Self::change_broadcaster). The file is then saved by the rule of
/// [`PropertiesFileOptions::with_milliseconds_before_saving`]:
///
/// - more than zero: on the message loop, that long after the last change was delivered there;
/// - zero: before the change returns, on the thread that made it;
/// - negative: only when asked.
///
/// A save that fails by itself is not repeated until the next change, but the file stays marked,
/// and [`save_if_needed`](Self::save_if_needed) reports the error. Dropping the value saves any
/// unsaved changes and ignores a failure, so call `save_if_needed` first if you need to know.
///
/// # Safety of the file
/// A save writes a temporary file and then renames it over the old one, so a reader, or a crash,
/// sees either the old values or the new ones. Missing folders are created. A symbolic link is
/// followed, and on Linux and macOS the file keeps its permissions. (All of this is Syrp's
/// choice.)
///
/// Several processes that share a file should use
/// [`with_process_lock`](PropertiesFileOptions::with_process_lock). Each save still writes the
/// whole set, so the last one wins; [`reload`](Self::reload) picks up what others saved.
///
/// # Layouts
/// These three are Syrp's own; JUCE's are in the `juce_compat` module's documentation. A file is recognised by its first bytes, so one stored in another
/// [`StorageFormat`](crate::StorageFormat) than the options name is read, and changes format at
/// the next save. Files are read up to 256 MiB, compressed or not.
///
/// - `Xml`: the [layout of `PropertySet`](PropertySet#xml-layout) with the root tag `properties`.
/// - `Binary`: the table below. A *count* is an unsigned LEB128 number in its shortest form and a
///   *blob* is a count followed by that many bytes of UTF-8.
/// - `CompressedBinary`: `Binary` in one gzip stream.
///
/// | Part | Contents |
/// |---|---|
/// | magic | the 8 bytes `SyrpProp` |
/// | version | `u16`, little-endian, 1 |
/// | properties | a count, then for each a key blob and a value blob, in order |
///
/// ```
/// use std::rc::Rc;
/// use syrp_loop_api::ManualLoop;
/// use syrp_state::{PropertiesFile, PropertiesFileOptions};
/// # let dir = syrp_io::TemporaryFile::new("", Default::default())?;
/// # let options = PropertiesFileOptions::new("My Synth").with_base_directory(dir.file().clone());
/// // let options = PropertiesFileOptions::new("My Synth").with_folder_name("My Company");
/// let lp = Rc::new(ManualLoop::new()); // An application passes its `EventLoop`.
/// let settings = lp.with_token(|mt| PropertiesFile::new(options.clone(), lp.clone(), mt))?;
/// settings.properties().set_value("gain", 0.5);
/// settings.save_if_needed()?;
///
/// let again = lp.with_token(|mt| PropertiesFile::new(options, lp.clone(), mt))?;
/// assert_eq!(again.properties().double_value("gain", 1.0), 0.5);
/// # dir.file().delete_recursively(false)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "juce::PropertiesFile")]
pub struct PropertiesFile {
    shared: Arc<Shared>,
    // Dropped after `drop` has saved.
    _auto_save: Option<(Subscription, Rc<AutoSave>)>,
}

impl PropertiesFile {
    /// Opens the file that [`PropertiesFileOptions::default_file`] gives. See
    /// [`with_file`](Self::with_file) and the example on [`PropertiesFile`].
    ///
    /// # Errors
    /// Those of [`PropertiesFileOptions::default_file`]. A file that cannot be read is not an
    /// error; see [`is_valid_file`](Self::is_valid_file).
    pub fn new(
        options: PropertiesFileOptions,
        message_loop: Rc<dyn MessageLoop>,
        mt: &MessageThread<'_>,
    ) -> Result<Self, StateError> {
        let file = options.default_file()?;
        Ok(Self::with_file(file, options, message_loop, mt))
    }

    /// Opens `file`, in place of the default one. A missing file gives an empty set. So does one
    /// that cannot be read, and then [`is_valid_file`](Self::is_valid_file) is `false`.
    ///
    /// `message_loop` runs the delayed saves and delivers the change messages, and `mt` is its
    /// message thread.
    ///
    /// ```
    /// use std::rc::Rc;
    /// use syrp_loop_api::ManualLoop;
    /// use syrp_state::{PropertiesFile, PropertiesFileOptions};
    /// let file = syrp_io::File::new(std::env::temp_dir())?.child_file("no such file");
    /// let lp = Rc::new(ManualLoop::new());
    /// let options = PropertiesFileOptions::new("My Synth");
    /// let set = lp.with_token(|mt| PropertiesFile::with_file(file, options, lp.clone(), mt));
    /// assert!(set.is_valid_file() && set.properties().all_properties().is_empty());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[must_use]
    pub fn with_file(
        file: File,
        options: PropertiesFileOptions,
        message_loop: Rc<dyn MessageLoop>,
        mt: &MessageThread<'_>,
    ) -> Self {
        let delay = options.milliseconds_before_saving();
        let shared = Arc::new(Shared {
            file,
            properties: Arc::new(PropertySet::new(options.ignore_case_of_key_names())),
            options,
            valid: AtomicBool::new(true),
            needs_saving: AtomicBool::new(false),
            file_access: Mutex::new(()),
            changed: Broadcaster::new(message_loop.task_sender()),
        });
        match shared.read_file() {
            Ok(pairs) => drop(shared.properties.replace_quietly(pairs)),
            Err(_) => shared.valid.store(false, Ordering::SeqCst),
        }
        let hook = Arc::downgrade(&shared);
        shared.properties.set_change_hook(move || {
            if let Some(shared) = hook.upgrade() {
                shared.on_change();
            }
        });
        let auto_save = u64::try_from(delay).ok().filter(|ms| *ms > 0).map(|ms| {
            let auto_save = Rc::new(AutoSave {
                message_loop,
                shared: shared.clone(),
                delay: Duration::from_millis(ms),
                pending: RefCell::new(None),
            });
            let weak = Rc::downgrade(&auto_save);
            let restart = move |mt: &MessageThread<'_>, (): &()| AutoSave::restart(&weak, mt);
            (shared.changed.subscribe(mt, restart), auto_save)
        });
        Self {
            shared,
            _auto_save: auto_save,
        }
    }

    /// The values. The set can be shared with other threads, and used as a fallback for another.
    /// Once this file is dropped, changes to the set are no longer saved.
    ///
    /// ```
    /// fn voices(settings: &syrp_state::PropertiesFile) -> i32 {
    ///     settings.properties().int_value("voices", 8)
    /// }
    /// ```
    #[must_use]
    pub fn properties(&self) -> &Arc<PropertySet> {
        &self.shared.properties
    }

    /// Where the values are stored.
    ///
    /// ```
    /// fn show(settings: &syrp_state::PropertiesFile) {
    ///     println!("{}", settings.file().full_path_name().display());
    /// }
    /// ```
    #[doc(alias = "getFile")]
    #[must_use]
    pub fn file(&self) -> &File {
        &self.shared.file
    }

    /// The options this file was opened with.
    ///
    /// ```
    /// fn read_only(settings: &syrp_state::PropertiesFile) -> bool {
    ///     settings.options().do_not_save()
    /// }
    /// ```
    #[must_use]
    pub fn options(&self) -> &PropertiesFileOptions {
        &self.shared.options
    }

    /// Whether the last load, by opening the file or by [`reload`](Self::reload), found a valid
    /// file or none. It is `false` if the file was corrupt or could not be read. Saving then
    /// replaces that file.
    ///
    /// ```
    /// fn warn(settings: &syrp_state::PropertiesFile) {
    ///     if !settings.is_valid_file() {
    ///         eprintln!("The settings could not be read, so the defaults are used.");
    ///     }
    /// }
    /// ```
    #[doc(alias = "isValidFile")]
    #[must_use]
    pub fn is_valid_file(&self) -> bool {
        self.shared.valid.load(Ordering::SeqCst)
    }

    /// Sends after each change to the values, once for changes made close together. The messages
    /// arrive on the message thread.
    ///
    /// ```
    /// use syrp_events::Subscription;
    /// use syrp_loop_api::MessageThread;
    /// fn watch(settings: &syrp_state::PropertiesFile, mt: &MessageThread<'_>) -> Subscription {
    ///     settings.change_broadcaster().subscribe(mt, |_mt, ()| println!("changed"))
    /// }
    /// ```
    #[doc(alias = "addChangeListener")]
    #[must_use]
    pub fn change_broadcaster(&self) -> &Broadcaster<()> {
        &self.shared.changed
    }

    /// Whether the values have changed since they were last saved or loaded.
    ///
    /// ```
    /// fn title(settings: &syrp_state::PropertiesFile) -> &'static str {
    ///     if settings.needs_to_be_saved() { "Settings *" } else { "Settings" }
    /// }
    /// ```
    #[doc(alias = "needsToBeSaved")]
    #[must_use]
    pub fn needs_to_be_saved(&self) -> bool {
        self.shared.needs_saving.load(Ordering::SeqCst)
    }

    /// Marks the values as changed or as saved. This starts no delayed save, but a delayed save
    /// that is already waiting obeys the mark.
    ///
    /// ```
    /// fn discard_changes(settings: &syrp_state::PropertiesFile) {
    ///     settings.set_needs_to_be_saved(false);
    /// }
    /// ```
    #[doc(alias = "setNeedsToBeSaved")]
    pub fn set_needs_to_be_saved(&self, needs_to_be_saved: bool) {
        (self.shared.needs_saving).store(needs_to_be_saved, Ordering::SeqCst);
    }

    /// Saves the values if they have changed since they were last saved. See the example on
    /// [`PropertiesFile`].
    ///
    /// # Errors
    /// As [`save`](Self::save).
    #[doc(alias = "saveIfNeeded")]
    pub fn save_if_needed(&self) -> Result<(), StreamError> {
        self.shared.save_if_needed()
    }

    /// Saves the values, changed or not. With
    /// [`with_do_not_save`](PropertiesFileOptions::with_do_not_save) it writes nothing and
    /// succeeds.
    ///
    /// # Errors
    /// An `IoError` if the folder, the lock file or the file cannot be written, and
    /// `SYRP-STATE-0015` if the file would be too long to read back. The old file is kept, and the
    /// values stay marked as needing a save.
    ///
    /// ```
    /// fn save(settings: &syrp_state::PropertiesFile) {
    ///     if let Err(e) = settings.save() {
    ///         eprintln!("The settings were not saved: {e}");
    ///     }
    /// }
    /// ```
    pub fn save(&self) -> Result<(), StreamError> {
        let _access = self.shared.access();
        self.shared.write()
    }

    /// Replaces the values with those in the file, and drops unsaved changes. If that changes any
    /// value, the property set's callback runs and the change broadcaster sends.
    ///
    /// # Errors
    /// `SYRP-STATE-0023`, `SYRP-STATE-0014` or `SYRP-STATE-0015` if the file is not valid, or an
    /// `IoError` if it cannot be read. The values are then kept (Syrp's choice), and
    /// [`is_valid_file`](Self::is_valid_file) becomes `false`.
    ///
    /// ```
    /// use syrp_state::{PropertiesFile, StreamError};
    /// fn revert(settings: &PropertiesFile) -> Result<(), StreamError> {
    ///     settings.reload()
    /// }
    /// ```
    pub fn reload(&self) -> Result<(), StreamError> {
        let access = self.shared.access();
        let result = self.shared.read_file();
        self.shared.valid.store(result.is_ok(), Ordering::SeqCst);
        let pairs = result?;
        // In this order, a change made meanwhile by another thread leaves the mark set.
        self.set_needs_to_be_saved(false);
        let changed = self.shared.properties.replace_quietly(pairs);
        drop(access);
        if changed {
            self.shared.changed.send(());
            self.shared.properties.run_callback();
        }
        Ok(())
    }
}

/// Saves unsaved changes and ignores a failure.
impl Drop for PropertiesFile {
    fn drop(&mut self) {
        let _ = self.save_if_needed();
    }
}

/// Prints the file and its state, not the values, which may be private.
impl fmt::Debug for PropertiesFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PropertiesFile")
            .field("file", &self.file())
            .field("properties", self.properties())
            .field("is_valid_file", &self.is_valid_file())
            .field("needs_to_be_saved", &self.needs_to_be_saved())
            .finish_non_exhaustive()
    }
}
