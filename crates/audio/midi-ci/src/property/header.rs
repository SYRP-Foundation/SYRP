// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The JSON headers of property exchange messages.

use serde_json::{Map, Value};

use crate::encoding::escape_non_ascii;
use crate::{Encoding, MidiCiError};

/// Header properties that have no field of their own. Values should be numbers, booleans or
/// strings (M2-103-UM §7.1.1). An entry named like a field of the header is not written.
/// ```
/// use syrp_midi_ci::property::{Extended, PropertyReplyHeader};
/// let extended = Extended::from_iter([("totalCount".to_owned(), 128.into())]);
/// let header = PropertyReplyHeader { extended, ..Default::default() };
/// assert_eq!(header.to_json(), r#"{"status":200,"totalCount":128}"#);
/// ```
pub type Extended = Map<String, Value>;

/// The media type of a body whose header names none.
const JSON: &str = "application/json";

/// The part of a list to read.
/// ```
/// use syrp_midi_ci::property::{Pagination, PropertyRequestHeader};
/// let mut header = PropertyRequestHeader::new("ProgramList");
/// header.pagination = Some(Pagination { offset: 10, limit: 5 });
/// assert_eq!(header.to_json(), r#"{"resource":"ProgramList","offset":10,"limit":5}"#);
/// ```
#[doc(alias = "midi_ci::Pagination")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pagination {
    /// The first entry, from 0.
    pub offset: u32,
    /// The most entries to return, at least 1.
    pub limit: u32,
}

/// The header of a request to read or write a resource.
/// ```
/// use syrp_midi_ci::property::PropertyRequestHeader;
/// let header = PropertyRequestHeader::parse(br#"{"resource":"X-Edit","resId":"abcd"}"#)?;
/// assert_eq!((&*header.resource, &*header.res_id), ("X-Edit", "abcd"));
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::PropertyRequestHeader")]
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyRequestHeader {
    /// The name of the resource.
    pub resource: String,
    /// Which entry of the resource, or empty.
    pub res_id: String,
    /// How the body is encoded: the wanted one of the reply to a get, or the one of a set.
    pub mutual_encoding: Encoding,
    /// The type of the body.
    pub media_type: String,
    /// Whether a set changes only the listed properties.
    pub set_partial: bool,
    /// The part of a list to get.
    pub pagination: Option<Pagination>,
    /// Every other property.
    pub extended: Extended,
}

impl PropertyRequestHeader {
    /// A header that names a resource, with JSON as 7-bit text.
    /// ```
    /// use syrp_midi_ci::property::PropertyRequestHeader;
    /// let header = PropertyRequestHeader::new("DeviceInfo");
    /// assert_eq!(header.to_json(), r#"{"resource":"DeviceInfo"}"#);
    /// ```
    #[must_use]
    pub fn new(resource: impl Into<String>) -> Self {
        PropertyRequestHeader {
            resource: resource.into(),
            res_id: String::new(),
            mutual_encoding: Encoding::Ascii,
            media_type: JSON.into(),
            set_partial: false,
            pagination: None,
            extended: Map::new(),
        }
    }

    /// Reads a header. Absent properties get their defaults.
    ///
    /// [`MidiCiError::InvalidHeader`] when it is not a JSON object, has no `resource`, or a
    /// known property has the wrong type. [`MidiCiError::UnsupportedEncoding`] when it names
    /// an encoding that this crate does not know.
    /// ```
    /// use syrp_midi_ci::{MidiCiError, property::PropertyRequestHeader};
    /// assert_eq!(PropertyRequestHeader::parse(b"{}"), Err(MidiCiError::InvalidHeader));
    /// ```
    #[doc(alias = "parseCondensed")]
    pub fn parse(json: &[u8]) -> Result<Self, MidiCiError> {
        let mut from = Reader::new(json)?;
        let (offset, limit) = (from.number("offset")?, from.number("limit")?);
        Ok(PropertyRequestHeader {
            resource: from.string("resource")?.ok_or(MidiCiError::InvalidHeader)?,
            res_id: from.string("resId")?.unwrap_or_default(),
            mutual_encoding: from.encoding()?,
            media_type: from.media_type()?,
            set_partial: from.boolean("setPartial")?,
            pagination: match (offset, limit) {
                (None, None) => None,
                (Some(offset), Some(limit)) if limit > 0 => Some(Pagination { offset, limit }),
                _ => return Err(MidiCiError::InvalidHeader),
            },
            extended: from.0,
        })
    }

    /// Writes the header as 7-bit text on one line. Properties with their default are left
    /// out.
    /// ```
    /// use syrp_midi_ci::property::PropertyRequestHeader;
    /// let mut header = PropertyRequestHeader::new("X-Edit");
    /// header.set_partial = true;
    /// assert_eq!(header.to_json(), r#"{"resource":"X-Edit","setPartial":true}"#);
    /// ```
    #[doc(alias = "toVarCondensed")]
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut to = Writer::new("resource", self.resource.as_str());
        to.text("resId", &self.res_id);
        to.body(self.mutual_encoding, &self.media_type);
        if self.set_partial {
            to.value("setPartial", true);
        }
        if let Some(Pagination { offset, limit }) = self.pagination {
            to.value("offset", offset);
            to.value("limit", limit);
        }
        to.finish(
            &self.extended,
            &["resource", "resId", "setPartial", "offset", "limit"],
        )
    }
}

/// The header of a reply.
/// ```
/// use syrp_midi_ci::property::PropertyReplyHeader;
/// let header = PropertyReplyHeader::parse(br#"{"status":404,"message":"No such list"}"#)?;
/// assert!(!header.is_success());
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::PropertyReplyHeader")]
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyReplyHeader {
    /// The result; see [`status`](super::status).
    pub status: u16,
    /// Tells the user why there is an error, or empty.
    pub message: String,
    /// How the body is encoded.
    pub mutual_encoding: Encoding,
    /// For how many seconds the data may be used without asking again.
    pub cache_time: u32,
    /// The type of the body.
    pub media_type: String,
    /// Every other property, such as `totalCount` for a part of a list.
    pub extended: Extended,
}

impl Default for PropertyReplyHeader {
    fn default() -> Self {
        Self::with_status(super::status::OK)
    }
}

impl PropertyReplyHeader {
    /// A header with only a status.
    /// ```
    /// use syrp_midi_ci::property::{PropertyReplyHeader, status};
    /// let header = PropertyReplyHeader::with_status(status::NOT_FOUND);
    /// assert_eq!(header.to_json(), r#"{"status":404}"#);
    /// ```
    #[must_use]
    pub fn with_status(status: u16) -> Self {
        PropertyReplyHeader {
            status,
            message: String::new(),
            mutual_encoding: Encoding::Ascii,
            cache_time: 0,
            media_type: JSON.into(),
            extended: Map::new(),
        }
    }

    /// Whether the status is one of the success codes, 200 to 299.
    /// ```
    /// assert!(syrp_midi_ci::property::PropertyReplyHeader::with_status(201).is_success());
    /// ```
    #[must_use]
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Reads a header. Fails like [`PropertyRequestHeader::parse`]; `status` is required.
    /// ```
    /// use syrp_midi_ci::{MidiCiError, property::PropertyReplyHeader};
    /// let result = PropertyReplyHeader::parse(br#"{"message":"hi"}"#);
    /// assert_eq!(result, Err(MidiCiError::InvalidHeader));
    /// ```
    #[doc(alias = "parseCondensed")]
    pub fn parse(json: &[u8]) -> Result<Self, MidiCiError> {
        let mut from = Reader::new(json)?;
        let status = from.number("status")?.ok_or(MidiCiError::InvalidHeader)?;
        Ok(PropertyReplyHeader {
            status: u16::try_from(status).map_err(|_| MidiCiError::InvalidHeader)?,
            message: from.string("message")?.unwrap_or_default(),
            mutual_encoding: from.encoding()?,
            cache_time: from.number("cacheTime")?.unwrap_or(0),
            media_type: from.media_type()?,
            extended: from.0,
        })
    }

    /// Writes the header like [`PropertyRequestHeader::to_json`].
    /// ```
    /// use syrp_midi_ci::property::PropertyReplyHeader;
    /// let header = PropertyReplyHeader { message: "♪".into(), ..Default::default() };
    /// assert_eq!(header.to_json(), r#"{"status":200,"message":"\u266a"}"#);
    /// ```
    #[doc(alias = "toVarCondensed")]
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut to = Writer::new("status", self.status);
        to.text("message", &self.message);
        to.body(self.mutual_encoding, &self.media_type);
        if self.cache_time > 0 {
            to.value("cacheTime", self.cache_time);
        }
        to.finish(&self.extended, &["status", "message", "cacheTime"])
    }
}

/// What a subscription message does.
/// ```
/// use syrp_midi_ci::property::SubscriptionCommand;
/// assert_eq!(SubscriptionCommand::Partial.name(), "partial");
/// ```
#[doc(alias = "midi_ci::PropertySubscriptionCommand")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SubscriptionCommand {
    /// Starts a subscription. From the subscriber.
    Start,
    /// The body has the properties that changed. From the owner of the resource.
    Partial,
    /// The body has the whole resource. From the owner of the resource.
    Full,
    /// The resource changed, and the subscriber should get it again. From its owner.
    Notify,
    /// Ends a subscription. From either side.
    End,
}

impl SubscriptionCommand {
    const ALL: [Self; 5] = [
        Self::Start,
        Self::Partial,
        Self::Full,
        Self::Notify,
        Self::End,
    ];

    /// The name in a header.
    /// ```
    /// assert_eq!(syrp_midi_ci::property::SubscriptionCommand::End.name(), "end");
    /// ```
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Partial => "partial",
            Self::Full => "full",
            Self::Notify => "notify",
            Self::End => "end",
        }
    }
}

/// The header of a subscription message.
/// ```
/// use syrp_midi_ci::property::{PropertySubscriptionHeader, SubscriptionCommand};
/// let mut header = PropertySubscriptionHeader::new(SubscriptionCommand::Full);
/// header.subscribe_id = "sub1".into();
/// assert_eq!(header.to_json(), r#"{"command":"full","subscribeId":"sub1"}"#);
/// ```
#[doc(alias = "midi_ci::PropertySubscriptionHeader")]
#[derive(Debug, Clone, PartialEq)]
pub struct PropertySubscriptionHeader {
    /// What the message does.
    pub command: SubscriptionCommand,
    /// Which subscription, except in a start. The owner of the resource assigns it.
    pub subscribe_id: String,
    /// The name of the resource, in a start.
    pub resource: String,
    /// Which entry of the resource, in a start, or empty.
    pub res_id: String,
    /// How the body is encoded.
    pub mutual_encoding: Encoding,
    /// The type of the body.
    pub media_type: String,
    /// Every other property.
    pub extended: Extended,
}

impl PropertySubscriptionHeader {
    /// A header with only a command.
    /// ```
    /// use syrp_midi_ci::property::{PropertySubscriptionHeader, SubscriptionCommand};
    /// let mut header = PropertySubscriptionHeader::new(SubscriptionCommand::Start);
    /// header.resource = "CurrentMode".into();
    /// assert_eq!(header.to_json(), r#"{"command":"start","resource":"CurrentMode"}"#);
    /// ```
    #[must_use]
    pub fn new(command: SubscriptionCommand) -> Self {
        PropertySubscriptionHeader {
            command,
            subscribe_id: String::new(),
            resource: String::new(),
            res_id: String::new(),
            mutual_encoding: Encoding::Ascii,
            media_type: JSON.into(),
            extended: Map::new(),
        }
    }

    /// Reads a header. Fails like [`PropertyRequestHeader::parse`]; `command` is required.
    /// ```
    /// use syrp_midi_ci::{MidiCiError, property::PropertySubscriptionHeader};
    /// let result = PropertySubscriptionHeader::parse(br#"{"command":"dance"}"#);
    /// assert_eq!(result, Err(MidiCiError::InvalidHeader));
    /// ```
    #[doc(alias = "parseCondensed")]
    pub fn parse(json: &[u8]) -> Result<Self, MidiCiError> {
        let mut from = Reader::new(json)?;
        let name = from.string("command")?.ok_or(MidiCiError::InvalidHeader)?;
        let command = SubscriptionCommand::ALL
            .into_iter()
            .find(|command| command.name() == name);
        Ok(PropertySubscriptionHeader {
            command: command.ok_or(MidiCiError::InvalidHeader)?,
            subscribe_id: from.string("subscribeId")?.unwrap_or_default(),
            resource: from.string("resource")?.unwrap_or_default(),
            res_id: from.string("resId")?.unwrap_or_default(),
            mutual_encoding: from.encoding()?,
            media_type: from.media_type()?,
            extended: from.0,
        })
    }

    /// Writes the header like [`PropertyRequestHeader::to_json`].
    /// ```
    /// use syrp_midi_ci::property::{PropertySubscriptionHeader, SubscriptionCommand};
    /// let header = PropertySubscriptionHeader::new(SubscriptionCommand::Notify);
    /// assert_eq!(header.to_json(), r#"{"command":"notify"}"#);
    /// ```
    #[doc(alias = "toVarCondensed")]
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut to = Writer::new("command", self.command.name());
        to.text("subscribeId", &self.subscribe_id);
        to.text("resource", &self.resource);
        to.text("resId", &self.res_id);
        to.body(self.mutual_encoding, &self.media_type);
        to.finish(
            &self.extended,
            &["command", "subscribeId", "resource", "resId"],
        )
    }
}

/// Takes the known properties out of a header. What is left is [`Extended`].
struct Reader(Map<String, Value>);

impl Reader {
    fn new(json: &[u8]) -> Result<Self, MidiCiError> {
        match serde_json::from_slice(json) {
            Ok(Value::Object(properties)) => Ok(Reader(properties)),
            _ => Err(MidiCiError::InvalidHeader),
        }
    }

    fn string(&mut self, key: &str) -> Result<Option<String>, MidiCiError> {
        match self.0.remove(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(MidiCiError::InvalidHeader),
        }
    }

    fn number(&mut self, key: &str) -> Result<Option<u32>, MidiCiError> {
        let Some(value) = self.0.remove(key) else {
            return Ok(None);
        };
        let number = value.as_u64().and_then(|number| u32::try_from(number).ok());
        number.map(Some).ok_or(MidiCiError::InvalidHeader)
    }

    fn boolean(&mut self, key: &str) -> Result<bool, MidiCiError> {
        match self.0.remove(key) {
            None => Ok(false),
            Some(Value::Bool(value)) => Ok(value),
            Some(_) => Err(MidiCiError::InvalidHeader),
        }
    }

    fn encoding(&mut self) -> Result<Encoding, MidiCiError> {
        match self.string("mutualEncoding")? {
            None => Ok(Encoding::Ascii),
            Some(name) => name.parse(),
        }
    }

    fn media_type(&mut self) -> Result<String, MidiCiError> {
        Ok(self.string("mediaType")?.unwrap_or_else(|| JSON.into()))
    }
}

/// Writes a header in the order that the specification asks for, without spaces.
struct Writer(String);

impl Writer {
    fn new(key: &str, value: impl Into<Value>) -> Self {
        let mut to = Writer("{".into());
        to.push(key, &value.into());
        to
    }

    fn push(&mut self, key: &str, value: &Value) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        // The `Display` of a `Value` is JSON without spaces.
        let pair = format!("{}:{value}", Value::from(key));
        self.0.push_str(&escape_non_ascii(&pair));
    }

    fn value(&mut self, key: &str, value: impl Into<Value>) {
        self.push(key, &value.into());
    }

    fn text(&mut self, key: &str, text: &str) {
        if !text.is_empty() {
            self.value(key, text);
        }
    }

    fn body(&mut self, encoding: Encoding, media_type: &str) {
        if encoding != Encoding::Ascii {
            self.value("mutualEncoding", encoding.name());
        }
        if media_type != JSON {
            self.value("mediaType", media_type);
        }
    }

    /// Adds the properties without a field. `fields` are the others, besides those of `body`.
    fn finish(mut self, extended: &Extended, fields: &[&str]) -> String {
        for (key, value) in extended {
            let key = key.as_str();
            if !fields.contains(&key) && !["mutualEncoding", "mediaType"].contains(&key) {
                self.push(key, value);
            }
        }
        self.0.push('}');
        self.0
    }
}
