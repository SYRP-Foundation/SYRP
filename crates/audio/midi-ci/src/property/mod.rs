// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Property exchange: reading, writing and watching the resources of another device, as JSON
//! or other data (M2-103-UM, Common Rules for Property Exchange 1.2).

mod chunks;
mod exchange;
mod header;

pub(crate) use chunks::{Assembly, Broken, split};
pub(crate) use exchange::NoProperties;
pub use exchange::{
    PropertyDelegate, PropertyExchangeError, PropertyExchangeResult, PropertyReply, RequestKey,
};
pub use header::{
    Extended, Pagination, PropertyReplyHeader, PropertyRequestHeader, PropertySubscriptionHeader,
    SubscriptionCommand,
};

/// The status codes of a reply (M2-103-UM §7.4.1).
/// ```
/// use syrp_midi_ci::property::{PropertyReplyHeader, status};
/// assert_eq!(PropertyReplyHeader::default().status, status::OK);
/// ```
pub mod status {
    /// Success.
    pub const OK: u16 = 200;
    /// The data was accepted, but the device does not guarantee the result.
    pub const ACCEPTED: u16 = 201;
    /// The resource is not available now, or something went wrong. Try again.
    pub const UNAVAILABLE: u16 = 341;
    /// The data was damaged or incomplete. Try again.
    pub const BAD_DATA: u16 = 342;
    /// The device cannot handle another request now. Try again.
    pub const TOO_MANY_REQUESTS: u16 = 343;
    /// The request is not correct.
    pub const BAD_REQUEST: u16 = 400;
    /// The device may not give the data.
    pub const FORBIDDEN: u16 = 403;
    /// The device does not have the resource.
    pub const NOT_FOUND: u16 = 404;
    /// The resource cannot be used like this now.
    pub const NOT_ALLOWED: u16 = 405;
    /// The device does not support flow control.
    pub const FLOW_CONTROL_NOT_SUPPORTED: u16 = 406;
    /// The resource can only be read with flow control.
    pub const FLOW_CONTROL_REQUIRED: u16 = 407;
    /// The data is too large.
    pub const TOO_LARGE: u16 = 413;
    /// The media type or the encoding is not supported.
    pub const UNSUPPORTED_ENCODING: u16 = 415;
    /// The data has a version that the device cannot use.
    pub const INVALID_VERSION: u16 = 445;
    /// The device has failed.
    pub const INTERNAL_ERROR: u16 = 500;
}
