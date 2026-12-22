// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Subscriptions: hearing of the changes of a resource, or telling others of them
//! (M2-103-UM §11).
//!
//! The device that wants to hear calls
//! [`Device::begin_subscription`](crate::Device::begin_subscription). The device that has the
//! resource accepts in [`PropertyDelegate`](crate::property::PropertyDelegate) and calls
//! [`Device::update_subscribers`](crate::Device::update_subscribers) after each change.

use crate::Muid;

/// Names one subscription of this device to a resource of another one.
/// ```
/// use syrp_midi_ci::subscription::SubscriptionKey;
/// fn owner(key: SubscriptionKey) -> syrp_midi_ci::Muid { key.muid() }
/// ```
#[doc(alias = "midi_ci::SubscriptionKey")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SubscriptionKey {
    pub(crate) muid: Muid,
    pub(crate) serial: u64,
}

impl SubscriptionKey {
    /// The device that has the resource.
    /// ```
    /// use syrp_midi_ci::subscription::SubscriptionKey;
    /// fn same_device(a: SubscriptionKey, b: SubscriptionKey) -> bool { a.muid() == b.muid() }
    /// ```
    #[must_use]
    pub const fn muid(self) -> Muid {
        self.muid
    }
}

/// A subscription of another device to one of this device's resources.
/// ```
/// use syrp_midi_ci::subscription::Subscriber;
/// fn show(s: &Subscriber) -> String { format!("{:?} hears {}", s.muid, s.resource) }
/// ```
#[doc(alias = "midi_ci::Subscription")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Subscriber {
    /// The other device.
    pub muid: Muid,
    /// The id that this device gave the subscription.
    pub subscribe_id: String,
    /// The name of the resource.
    pub resource: String,
    /// Which entry of the resource, or empty.
    pub res_id: String,
}
