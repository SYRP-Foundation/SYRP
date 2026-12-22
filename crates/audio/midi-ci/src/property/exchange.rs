// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Results of property requests, and the trait that answers those of other devices.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

use super::{PropertyReplyHeader, PropertyRequestHeader, PropertySubscriptionHeader, status};
use crate::{Acknowledgement, Muid, RequestId};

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

/// How a property request ended.
/// ```
/// use syrp_midi_ci::property::PropertyExchangeResult;
/// fn text(result: PropertyExchangeResult) -> Option<String> {
///     let reply = result.ok().filter(|reply| reply.header.is_success())?;
///     String::from_utf8(reply.body).ok()
/// }
/// ```
#[doc(alias = "midi_ci::PropertyExchangeResult")]
pub type PropertyExchangeResult = Result<PropertyReply, PropertyExchangeError>;

/// Why a property request has no usable reply.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_midi_ci::property::PropertyExchangeError;
/// assert_eq!(PropertyExchangeError::Timeout.code().as_str(), "SYRP-MIDICI-0014");
/// ```
#[doc(alias = "PropertyExchangeResult::Error")]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PropertyExchangeError {
    /// The device handles as many requests as it can. Try again (`SYRP-MIDICI-0013`).
    TooManyRequests,
    /// The reply, or its next chunk, did not come in time (`SYRP-MIDICI-0014`).
    Timeout,
    /// The device refused the message with this NAK (`SYRP-MIDICI-0015`).
    Refused(Acknowledgement),
    /// The device ended the request (`SYRP-MIDICI-0016`).
    Terminated,
    /// The reply is damaged, incomplete or in an unknown encoding (`SYRP-MIDICI-0017`).
    Damaged,
    /// The reply is larger than
    /// [`max_property_size`](crate::DeviceOptions::max_property_size) (`SYRP-MIDICI-0007`).
    TooLarge,
    /// The MUID of the device, or of this one, is no longer valid (`SYRP-MIDICI-0018`).
    DeviceLost,
}

impl fmt::Display for PropertyExchangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PropertyExchangeError::TooManyRequests => "the device handles too many requests",
            PropertyExchangeError::Timeout => "the device did not answer in time",
            PropertyExchangeError::Refused(nak) => {
                return write!(f, "the device refused the request: NAK {:#04x}", nak.status);
            }
            PropertyExchangeError::Terminated => "the device ended the request",
            PropertyExchangeError::Damaged => "the reply is damaged",
            PropertyExchangeError::TooLarge => "the reply exceeds the size limit",
            PropertyExchangeError::DeviceLost => "the device is gone",
        })
    }
}

impl std::error::Error for PropertyExchangeError {}

impl Diagnostic for PropertyExchangeError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            PropertyExchangeError::TooLarge => "SYRP-MIDICI-0007",
            PropertyExchangeError::TooManyRequests => "SYRP-MIDICI-0013",
            PropertyExchangeError::Timeout => "SYRP-MIDICI-0014",
            PropertyExchangeError::Refused(_) => "SYRP-MIDICI-0015",
            PropertyExchangeError::Terminated => "SYRP-MIDICI-0016",
            PropertyExchangeError::Damaged => "SYRP-MIDICI-0017",
            PropertyExchangeError::DeviceLost => "SYRP-MIDICI-0018",
        })
    }
}

/// Names one request that this device sent.
/// [`Device::abort_property_request`](crate::Device::abort_property_request) takes it.
/// ```
/// use syrp_midi_ci::property::RequestKey;
/// fn show(key: RequestKey) -> String { format!("{} to {:?}", key.id().get(), key.muid()) }
/// ```
#[doc(alias = "midi_ci::RequestKey")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestKey {
    pub(crate) muid: Muid,
    pub(crate) id: RequestId,
    /// Request ids are used again, so they do not tell an old request from a new one.
    pub(crate) serial: u64,
}

impl RequestKey {
    /// The device that was asked.
    /// ```
    /// fn to(key: syrp_midi_ci::property::RequestKey) -> syrp_midi_ci::Muid { key.muid() }
    /// ```
    #[must_use]
    pub const fn muid(self) -> Muid {
        self.muid
    }

    /// The request id in the messages.
    /// ```
    /// fn number(key: syrp_midi_ci::property::RequestKey) -> u8 { key.id().get() }
    /// ```
    #[must_use]
    pub const fn id(self) -> RequestId {
        self.id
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

    /// Another device wants to hear of the changes of a resource. Returns whether it may. By
    /// default it may not.
    /// ```
    /// use syrp_midi_ci::Muid;
    /// use syrp_midi_ci::property::{PropertyDelegate, PropertySubscriptionHeader};
    /// struct Mode;
    /// impl PropertyDelegate for Mode {
    ///     fn subscription_requested(&mut self, _: Muid, h: &PropertySubscriptionHeader) -> bool {
    ///         h.resource == "CurrentMode"
    ///     }
    /// }
    /// ```
    #[doc(alias = "subscriptionStartRequested")]
    fn subscription_requested(
        &mut self,
        _from: Muid,
        _header: &PropertySubscriptionHeader,
    ) -> bool {
        false
    }

    /// A subscription has started. From now on,
    /// [`Device::update_subscribers`](crate::Device::update_subscribers) reaches it.
    /// ```
    /// use syrp_midi_ci::Muid;
    /// use syrp_midi_ci::property::{PropertyDelegate, PropertySubscriptionHeader};
    /// struct Log;
    /// impl PropertyDelegate for Log {
    ///     fn subscription_started(&mut self, _: Muid, id: &str, h: &PropertySubscriptionHeader) {
    ///         println!("{id} hears {}", h.resource);
    ///     }
    /// }
    /// ```
    #[doc(alias = "subscriptionDidStart")]
    fn subscription_started(
        &mut self,
        _from: Muid,
        _subscribe_id: &str,
        _header: &PropertySubscriptionHeader,
    ) {
    }

    /// A subscription has ended: the other device ended it, is gone or does not answer.
    /// ```
    /// use syrp_midi_ci::{Muid, property::PropertyDelegate};
    /// struct Log;
    /// impl PropertyDelegate for Log {
    ///     fn subscription_ended(&mut self, _: Muid, id: &str) { println!("{id} ended"); }
    /// }
    /// ```
    #[doc(alias = "subscriptionWillEnd")]
    fn subscription_ended(&mut self, _from: Muid, _subscribe_id: &str) {}
}

/// What a device without a delegate answers.
pub(crate) struct NoProperties;
impl PropertyDelegate for NoProperties {}
