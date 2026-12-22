// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Argument types: [`OscType`], [`OscArgument`], [`OscColour`] and [`OscTimeTag`].

use syrp_sys::Time;

/// The argument types the `OSCTypes` documentation lists.
///
/// ```
/// assert_eq!(syrp_osc::OscType::Blob.tag(), 'b');
/// ```
#[doc(alias = "OSCTypes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OscType {
    /// A 32-bit signed integer, tag `i`.
    Int32,
    /// A 32-bit float, tag `f`.
    Float32,
    /// A string, tag `s`.
    String,
    /// A byte blob, tag `b`.
    Blob,
    /// An RGBA colour, tag `r`.
    Colour,
}

impl OscType {
    /// The character that names this type in a packet's type tag string.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscType::Int32.tag(), 'i');
    /// ```
    #[must_use]
    pub const fn tag(self) -> char {
        match self {
            Self::Int32 => 'i',
            Self::Float32 => 'f',
            Self::String => 's',
            Self::Blob => 'b',
            Self::Colour => 'r',
        }
    }
}

/// An RGBA colour (JUCE's `OSCColour`).
///
/// The packed form is `0xRRGGBBAA`, matching the byte order OSC 1.0 sends.
///
/// ```
/// use syrp_osc::OscColour;
/// let c = OscColour { r: 1, g: 2, b: 3, a: 4 };
/// assert_eq!(c.to_u32(), 0x0102_0304);
/// assert_eq!(OscColour::from_u32(c.to_u32()), c);
/// ```
#[doc(alias = "OSCColour")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct OscColour {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha.
    pub a: u8,
}

impl OscColour {
    /// Unpacks `0xRRGGBBAA`.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscColour::from_u32(0xff00_0000).r, 255);
    /// ```
    #[doc(alias = "fromInt32")]
    #[must_use]
    pub const fn from_u32(packed: u32) -> Self {
        let [r, g, b, a] = packed.to_be_bytes();
        Self { r, g, b, a }
    }

    /// Packs into `0xRRGGBBAA`.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscColour::default().to_u32(), 0);
    /// ```
    #[doc(alias = "toInt32")]
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        u32::from_be_bytes([self.r, self.g, self.b, self.a])
    }
}

/// Milliseconds from the NTP epoch (1900-01-01) to the Unix epoch.
const NTP_TO_UNIX_MILLIS: i64 = 2_208_988_800_000;

/// A 64-bit NTP time tag (JUCE's `OSCTimeTag`): whole seconds since 1900 in the high half,
/// the binary fraction of a second in the low half. The raw value 1 means "immediately".
///
/// ```
/// use syrp_osc::OscTimeTag;
/// use syrp_sys::Time;
/// let tag = OscTimeTag::from_time(Time::from_millis(1_500));
/// assert_eq!(tag.to_time(), Time::from_millis(1_500));
/// assert!(!tag.is_immediately());
/// ```
#[doc(alias = "OSCTimeTag")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OscTimeTag(u64);

impl OscTimeTag {
    /// The "immediately" tag.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscTimeTag::immediately().to_raw(), 1);
    /// ```
    #[must_use]
    pub const fn immediately() -> Self {
        Self(1)
    }

    /// Wraps raw NTP bits.
    ///
    /// ```
    /// assert!(syrp_osc::OscTimeTag::from_raw(1).is_immediately());
    /// ```
    #[must_use]
    pub const fn from_raw(bits: u64) -> Self {
        Self(bits)
    }

    /// The raw NTP bits.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscTimeTag::from_raw(7).to_raw(), 7);
    /// ```
    #[must_use]
    pub const fn to_raw(self) -> u64 {
        self.0
    }

    /// Whether this is the "immediately" tag.
    ///
    /// ```
    /// assert!(syrp_osc::OscTimeTag::default().is_immediately());
    /// ```
    #[doc(alias = "isImmediately")]
    #[must_use]
    pub const fn is_immediately(self) -> bool {
        self.0 == 1
    }

    /// The tag for `time`. Times outside 1900 to early 2036, which the 32-bit seconds field
    /// cannot hold, are clamped to the nearest end (Syrp's choice).
    ///
    /// ```
    /// use syrp_osc::OscTimeTag;
    /// let epoch = OscTimeTag::from_time(syrp_sys::Time::from_millis(0));
    /// assert_eq!(epoch.to_raw() >> 32, 2_208_988_800);
    /// ```
    #[must_use]
    pub fn from_time(time: Time) -> Self {
        let millis = time.to_millis().saturating_add(NTP_TO_UNIX_MILLIS);
        let millis = u128::try_from(millis).unwrap_or(0);
        // Rounded up, so that `to_time` gets the same millisecond back.
        let bits = (millis << 32).div_ceil(1000);
        Self(u64::try_from(bits).unwrap_or(u64::MAX))
    }

    /// The tag as a [`Time`], to the millisecond below. "Immediately" becomes a time in 1900,
    /// so it is always in the past, as the `OSCTimeTag` documentation says.
    ///
    /// ```
    /// use syrp_osc::OscTimeTag;
    /// assert!(OscTimeTag::immediately().to_time() < syrp_sys::Time::from_millis(0));
    /// ```
    #[doc(alias = "toTime")]
    #[must_use]
    pub fn to_time(self) -> Time {
        let millis = (u128::from(self.0) * 1000) >> 32;
        let millis = i64::try_from(millis).unwrap_or(i64::MAX);
        Time::from_millis(millis - NTP_TO_UNIX_MILLIS)
    }
}

impl Default for OscTimeTag {
    fn default() -> Self {
        Self::immediately()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Int32(i32),
    Float32(f32),
    String(String),
    Blob(Vec<u8>),
    Colour(OscColour),
}

/// One argument of a message (JUCE's `OSCArgument`).
///
/// ```
/// use syrp_osc::OscArgument;
/// let a = OscArgument::from(3);
/// assert!(a.is_int32());
/// assert_eq!((a.as_int32(), a.as_float32()), (Some(3), None));
/// ```
#[doc(alias = "OSCArgument")]
#[derive(Debug, Clone, PartialEq)]
pub struct OscArgument(pub(crate) Value);

macro_rules! argument_kind {
    ($($kind:ident: $ty:ty, $new:ident, $is:ident;)+) => {$(
        impl OscArgument {
            #[doc = concat!("A `", stringify!($kind), "` argument.")]
            ///
            /// ```
            /// # use syrp_osc::OscArgument;
            #[doc = concat!("let a = OscArgument::", stringify!($new), "(Default::default());")]
            #[doc = concat!("assert!(a.", stringify!($is), "());")]
            /// ```
            #[must_use]
            pub fn $new(value: $ty) -> Self {
                Self(Value::$kind(value))
            }

            #[doc = concat!("Whether this is a `", stringify!($kind), "` argument.")]
            ///
            /// ```
            /// # use syrp_osc::OscArgument;
            #[doc = concat!("let a = OscArgument::", stringify!($new), "(Default::default());")]
            #[doc = concat!("assert!(a.", stringify!($is), "());")]
            /// ```
            #[must_use]
            pub fn $is(&self) -> bool {
                matches!(self.0, Value::$kind(_))
            }
        }

        impl From<$ty> for OscArgument {
            fn from(value: $ty) -> Self {
                Self::$new(value)
            }
        }
    )+};
}

argument_kind! {
    Int32: i32, int32, is_int32;
    Float32: f32, float32, is_float32;
    String: String, string, is_string;
    Blob: Vec<u8>, blob, is_blob;
    Colour: OscColour, colour, is_colour;
}

impl From<&str> for OscArgument {
    fn from(value: &str) -> Self {
        Self::string(value.to_owned())
    }
}

impl OscArgument {
    /// Which of the listed types this is.
    ///
    /// ```
    /// use syrp_osc::{OscArgument, OscType};
    /// assert_eq!(OscArgument::from("x").osc_type(), OscType::String);
    /// ```
    #[doc(alias = "getType")]
    #[must_use]
    pub fn osc_type(&self) -> OscType {
        match self.0 {
            Value::Int32(_) => OscType::Int32,
            Value::Float32(_) => OscType::Float32,
            Value::String(_) => OscType::String,
            Value::Blob(_) => OscType::Blob,
            Value::Colour(_) => OscType::Colour,
        }
    }

    /// The integer, if this is one.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscArgument::from(2).as_int32(), Some(2));
    /// ```
    #[must_use]
    pub fn as_int32(&self) -> Option<i32> {
        match self.0 {
            Value::Int32(v) => Some(v),
            _ => None,
        }
    }

    /// The float, if this is one.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscArgument::from(0.5).as_float32(), Some(0.5));
    /// ```
    #[must_use]
    pub fn as_float32(&self) -> Option<f32> {
        match self.0 {
            Value::Float32(v) => Some(v),
            _ => None,
        }
    }

    /// The text, if this is a string.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscArgument::from("hi").as_str(), Some("hi"));
    /// ```
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match &self.0 {
            Value::String(v) => Some(v),
            _ => None,
        }
    }

    /// The bytes, if this is a blob.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscArgument::from(vec![9]).as_blob(), Some(&[9u8][..]));
    /// ```
    #[must_use]
    pub fn as_blob(&self) -> Option<&[u8]> {
        match &self.0 {
            Value::Blob(v) => Some(v),
            _ => None,
        }
    }

    /// The colour, if this is one.
    ///
    /// ```
    /// use syrp_osc::{OscArgument, OscColour};
    /// let c = OscColour::from_u32(5);
    /// assert_eq!(OscArgument::from(c).as_colour(), Some(c));
    /// ```
    #[must_use]
    pub fn as_colour(&self) -> Option<OscColour> {
        match self.0 {
            Value::Colour(v) => Some(v),
            _ => None,
        }
    }
}
