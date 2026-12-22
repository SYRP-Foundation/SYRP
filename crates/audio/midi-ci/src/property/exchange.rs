// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Property replies, and the trait that answers the requests of other devices.

use super::{PropertyReplyHeader, PropertyRequestHeader, status};
use crate::Muid;

/// The answer to a property request.
/// ```
/// use syrp_midi_ci::property::PropertyReply;
/// let reply = PropertyReply { header: Default::default(), body: b"[]".to_vec() };
/// assert!(reply.header.is_success());
/// ```
#[doc(alias = "midi_ci::PropertyReplyData")]
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyReply {
    /// Its header. A status that is not a success tells why there is no data.
    pub header: PropertyReplyHeader,
    /// Its body, decoded. JSON may still have `\u` escapes, which a JSON parser reads.
    pub body: Vec<u8>,
}

impl PropertyReply {
    /// A reply without a body.
    /// ```
    /// use syrp_midi_ci::property::{PropertyReply, status};
    /// assert_eq!(PropertyReply::with_status(status::NOT_FOUND).header.status, 404);
    /// ```
    #[must_use]
    pub fn with_status(status: u16) -> Self {
        PropertyReply {
            header: PropertyReplyHeader::with_status(status),
            body: Vec::new(),
        }
    }
}

/// Answers the property requests of other devices. The methods must return soon, as the other
/// device waits only 3 seconds.
/// ```
/// use syrp_midi_ci::Muid;
/// use syrp_midi_ci::property::{PropertyDelegate, PropertyReply, PropertyRequestHeader, status};
/// struct Info;
/// impl PropertyDelegate for Info {
///     fn get(&mut self, _: Muid, header: &PropertyRequestHeader) -> PropertyReply {
///         match &*header.resource {
///             "DeviceInfo" => PropertyReply {
///                 header: Default::default(),
///                 body: br#"{"model":"Pedal"}"#.to_vec(),
///             },
///             _ => PropertyReply::with_status(status::NOT_FOUND),
///         }
///     }
/// }
/// ```
#[doc(alias = "midi_ci::PropertyDelegate")]
#[doc(alias = "midi_ci::PropertyHost")]
pub trait PropertyDelegate: Send {
    /// Another device asks for a resource. The device encodes the body as the returned
    /// header says; the request's `mutual_encoding` is the wanted one. By default there is
    /// no resource.
    /// ```
    /// use syrp_midi_ci::Muid;
    /// use syrp_midi_ci::property::{PropertyDelegate, PropertyRequestHeader};
    /// struct Nothing;
    /// impl PropertyDelegate for Nothing {}
    /// let reply = Nothing.get(Muid::new(1)?, &PropertyRequestHeader::new("DeviceInfo"));
    /// assert_eq!(reply.header.status, 404);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "propertyGetDataRequested")]
    fn get(&mut self, _from: Muid, _header: &PropertyRequestHeader) -> PropertyReply {
        PropertyReply::with_status(status::NOT_FOUND)
    }

    /// Another device changes a resource. `body` is decoded. By default there is no resource.
    /// ```
    /// use syrp_midi_ci::Muid;
    /// use syrp_midi_ci::property::*;
    /// struct Name(Vec<u8>);
    /// impl PropertyDelegate for Name {
    ///     fn set(&mut self, _: Muid, _: &PropertyRequestHeader, body: &[u8]) -> PropertyReplyHeader {
    ///         self.0 = body.to_vec();
    ///         PropertyReplyHeader::default()
    ///     }
    /// }
    /// ```
    #[doc(alias = "propertySetDataRequested")]
    fn set(
        &mut self,
        _from: Muid,
        _header: &PropertyRequestHeader,
        _body: &[u8],
    ) -> PropertyReplyHeader {
        PropertyReplyHeader::with_status(status::NOT_FOUND)
    }
}

/// What a device without a delegate answers.
pub(crate) struct NoProperties;
impl PropertyDelegate for NoProperties {}
