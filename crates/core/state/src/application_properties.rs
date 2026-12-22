//! [`ApplicationProperties`]: an application's user settings and all-users settings.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use syrp_loop_api::{MessageLoop, MessageThread};

use crate::{PropertiesFile, PropertiesFileOptions, StateError, StateErrorKind, StreamError};

#[derive(Default)]
struct Files {
    options: Option<PropertiesFileOptions>,
    user: Option<Rc<PropertiesFile>>,
    common: Option<Rc<PropertiesFile>>,
}

/// The two settings files of an application: one for the current user and one shared by all users
/// of the computer. Each is opened when it is first asked for.
///
/// The common settings are the fallback of the user settings, so a value that the user has not
/// set is looked up there.
///
/// ```
/// use std::rc::Rc;
/// use syrp_loop_api::ManualLoop;
/// use syrp_state::{ApplicationProperties, PropertiesFileOptions};
/// # let dir = syrp_io::TemporaryFile::new("", Default::default())?;
/// # let options = PropertiesFileOptions::new("My Synth")
/// #     .with_base_directory(dir.file().child_file("user"))
/// #     .with_common_base_directory(dir.file().child_file("common"));
/// // let options = PropertiesFileOptions::new("My Synth").with_folder_name("My Company");
/// let lp = Rc::new(ManualLoop::new()); // An application passes its `EventLoop`.
/// let settings = ApplicationProperties::new(lp.clone());
/// settings.set_storage_parameters(options);
///
/// lp.with_token(|mt| {
///     let common = settings.common_settings(false, mt)?;
///     common.properties().set_value("theme", "dark");
///     let user = settings.user_settings(mt)?;
///     assert_eq!(user.properties().value_or("theme", "light"), "dark");
///     Ok::<(), syrp_state::StateError>(())
/// })?;
/// settings.close_files()?;
/// # dir.file().delete_recursively(false)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "juce::ApplicationProperties")]
pub struct ApplicationProperties {
    message_loop: Rc<dyn MessageLoop>,
    files: RefCell<Files>,
}

impl ApplicationProperties {
    /// Settings with no storage parameters yet. `message_loop` runs the delayed saves. See the
    /// example on [`ApplicationProperties`].
    #[must_use]
    pub fn new(message_loop: Rc<dyn MessageLoop>) -> Self {
        Self {
            message_loop,
            files: RefCell::default(),
        }
    }

    /// Sets how the files are stored. [`PropertiesFileOptions::common_to_all_users`] is ignored,
    /// because each file sets it for itself. Files that are open keep their old options until
    /// [`close_files`](Self::close_files) (Syrp's choice). See the example on
    /// [`ApplicationProperties`].
    #[doc(alias = "setStorageParameters")]
    pub fn set_storage_parameters(&self, options: PropertiesFileOptions) {
        self.files.borrow_mut().options = Some(options);
    }

    /// The options last set.
    ///
    /// ```
    /// use std::rc::Rc;
    /// use syrp_loop_api::ManualLoop;
    /// use syrp_state::{ApplicationProperties, PropertiesFileOptions};
    /// let settings = ApplicationProperties::new(Rc::new(ManualLoop::new()));
    /// assert_eq!(settings.storage_parameters(), None);
    /// ```
    #[doc(alias = "getStorageParameters")]
    #[must_use]
    pub fn storage_parameters(&self) -> Option<PropertiesFileOptions> {
        self.files.borrow().options.clone()
    }

    fn open(&self, common: bool, mt: &MessageThread<'_>) -> Result<Rc<PropertiesFile>, StateError> {
        let options = self
            .storage_parameters()
            .ok_or(StateError::new(StateErrorKind::NoStorageParameters))?
            .with_common_to_all_users(common);
        PropertiesFile::new(options, self.message_loop.clone(), mt).map(Rc::new)
    }

    /// The current user's settings, with the common settings as their fallback. The first call
    /// opens both files.
    ///
    /// If the platform has no folder for common settings, there is no fallback (Syrp's choice).
    ///
    /// # Errors
    /// `SYRP-STATE-0027` before [`set_storage_parameters`](Self::set_storage_parameters), and
    /// those of [`PropertiesFileOptions::default_file`].
    ///
    /// ```
    /// use syrp_loop_api::MessageThread;
    /// use syrp_state::{ApplicationProperties, StateError};
    /// fn zoom(app: &ApplicationProperties, mt: &MessageThread<'_>) -> Result<f64, StateError> {
    ///     Ok(app.user_settings(mt)?.properties().double_value("zoom", 1.0))
    /// }
    /// ```
    #[doc(alias = "getUserSettings")]
    pub fn user_settings(&self, mt: &MessageThread<'_>) -> Result<Rc<PropertiesFile>, StateError> {
        if let Some(user) = &self.files.borrow().user {
            return Ok(user.clone());
        }
        let user = self.open(false, mt)?;
        if let Ok(common) = self.common_settings(false, mt) {
            (user.properties()).set_fallback(Some(common.properties().clone()));
        }
        self.files.borrow_mut().user = Some(user.clone());
        Ok(user)
    }

    /// The settings shared by all users. The first call opens the file.
    ///
    /// With `return_user_if_not_writable`, this gives the user settings instead when the common
    /// file cannot be written, for a value that should be stored for everyone if possible and
    /// for this user otherwise. Without it, changes may be impossible to save.
    ///
    /// # Errors
    /// As [`user_settings`](Self::user_settings).
    ///
    /// ```
    /// use syrp_loop_api::MessageThread;
    /// use syrp_state::{ApplicationProperties, StateError};
    /// fn store(app: &ApplicationProperties, mt: &MessageThread<'_>) -> Result<(), StateError> {
    ///     app.common_settings(true, mt)?.properties().set_value("samples", "/srv/samples");
    ///     Ok(())
    /// }
    /// ```
    #[doc(alias = "getCommonSettings")]
    pub fn common_settings(
        &self,
        return_user_if_not_writable: bool,
        mt: &MessageThread<'_>,
    ) -> Result<Rc<PropertiesFile>, StateError> {
        let open = self.files.borrow().common.clone();
        let common = match open {
            Some(common) => common,
            None => {
                let common = self.open(true, mt)?;
                self.files.borrow_mut().common = Some(common.clone());
                common
            }
        };
        if return_user_if_not_writable && !common.file().has_write_access().unwrap_or(false) {
            return self.user_settings(mt);
        }
        Ok(common)
    }

    /// Saves each open file that has unsaved changes.
    ///
    /// # Errors
    /// As [`PropertiesFile::save`]. Both files are tried; if both fail, this is the user file's
    /// error.
    ///
    /// ```
    /// use syrp_state::{ApplicationProperties, StreamError};
    /// fn on_suspend(app: &ApplicationProperties) -> Result<(), StreamError> {
    ///     app.save_if_needed()
    /// }
    /// ```
    #[doc(alias = "saveIfNeeded")]
    pub fn save_if_needed(&self) -> Result<(), StreamError> {
        let (user, common) = {
            let files = self.files.borrow();
            (files.user.clone(), files.common.clone())
        };
        save_both(user.as_deref(), common.as_deref())
    }

    /// Saves unsaved changes and closes both files. The next call that asks for one opens it
    /// again. If you still hold the `Rc` of a closed file, it stays usable but separate from the one
    /// opened next, and the two overwrite each other's saves.
    ///
    /// # Errors
    /// As [`save_if_needed`](Self::save_if_needed). The files are closed all the same, and their
    /// unsaved changes are lost.
    ///
    /// ```
    /// use syrp_state::{ApplicationProperties, StreamError};
    /// fn on_quit(app: &ApplicationProperties) -> Result<(), StreamError> {
    ///     app.close_files()
    /// }
    /// ```
    #[doc(alias = "closeFiles")]
    pub fn close_files(&self) -> Result<(), StreamError> {
        // Taken out first: dropping a file runs code that must not find the cell borrowed.
        let (user, common) = {
            let mut files = self.files.borrow_mut();
            (files.user.take(), files.common.take())
        };
        save_both(user.as_deref(), common.as_deref())
    }
}

fn save_both(
    user: Option<&PropertiesFile>,
    common: Option<&PropertiesFile>,
) -> Result<(), StreamError> {
    let user = user.map_or(Ok(()), PropertiesFile::save_if_needed);
    let common = common.map_or(Ok(()), PropertiesFile::save_if_needed);
    user.and(common)
}

/// Prints the options and which files are open.
impl fmt::Debug for ApplicationProperties {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let files = self.files.borrow();
        f.debug_struct("ApplicationProperties")
            .field("options", &files.options)
            .field("user", &files.user)
            .field("common", &files.common)
            .finish_non_exhaustive()
    }
}
