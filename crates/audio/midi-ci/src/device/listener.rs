// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a [`Device`](super::Device) calls: [`Output`] and [`DeviceListener`].

use super::DiscoveredDevice;
use crate::profile::ProfileAtAddress;
use crate::property::PropertySubscriptionHeader;
use crate::subscription::SubscriptionKey;
use crate::{Acknowledgement, ChannelAddress, Muid, PropertyCapabilities};

/// Takes the messages a [`Device`](super::Device) sends. Closures taking the same arguments
/// are outputs too.
/// ```
/// use syrp_midi_ci::Output;
/// let mut cable = Vec::new();
/// let mut output = |_group: u8, payload: &[u8]| cable = payload.to_vec();
/// output.send(0, &[0x7E, 0x7F, 0x0D]);
/// assert_eq!(cable, [0x7E, 0x7F, 0x0D]);
/// ```
pub trait Output: Send {
    /// Sends one whole SysEx payload, without `0xF0` and `0xF7`, on a UMP group (0 to 15).
    /// It must not wait for an answer.
    /// ```
    /// struct Null;
    /// impl syrp_midi_ci::Output for Null {
    ///     fn send(&mut self, _group: u8, _payload: &[u8]) {}
    /// }
    /// ```
    fn send(&mut self, group: u8, payload: &[u8]);
}

impl<F: FnMut(u8, &[u8]) + Send> Output for F {
    fn send(&mut self, group: u8, payload: &[u8]) {
        self(group, payload);
    }
}

/// Hears what a [`Device`](super::Device) learns. Every method does nothing by default. They
/// run on the thread that called the device, before that call returns.
/// ```
/// use syrp_midi_ci::{DeviceListener, DiscoveredDevice};
/// struct Log;
/// impl DeviceListener for Log {
///     fn device_added(&self, device: &DiscoveredDevice) { println!("{:?}", device.muid); }
/// }
/// ```
#[doc(alias = "midi_ci::DeviceListener")]
pub trait DeviceListener: Send + Sync {
    /// Another device was found.
    #[doc(alias = "deviceAdded")]
    fn device_added(&self, _device: &DiscoveredDevice) {}
    /// A device's MUID is no longer valid, or a new discovery started. Forget what you
    /// stored about it.
    #[doc(alias = "deviceRemoved")]
    fn device_removed(&self, _muid: Muid) {}
    /// A device declared other features or limits than before.
    fn device_changed(&self, _device: &DiscoveredDevice) {}
    /// This device has a new MUID, because the old one was in use twice or was invalidated.
    fn muid_changed(&self, _muid: Muid) {}
    /// A device answered [`send_endpoint_inquiry`](super::Device::send_endpoint_inquiry).
    /// The device does not store the answer.
    #[doc(alias = "endpointReceived")]
    fn endpoint_received(&self, _muid: Muid, _status: u8, _data: &[u8]) {}
    /// A device answered [`send_profile_inquiry`](super::Device::send_profile_inquiry).
    /// [`remote_profiles`](super::Device::remote_profiles) has its profiles.
    #[doc(alias = "profileStateReceived")]
    fn profiles_received(&self, _muid: Muid, _address: ChannelAddress) {}
    /// A device added a profile, or removed it.
    #[doc(alias = "profilePresenceChanged")]
    fn profile_presence_changed(&self, _muid: Muid, _at: ProfileAtAddress, _exists: bool) {}
    /// A device turned one of its profiles on or off, or answered such a request. `channels`
    /// is 0 for off, and 1 for a whole group or block.
    #[doc(alias = "profileEnablementChanged")]
    fn profile_enablement_changed(&self, _muid: Muid, _at: ProfileAtAddress, _channels: u16) {}
    /// A device answered
    /// [`send_profile_details_inquiry`](super::Device::send_profile_details_inquiry).
    #[doc(alias = "profileDetailsReceived")]
    fn profile_details_received(
        &self,
        _muid: Muid,
        _at: ProfileAtAddress,
        _target: u8,
        _data: &[u8],
    ) {
    }
    /// A device sent data for one of this device's profiles, or from one of its own. The
    /// profile's specification says how to tell which.
    #[doc(alias = "profileSpecificDataReceived")]
    fn profile_data_received(&self, _muid: Muid, _at: ProfileAtAddress, _data: &[u8]) {}
    /// A device told its property exchange limits.
    #[doc(alias = "propertyExchangeCapabilitiesReceived")]
    fn property_capabilities_received(&self, _muid: Muid, _limits: PropertyCapabilities) {}
    /// A device accepted a subscription, and gave it this id, or it ended: the device refused
    /// it, ended it or is gone. [`end_subscription`](super::Device::end_subscription) does not
    /// cause this.
    #[doc(alias = "propertySubscriptionChanged")]
    fn subscription_changed(&self, _key: SubscriptionKey, _subscribe_id: Option<&str>) {}
    /// A resource that this device subscribed to has changed. The header's command says what
    /// `data` holds. After
    /// [`SubscriptionCommand::Notify`](crate::property::SubscriptionCommand::Notify) it is
    /// empty, and [`get_property`](super::Device::get_property) must fetch the resource.
    #[doc(alias = "propertySubscriptionDataReceived")]
    fn subscription_data_received(
        &self,
        _key: SubscriptionKey,
        _header: &PropertySubscriptionHeader,
        _data: &[u8],
    ) {
    }
    /// A device refused or could not read a message.
    #[doc(alias = "messageNotAcknowledged")]
    fn nak_received(&self, _muid: Muid, _nak: &Acknowledgement) {}
}
