// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`OscMessage`], [`OscBundle`] and [`OscPacket`].

use crate::{OscAddressPattern, OscArgument, OscColour, OscError, OscTimeTag};

/// An address pattern with arguments (JUCE's `OSCMessage`).
///
/// ```
/// use syrp_osc::OscMessage;
/// let mut m = OscMessage::parse("/note")?;
/// m.add_int32(60).add_float32(0.8).add_string("on");
/// assert_eq!(m.arguments().len(), 3);
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[doc(alias = "OSCMessage")]
#[derive(Debug, Clone, PartialEq)]
pub struct OscMessage {
    pattern: OscAddressPattern,
    arguments: Vec<OscArgument>,
}

impl OscMessage {
    /// A message to `pattern` with no arguments.
    ///
    /// ```
    /// use syrp_osc::{OscAddressPattern, OscMessage};
    /// let m = OscMessage::new(OscAddressPattern::new("/a")?);
    /// assert!(m.arguments().is_empty());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn new(pattern: OscAddressPattern) -> Self {
        Self {
            pattern,
            arguments: Vec::new(),
        }
    }

    /// A message to the pattern written in `text`.
    ///
    /// # Errors
    /// [`OscError::InvalidPattern`] as [`OscAddressPattern::new`].
    ///
    /// ```
    /// assert!(syrp_osc::OscMessage::parse("a").is_err());
    /// ```
    pub fn parse(text: &str) -> Result<Self, OscError> {
        OscAddressPattern::new(text).map(Self::new)
    }

    /// Where the message is addressed.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// assert_eq!(OscMessage::parse("/a")?.address_pattern().as_str(), "/a");
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "getAddressPattern")]
    #[must_use]
    pub fn address_pattern(&self) -> &OscAddressPattern {
        &self.pattern
    }

    /// The arguments in order.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// let mut m = OscMessage::parse("/a")?;
    /// m.add_int32(1);
    /// assert_eq!(m.arguments()[0].as_int32(), Some(1));
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn arguments(&self) -> &[OscArgument] {
        &self.arguments
    }

    /// Appends any argument.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// let mut m = OscMessage::parse("/a")?;
    /// m.add_argument("x".into());
    /// assert!(m.arguments()[0].is_string());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "addArgument")]
    pub fn add_argument(&mut self, argument: OscArgument) -> &mut Self {
        self.arguments.push(argument);
        self
    }

    /// Appends an integer.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// let mut m = OscMessage::parse("/a")?;
    /// assert!(m.add_int32(1).arguments()[0].is_int32());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "addInt32")]
    pub fn add_int32(&mut self, value: i32) -> &mut Self {
        self.add_argument(value.into())
    }

    /// Appends a float.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// let mut m = OscMessage::parse("/a")?;
    /// assert!(m.add_float32(1.0).arguments()[0].is_float32());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "addFloat32")]
    pub fn add_float32(&mut self, value: f32) -> &mut Self {
        self.add_argument(value.into())
    }

    /// Appends a string.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// let mut m = OscMessage::parse("/a")?;
    /// assert!(m.add_string("s").arguments()[0].is_string());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "addString")]
    pub fn add_string(&mut self, value: impl Into<String>) -> &mut Self {
        self.add_argument(OscArgument::string(value.into()))
    }

    /// Appends a blob.
    ///
    /// ```
    /// # use syrp_osc::OscMessage;
    /// let mut m = OscMessage::parse("/a")?;
    /// assert!(m.add_blob(vec![1, 2]).arguments()[0].is_blob());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "addBlob")]
    pub fn add_blob(&mut self, value: impl Into<Vec<u8>>) -> &mut Self {
        self.add_argument(OscArgument::blob(value.into()))
    }

    /// Appends a colour.
    ///
    /// ```
    /// # use syrp_osc::{OscColour, OscMessage};
    /// let mut m = OscMessage::parse("/a")?;
    /// assert!(m.add_colour(OscColour::default()).arguments()[0].is_colour());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "addColour")]
    pub fn add_colour(&mut self, value: OscColour) -> &mut Self {
        self.add_argument(value.into())
    }
}

/// A time tag with messages and nested bundles (JUCE's `OSCBundle`). The default tag is
/// "immediately".
///
/// ```
/// use syrp_osc::{OscBundle, OscMessage, OscTimeTag};
/// let mut bundle = OscBundle::default();
/// bundle.add_element(OscMessage::parse("/a")?);
/// bundle.add_element(OscBundle::new(OscTimeTag::from_raw(5)));
/// assert_eq!(bundle.elements().len(), 2);
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[doc(alias = "OSCBundle")]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OscBundle {
    time_tag: OscTimeTag,
    elements: Vec<OscPacket>,
}

impl OscBundle {
    /// An empty bundle with `time_tag`.
    ///
    /// ```
    /// use syrp_osc::{OscBundle, OscTimeTag};
    /// assert!(OscBundle::new(OscTimeTag::immediately()).elements().is_empty());
    /// ```
    #[must_use]
    pub fn new(time_tag: OscTimeTag) -> Self {
        Self {
            time_tag,
            elements: Vec::new(),
        }
    }

    /// When the bundle should take effect. Syrp delivers it on arrival and leaves
    /// scheduling to the listener.
    ///
    /// ```
    /// assert!(syrp_osc::OscBundle::default().time_tag().is_immediately());
    /// ```
    #[doc(alias = "getTimeTag")]
    #[must_use]
    pub fn time_tag(&self) -> OscTimeTag {
        self.time_tag
    }

    /// Replaces the time tag.
    ///
    /// ```
    /// use syrp_osc::{OscBundle, OscTimeTag};
    /// let mut b = OscBundle::default();
    /// b.set_time_tag(OscTimeTag::from_raw(9));
    /// assert_eq!(b.time_tag().to_raw(), 9);
    /// ```
    #[doc(alias = "setTimeTag")]
    pub fn set_time_tag(&mut self, time_tag: OscTimeTag) {
        self.time_tag = time_tag;
    }

    /// The elements in order.
    ///
    /// ```
    /// assert!(syrp_osc::OscBundle::default().elements().is_empty());
    /// ```
    #[must_use]
    pub fn elements(&self) -> &[OscPacket] {
        &self.elements
    }

    /// Appends a message or a nested bundle.
    ///
    /// ```
    /// use syrp_osc::OscBundle;
    /// let mut b = OscBundle::default();
    /// b.add_element(OscBundle::default());
    /// assert_eq!(b.elements().len(), 1);
    /// ```
    #[doc(alias = "addElement")]
    pub fn add_element(&mut self, element: impl Into<OscPacket>) -> &mut Self {
        self.elements.push(element.into());
        self
    }
}

/// What one datagram holds, and what a bundle's element is (JUCE's `OSCBundle::Element`).
///
/// ```
/// use syrp_osc::{OscBundle, OscPacket};
/// assert!(matches!(OscPacket::from(OscBundle::default()), OscPacket::Bundle(_)));
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum OscPacket {
    /// A single message.
    Message(OscMessage),
    /// A bundle.
    Bundle(OscBundle),
}

impl From<OscMessage> for OscPacket {
    fn from(message: OscMessage) -> Self {
        Self::Message(message)
    }
}

impl From<OscBundle> for OscPacket {
    fn from(bundle: OscBundle) -> Self {
        Self::Bundle(bundle)
    }
}
