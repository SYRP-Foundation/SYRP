// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`OscAddress`], [`OscAddressPattern`] and the OSC 1.0 pattern matching.

use std::fmt;
use std::str::FromStr;

use crate::OscError;

const WILDCARDS: &[u8] = b"?*[]{}";

/// A concrete OSC address such as `/mixer/1/gain` (JUCE's `OSCAddress`).
///
/// It starts with `/` and holds printable ASCII other than space and `# * , ? [ ] { }`.
/// Trailing slashes are removed, as the `OSCAddress` documentation describes; `/` alone is
/// kept. Empty parts inside the address (`//`) are accepted literally (Syrp's choice).
///
/// ```
/// use syrp_osc::OscAddress;
/// let a = OscAddress::new("/mixer/gain/")?;
/// assert_eq!(a.to_string(), "/mixer/gain");
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[doc(alias = "OSCAddress")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OscAddress(String);

impl OscAddress {
    /// Checks `text` and wraps it.
    ///
    /// # Errors
    /// [`OscError::InvalidAddress`] when `text` breaks the rules above.
    ///
    /// ```
    /// assert!(syrp_osc::OscAddress::new("/a*").is_err());
    /// ```
    pub fn new(text: &str) -> Result<Self, OscError> {
        let invalid = |reason| OscError::InvalidAddress {
            input: text.to_owned(),
            reason,
        };
        check_characters(text).map_err(invalid)?;
        if text.bytes().any(|b| b == b',' || WILDCARDS.contains(&b)) {
            return Err(invalid("wildcards and commas belong to patterns"));
        }
        Ok(Self(trim(text).to_owned()))
    }

    /// The address text.
    ///
    /// ```
    /// # use syrp_osc::OscAddress;
    /// assert_eq!(OscAddress::new("/a")?.as_str(), "/a");
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An OSC address that may contain wildcards (JUCE's `OSCAddressPattern`).
///
/// The wildcards follow OSC 1.0 and never cross a `/`: `?` is any one character, `*` any
/// run of characters, `[abc]` and `[a-z]` one listed character, `[!a-z]` one unlisted
/// character, and `{foo,bar}` one of the listed strings. A `-` at the start or end of a set,
/// and a `!` that is not first, are literal. Sets cannot hold wildcards or be empty, ranges
/// cannot run backwards, and groups cannot nest (Syrp's choice where OSC 1.0 is silent).
///
/// ```
/// use syrp_osc::{OscAddress, OscAddressPattern};
/// let pattern = OscAddressPattern::new("/ch/[1-4]/{gain,pan}")?;
/// assert!(pattern.matches(&OscAddress::new("/ch/3/pan")?));
/// assert!(!pattern.matches(&OscAddress::new("/ch/5/pan")?));
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[doc(alias = "OSCAddressPattern")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OscAddressPattern(String);

impl OscAddressPattern {
    /// Checks `text` and wraps it, removing trailing slashes.
    ///
    /// # Errors
    /// [`OscError::InvalidPattern`] when `text` breaks the address or wildcard rules.
    ///
    /// ```
    /// assert!(syrp_osc::OscAddressPattern::new("/a[b").is_err());
    /// ```
    pub fn new(text: &str) -> Result<Self, OscError> {
        check_characters(text)
            .and_then(|()| check_wildcards(text.as_bytes()))
            .map_err(|reason| OscError::InvalidPattern {
                input: text.to_owned(),
                reason,
            })?;
        Ok(Self(trim(text).to_owned()))
    }

    /// The pattern text.
    ///
    /// ```
    /// # use syrp_osc::OscAddressPattern;
    /// assert_eq!(OscAddressPattern::new("/a/*")?.as_str(), "/a/*");
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether any `?`, `*`, `[...]` or `{...}` appears.
    ///
    /// ```
    /// # use syrp_osc::OscAddressPattern;
    /// assert!(OscAddressPattern::new("/a/?")?.contains_wildcards());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "containsWildcards")]
    #[must_use]
    pub fn contains_wildcards(&self) -> bool {
        self.0.bytes().any(|b| WILDCARDS.contains(&b))
    }

    /// Whether `address` has the same number of parts and each part matches.
    ///
    /// ```
    /// use syrp_osc::{OscAddress, OscAddressPattern};
    /// let p = OscAddressPattern::new("/a/*")?;
    /// assert!(p.matches(&OscAddress::new("/a/b")?));
    /// assert!(!p.matches(&OscAddress::new("/a/b/c")?));
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn matches(&self, address: &OscAddress) -> bool {
        let mut parts = address.0.split('/');
        let matched = self.0.split('/').all(|pattern| {
            parts
                .next()
                .is_some_and(|part| match_part(pattern.as_bytes(), part.as_bytes()))
        });
        matched && parts.next().is_none()
    }
}

impl From<OscAddress> for OscAddressPattern {
    fn from(address: OscAddress) -> Self {
        Self(address.0)
    }
}

impl FromStr for OscAddress {
    type Err = OscError;

    fn from_str(text: &str) -> Result<Self, OscError> {
        Self::new(text)
    }
}

impl FromStr for OscAddressPattern {
    type Err = OscError;

    fn from_str(text: &str) -> Result<Self, OscError> {
        Self::new(text)
    }
}

impl fmt::Display for OscAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for OscAddressPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The rules shared by addresses and patterns.
fn check_characters(text: &str) -> Result<(), &'static str> {
    if !text.starts_with('/') {
        return Err("it must start with `/`");
    }
    if text.bytes().any(|b| !b.is_ascii_graphic() || b == b'#') {
        return Err("only printable ASCII without space or `#` is allowed");
    }
    Ok(())
}

fn trim(text: &str) -> &str {
    match text.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

fn check_wildcards(text: &[u8]) -> Result<(), &'static str> {
    // The opening byte of the set or group we are inside, if any.
    let mut open = None;
    let mut start = 0;
    for (i, &b) in text.iter().enumerate() {
        match (open, b) {
            (None, b'[' | b'{') => (open, start) = (Some(b), i + 1),
            (None, b']' | b'}') => return Err("a closing bracket has no opening one"),
            (None, b',') => return Err("`,` is only allowed inside {}"),
            (Some(b'['), b']') => {
                check_set(&text[start..i])?;
                open = None;
            }
            (Some(b'{'), b'}') => open = None,
            (Some(_), b'/') => return Err("a set or group cannot span `/`"),
            (Some(_), b) if WILDCARDS.contains(&b) => {
                return Err("sets and groups cannot hold wildcards");
            }
            _ => {}
        }
    }
    match open {
        None => Ok(()),
        Some(_) => Err("a `[` or `{` is never closed"),
    }
}

fn check_set(body: &[u8]) -> Result<(), &'static str> {
    let body = body.strip_prefix(b"!").unwrap_or(body);
    if body.is_empty() {
        return Err("a set cannot be empty");
    }
    let mut rest = body;
    while let Some((&first, tail)) = rest.split_first() {
        rest = match tail {
            [b'-', last, ..] if *last < first => return Err("a range runs backwards"),
            [b'-', _, after @ ..] => after,
            _ => tail,
        };
    }
    Ok(())
}

fn set_contains(body: &[u8], c: u8) -> bool {
    let (negated, mut rest) = match body.strip_prefix(b"!") {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let mut found = false;
    while let Some((&first, tail)) = rest.split_first() {
        rest = match tail {
            [b'-', last, after @ ..] => {
                found |= (first..=*last).contains(&c);
                after
            }
            _ => {
                found |= first == c;
                tail
            }
        };
    }
    found != negated
}

/// Matches one part. It tracks every length of `text` the pattern read so far can cover,
/// so no input causes exponential backtracking. `pattern` has passed [`check_wildcards`].
fn match_part(mut pattern: &[u8], text: &[u8]) -> bool {
    let mut reached = vec![false; text.len() + 1];
    reached[0] = true;
    let mut next = reached.clone();
    while let Some((&b, mut rest)) = pattern.split_first() {
        next.fill(false);
        if b == b'*' {
            let mut any = false;
            for (slot, &was) in next.iter_mut().zip(&reached) {
                any |= was;
                *slot = any;
            }
        } else {
            let close = if b == b'[' { b']' } else { b'}' };
            let mut body: &[u8] = &[];
            if b == b'[' || b == b'{' {
                let end = rest.iter().position(|&x| x == close).unwrap_or(rest.len());
                body = &rest[..end];
                rest = rest.get(end + 1..).unwrap_or_default();
            }
            for at in (0..=text.len()).filter(|&at| reached[at]) {
                if b == b'{' {
                    for word in body.split(|&x| x == b',') {
                        if text[at..].starts_with(word) {
                            next[at + word.len()] = true;
                        }
                    }
                } else if let Some(&c) = text.get(at) {
                    let fits = match b {
                        b'?' => true,
                        b'[' => set_contains(body, c),
                        _ => b == c,
                    };
                    next[at + 1] |= fits;
                }
            }
        }
        std::mem::swap(&mut reached, &mut next);
        pattern = rest;
    }
    reached[text.len()]
}
