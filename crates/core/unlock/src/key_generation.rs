// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Making key files with the private key, as JUCE's `KeyGeneration` does.
//!
//! # Layout
//! JUCE's documentation says only that the text holds "an RSA-encoded block, followed by some
//! human-readable details". Everything below was observed in the output of JUCE 9.0.4
//! (SYRP issue 275; the inputs are `parity/scenarios/unlock/key_file/generate.json`, whose
//! step names are given in brackets). The readable lines in fact come first.
//!
//! ```text
//! Keyfile for MyGreatApp
//! User: Joe Bloggs
//! Email: joe@example.com
//! Machine numbers: 1234abcd,95432ff
//! Created: 22 Dec 2026 12:10:08pm
//! Expires: 1 Jan 2100 12:00:00am
//!
//! #3dbe8a4ca3db939c7c194d093edcfc227fc1cb29271b5269540e99500f8d9f604b4d8
//! 6c7cc908b06547...
//! ```
//!
//! - Every line, the last included, ends in CR LF. Line breaks inside a detail are copied
//!   unchanged (`line_breaks`).
//! - The `User:` line is left out when the name is empty (`all_empty`), and `Expires:` when the
//!   file does not expire (`plain`). The dates are in the generating machine's time zone.
//! - The block is `#` and a number in lower-case hexadecimal, broken so that each line holds 70
//!   characters, the `#` included.
//! - The number is the private key applied ([`RsaKey::apply_to_value`]) to the details' UTF-8
//!   bytes, read as an integer with the lowest byte first.
//! - The details are one line of XML, with every character outside ASCII and every control
//!   character as a decimal reference (`non_ascii`, `line_breaks`):
//!   `<?xml version="1.0" encoding="UTF-8"?> <key user="..." email="..." mach="..." app="..." date="..."/>`.
//! - `date` is the creation time in milliseconds since 1970, in lower-case hexadecimal.
//! - In an expiring file `expiring_mach` takes the place of `mach`, and `expiryTime` follows
//!   `date` in the same form (`expires_2100`). Times before 1970 are written in two's
//!   complement with 16 digits (`expiry_before_1970`).
//! - A key that is not valid gives the block `#0` (`invalid_key`).

use std::fmt::Write as _;

use syrp_crypto::RsaKey;
use syrp_maths::BigInteger;
use syrp_sys::{DateTime, Time};

/// Characters per line of the encoded block, the `#` included.
const BLOCK_WIDTH: usize = 70;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Makes a key file that unlocks `app_name` on the machines in `machine_numbers`, for good.
///
/// Send the text to the user; the product reads it with [`decode_key_file`] and the public half
/// of `private_key`. `machine_numbers` holds one or more machine numbers separated by commas.
/// The [module documentation](self) gives the layout. The encoded block leaves out NUL characters,
/// because XML cannot hold them. Give a user name and an e-mail address: JUCE 9.0.4 was observed
/// to refuse files in which either is empty.
///
/// The result only unlocks something if `private_key` is [valid](RsaKey::is_valid): as in JUCE,
/// there is no error, and the block of the file is then `#0`.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_unlock::{decode_key_file, key_generation::generate_key_file};
/// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let text = generate_key_file("MyApp", "joe@example.com", "Joe", "1234abcd", &private);
/// assert!(text.starts_with("Keyfile for MyApp\r\nUser: Joe\r\n"));
/// assert_eq!(decode_key_file(&text, &public)?.user_name(), "Joe");
/// # Ok::<(), syrp_unlock::UnlockError>(())
/// ```
///
/// [`decode_key_file`]: crate::decode_key_file
#[doc(alias = "generateKeyFile")]
#[must_use]
pub fn generate_key_file(
    app_name: &str,
    user_email: &str,
    user_name: &str,
    machine_numbers: &str,
    private_key: &RsaKey,
) -> String {
    generate_key_file_at(
        app_name,
        user_email,
        user_name,
        machine_numbers,
        private_key,
        Time::now(),
    )
}

/// [`generate_key_file`] with the creation time given instead of read from the clock.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_sys::Time;
/// use syrp_unlock::{decode_key_file, key_generation::generate_key_file_at};
/// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let now = Time::from_millis(1_700_000_000_000);
/// let text = generate_key_file_at("MyApp", "joe@example.com", "Joe", "1234abcd", &private, now);
/// assert_eq!(decode_key_file(&text, &public)?.created(), now);
/// # Ok::<(), syrp_unlock::UnlockError>(())
/// ```
#[must_use]
pub fn generate_key_file_at(
    app_name: &str,
    user_email: &str,
    user_name: &str,
    machine_numbers: &str,
    private_key: &RsaKey,
    now: Time,
) -> String {
    Details {
        app_name,
        user_email,
        user_name,
        machine_numbers,
        created: now,
        expiry: None,
    }
    .key_file(private_key)
}

/// Makes a key file like [`generate_key_file`]'s that is no longer active after `expiry`.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_sys::{RelativeTime, Time};
/// use syrp_unlock::{decode_key_file, key_generation::generate_expiring_key_file};
/// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let expiry = Time::now() + RelativeTime::days(30.0);
/// let text =
///     generate_expiring_key_file("MyApp", "joe@example.com", "Joe", "1234abcd", expiry, &private);
/// assert_eq!(decode_key_file(&text, &public)?.expiry(), Some(expiry));
/// # Ok::<(), syrp_unlock::UnlockError>(())
/// ```
#[doc(alias = "generateExpiringKeyFile")]
#[must_use]
pub fn generate_expiring_key_file(
    app_name: &str,
    user_email: &str,
    user_name: &str,
    machine_numbers: &str,
    expiry: Time,
    private_key: &RsaKey,
) -> String {
    generate_expiring_key_file_at(
        app_name,
        user_email,
        user_name,
        machine_numbers,
        expiry,
        private_key,
        Time::now(),
    )
}

/// [`generate_expiring_key_file`] with the creation time given instead of read from the clock.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_sys::Time;
/// use syrp_unlock::key_generation::generate_expiring_key_file_at;
/// let (_, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let (now, expiry) = (Time::from_millis(0), Time::from_millis(86_400_000));
/// let make = || generate_expiring_key_file_at("A", "e", "u", "12ab", expiry, &private, now);
/// assert_eq!(make(), make());
/// ```
#[must_use]
pub fn generate_expiring_key_file_at(
    app_name: &str,
    user_email: &str,
    user_name: &str,
    machine_numbers: &str,
    expiry: Time,
    private_key: &RsaKey,
    now: Time,
) -> String {
    Details {
        app_name,
        user_email,
        user_name,
        machine_numbers,
        created: now,
        expiry: Some(expiry),
    }
    .key_file(private_key)
}

/// The inputs of one key file.
struct Details<'a> {
    app_name: &'a str,
    user_email: &'a str,
    user_name: &'a str,
    machine_numbers: &'a str,
    created: Time,
    expiry: Option<Time>,
}

impl Details<'_> {
    /// The XML that the block encodes.
    fn xml(&self) -> String {
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?> <key");
        let machines = if self.expiry.is_some() {
            "expiring_mach"
        } else {
            "mach"
        };
        for (name, value) in [
            ("user", self.user_name),
            ("email", self.user_email),
            (machines, self.machine_numbers),
            ("app", self.app_name),
        ] {
            let _ = write!(xml, " {name}=\"");
            push_escaped(&mut xml, value);
            xml.push('"');
        }
        let _ = write!(xml, " date=\"{:x}\"", self.created.to_millis());
        if let Some(expiry) = self.expiry {
            let _ = write!(xml, " expiryTime=\"{:x}\"", expiry.to_millis());
        }
        xml.push_str("/>");
        xml
    }

    fn key_file(&self, private_key: &RsaKey) -> String {
        let mut text = format!("Keyfile for {}\r\n", self.app_name);
        if !self.user_name.is_empty() {
            let _ = write!(text, "User: {}\r\n", self.user_name);
        }
        let _ = write!(
            text,
            "Email: {}\r\nMachine numbers: {}\r\nCreated: {}\r\n",
            self.user_email,
            self.machine_numbers,
            readable(self.created.local())
        );
        if let Some(expiry) = self.expiry {
            let _ = write!(text, "Expires: {}\r\n", readable(expiry.local()));
        }
        text.push_str("\r\n");

        let mut number = BigInteger::from_le_bytes(self.xml().as_bytes());
        if private_key.apply_to_value(&mut number).is_err() {
            number = BigInteger::default();
        }
        for (i, digit) in format!("#{number:x}").chars().enumerate() {
            if i > 0 && i % BLOCK_WIDTH == 0 {
                text.push_str("\r\n");
            }
            text.push(digit);
        }
        text.push_str("\r\n");
        text
    }
}

/// Appends `value` as XML attribute text in pure ASCII.
fn push_escaped(xml: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '\0' => {}
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            ' '..='~' => xml.push(c),
            _ => {
                let _ = write!(xml, "&#{};", u32::from(c));
            }
        }
    }
}

/// A date as the readable lines show it: `9 Sep 2001 1:46:40am`.
fn readable(d: DateTime) -> String {
    format!(
        "{} {} {} {}:{:02}:{:02}{}",
        d.day_of_month(),
        MONTHS[d.month() as usize],
        d.year(),
        (d.hours() + 11) % 12 + 1,
        d.minutes(),
        d.seconds(),
        if d.hours() < 12 { "am" } else { "pm" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dates of the observed files, which were made in UTC.
    #[test]
    fn b1_readable_dates_match_observed_juce_output() {
        for (millis, text) in [
            (0x1a2_9da8_b166, "22 Dec 2026 12:10:08pm"),
            (4_102_444_800_000, "1 Jan 2100 12:00:00am"),
            (1_000_000_000_000, "9 Sep 2001 1:46:40am"),
            (0, "1 Jan 1970 12:00:00am"),
        ] {
            assert_eq!(readable(Time::from_millis(millis).utc()), text);
        }
    }
}
