// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a decoded key file says: [`KeyFileDetails`].

use syrp_sys::Time;

/// The details [`decode_key_file`](crate::decode_key_file) read from a key file.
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
    /// The product the file unlocks. Compare it with your own product id before unlocking.
    #[must_use]
    pub fn app_name(&self) -> &str {
        &self.app_name
    }

    /// The e-mail address of the user the file was made for.
    #[must_use]
    pub fn user_email(&self) -> &str {
        &self.user_email
    }

    /// The name of the user the file was made for.
    #[must_use]
    pub fn user_name(&self) -> &str {
        &self.user_name
    }

    /// The machine numbers as the generator was given them, in one string.
    #[must_use]
    pub fn machine_numbers(&self) -> &str {
        &self.machine_numbers
    }

    /// When the file was made, by the generating machine's clock.
    #[must_use]
    pub fn created(&self) -> Time {
        self.created
    }

    /// The time after which the file is no longer active, if it expires.
    #[must_use]
    pub fn expiry(&self) -> Option<Time> {
        self.expiry
    }
}
