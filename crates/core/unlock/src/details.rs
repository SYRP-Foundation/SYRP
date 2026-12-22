// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a decoded key file says: [`KeyFileDetails`].

use syrp_sys::Time;

/// The details [`decode_key_file`](crate::decode_key_file) read from a key file.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_sys::Time;
/// use syrp_unlock::{decode_key_file, key_generation::generate_expiring_key_file_at};
/// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let (now, expiry) = (Time::from_millis(1_000), Time::from_millis(9_000));
/// let text = generate_expiring_key_file_at(
///     "MyApp", "joe@example.com", "Joe", "12ab,34cd", expiry, &private, now,
/// );
/// let details = decode_key_file(&text, &public)?;
/// assert_eq!(details.app_name(), "MyApp");
/// assert_eq!(details.user_email(), "joe@example.com");
/// assert_eq!(details.user_name(), "Joe");
/// assert_eq!(details.machine_numbers(), "12ab,34cd");
/// assert_eq!((details.created(), details.expiry()), (now, Some(expiry)));
/// # Ok::<(), syrp_unlock::UnlockError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyFileDetails {
    pub(crate) app_name: String,
    pub(crate) user_email: String,
    pub(crate) user_name: String,
    pub(crate) machine_numbers: String,
    pub(crate) created: Time,
    pub(crate) expiry: Option<Time>,
}

impl KeyFileDetails {
    /// The product the file unlocks. Compare it with your own product id: nothing here does.
    ///
    /// ```
    /// # use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
    /// # let (public, private) = syrp_crypto::RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// # let now = syrp_sys::Time::from_millis(5);
    /// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "12ab", &private, now);
    /// assert_eq!(decode_key_file(&text, &public)?.app_name(), "MyApp");
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn app_name(&self) -> &str {
        &self.app_name
    }

    /// The e-mail address of the user the file was made for.
    ///
    /// ```
    /// # use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
    /// # let (public, private) = syrp_crypto::RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// # let now = syrp_sys::Time::from_millis(5);
    /// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "12ab", &private, now);
    /// assert_eq!(decode_key_file(&text, &public)?.user_email(), "joe@example.com");
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn user_email(&self) -> &str {
        &self.user_email
    }

    /// The name of the user the file was made for.
    ///
    /// ```
    /// # use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
    /// # let (public, private) = syrp_crypto::RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// # let now = syrp_sys::Time::from_millis(5);
    /// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "12ab", &private, now);
    /// assert_eq!(decode_key_file(&text, &public)?.user_name(), "Joe");
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn user_name(&self) -> &str {
        &self.user_name
    }

    /// The machine numbers in one string, as the generator was given them.
    ///
    /// ```
    /// # use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
    /// # let (public, private) = syrp_crypto::RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// # let now = syrp_sys::Time::from_millis(5);
    /// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "12ab", &private, now);
    /// assert_eq!(decode_key_file(&text, &public)?.machine_numbers(), "12ab");
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn machine_numbers(&self) -> &str {
        &self.machine_numbers
    }

    /// When the file was made, by the clock of the machine that made it.
    ///
    /// ```
    /// # use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
    /// # let (public, private) = syrp_crypto::RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// # let now = syrp_sys::Time::from_millis(5);
    /// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "12ab", &private, now);
    /// assert_eq!(decode_key_file(&text, &public)?.created(), now);
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn created(&self) -> Time {
        self.created
    }

    /// The time after which the file is no longer active, or `None` if it never expires.
    ///
    /// ```
    /// # use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
    /// # let (public, private) = syrp_crypto::RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// # let now = syrp_sys::Time::from_millis(5);
    /// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "12ab", &private, now);
    /// assert_eq!(decode_key_file(&text, &public)?.expiry(), None);
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn expiry(&self) -> Option<Time> {
        self.expiry
    }

    /// Whether the file unlocks a machine with any of `machine_ids` at the time `now`: one of
    /// them is in the file's list, and `now` is not after the [expiry](Self::expiry), if any.
    ///
    /// The product is not checked: compare [`app_name`](Self::app_name) yourself.
    ///
    /// JUCE's documentation asks for ids that are "short alphanumeric strings without any
    /// punctuation characters" and says that case is ignored. The rest follows JUCE 9.0.4 as
    /// observed (`parity/scenarios/unlock/key_file/`, `apply.json` and `crafted.json`): commas,
    /// semicolons and spaces separate the numbers in the file, spaces around an id do not
    /// count, an empty id matches nothing, and only the case of A to Z is ignored.
    ///
    /// JUCE itself does not compare the expiry with the clock: its `isUnlocked` stays false for
    /// every expiring file, and the application is told to check `getExpiryTime`. This method
    /// makes that check.
    ///
    /// ```
    /// use syrp_crypto::RsaKey;
    /// use syrp_sys::Time;
    /// use syrp_unlock::{decode_key_file, key_generation::generate_expiring_key_file_at};
    /// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// let at = Time::from_millis;
    /// let text = generate_expiring_key_file_at("A", "e", "u", "12ab,34cd", at(9), &private, at(1));
    /// let details = decode_key_file(&text, &public)?;
    /// let ids = ["zz".to_owned(), "34CD".to_owned()];
    /// assert!(details.unlocks(&ids, at(9)));
    /// assert!(!details.unlocks(&ids, at(10)));
    /// assert!(!details.unlocks(&["zz".to_owned()], at(9)));
    /// # Ok::<(), syrp_unlock::UnlockError>(())
    /// ```
    #[must_use]
    pub fn unlocks(&self, machine_ids: &[String], now: Time) -> bool {
        let in_date = self.expiry.is_none_or(|expiry| now <= expiry);
        let listed = |id: &String| {
            let id = id.trim();
            !id.is_empty()
                && self
                    .machine_numbers
                    .split([',', ';', ' '])
                    .any(|number| number.trim().eq_ignore_ascii_case(id))
        };
        in_date && machine_ids.iter().any(listed)
    }
}
