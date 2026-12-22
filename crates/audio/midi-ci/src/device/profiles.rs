// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The part of [`Device`] that deals with profiles.

use super::{Device, Sender, nak};
use crate::profile::{
    EnablementRequest, ProfileAtAddress, ProfileDelegate, ProfileHost, ProfileStates,
    SupportedAndActive,
};
use crate::{ChannelAddress, ChannelInGroup, DeviceFeatures, Message, MidiCiError, Muid, Profile};

/// This device's own profiles.
impl Device {
    /// This device's profiles and their states.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.profile_host().states().iter().count(), 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getProfileHost")]
    #[must_use]
    pub fn profile_host(&self) -> &ProfileHost {
        &self.profiles
    }

    /// Lets `delegate` decide about the requests of other devices. Without one, every request
    /// to turn a profile on or off is granted.
    /// ```
    /// use syrp_midi_ci::profile::{EnablementRequest, ProfileDelegate};
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// struct Fixed;
    /// impl ProfileDelegate for Fixed {
    ///     fn enablement_requested(&mut self, request: &EnablementRequest) -> u16 {
    ///         request.state.active
    ///     }
    /// }
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// device.set_profile_delegate(Box::new(Fixed));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn set_profile_delegate(&mut self, delegate: Box<dyn ProfileDelegate>) {
        self.profiles.delegate = delegate;
    }

    /// Supports a profile, switched off, on up to `max_channels` channels from its address on.
    /// For a whole group or block that number is 1. On a profile that is already supported
    /// this changes the number, and an active one gives up the channels above it.
    ///
    /// Other devices are told if one of them has asked for the profiles before.
    ///
    /// [`MidiCiError::FeatureDisabled`] without [`DeviceFeatures::PROFILES`] in the options,
    /// and [`MidiCiError::ValueOutOfRange`] when that many channels do not fit.
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::*;
    /// let options = DeviceOptions { features: DeviceFeatures::PROFILES, ..Default::default() };
    /// let mut device = Device::new(options, |_: u8, _: &[u8]| {})?;
    /// let address = ChannelAddress::new(0, ChannelInGroup::channel(1)?)?;
    /// let mpe = ProfileAtAddress { profile: Profile([0x7E, 0x31, 0, 1, 0]), address };
    /// device.add_profile(mpe, 16)?;
    /// device.set_profile_enablement(mpe, 5)?;
    /// assert_eq!(device.profile_host().state(mpe).active, 5);
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "addProfile")]
    pub fn add_profile(
        &mut self,
        at: ProfileAtAddress,
        max_channels: u16,
    ) -> Result<(), MidiCiError> {
        if !self.options.features.contains(DeviceFeatures::PROFILES) {
            return Err(MidiCiError::FeatureDisabled);
        }
        crate::encoding::check_7bit(&at.profile.0, MidiCiError::ValueOutOfRange)?;
        let [before, after] = self.profiles.add(at, max_channels)?;
        if !before.is_supported() && self.profiles.listed {
            let profile = at.profile;
            self.report(at.address, &Message::ProfileAdded { profile });
        }
        if before.active != after.active {
            self.report_enablement(at, before, after);
        }
        Ok(())
    }

    /// No longer supports a profile. Returns whether it was supported. An active one is
    /// reported as off first.
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, Profile};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// assert!(!device.remove_profile(at));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "removeProfile")]
    pub fn remove_profile(&mut self, at: ProfileAtAddress) -> bool {
        let Some(before) = self.profiles.remove(at) else {
            return false;
        };
        if before.is_active() {
            self.report_enablement(at, before, SupportedAndActive::default());
        }
        if self.profiles.listed {
            let profile = at.profile;
            self.report(at.address, &Message::ProfileRemoved { profile });
        }
        true
    }

    /// Turns a profile on, with up to `channels` channels, or off, with 0. Any number above 0
    /// turns on a profile of a whole group or block. Other devices are told of a change.
    ///
    /// [`MidiCiError::UnknownProfile`] when the profile was not added.
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, MidiCiError, Profile};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// assert_eq!(device.set_profile_enablement(at, 1), Err(MidiCiError::UnknownProfile));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "setProfileEnablement")]
    pub fn set_profile_enablement(
        &mut self,
        at: ProfileAtAddress,
        channels: u16,
    ) -> Result<(), MidiCiError> {
        let states = self.profiles.enable(at, channels);
        let [before, after] = states.ok_or(MidiCiError::UnknownProfile)?;
        if before != after {
            self.report_enablement(at, before, after);
        }
        Ok(())
    }

    /// Tells everyone about this device's profiles at `address`.
    fn report(&mut self, address: ChannelAddress, message: &Message) {
        let group = self.group_of(address, self.options.group);
        self.broadcast(group, address.channel(), message);
    }

    /// Tells everyone that a profile is on or off.
    fn report_enablement(
        &mut self,
        at: ProfileAtAddress,
        before: SupportedAndActive,
        after: SupportedAndActive,
    ) {
        let profile = at.profile;
        // A whole group or block has no number of channels.
        let count = |state: SupportedAndActive| {
            let channel = at.address.channel().channel_number();
            channel.map_or(0, |_| state.active)
        };
        let message = if after.is_active() {
            let channels = count(after);
            Message::ProfileEnabled { profile, channels }
        } else {
            let channels = count(before);
            Message::ProfileDisabled { profile, channels }
        };
        self.report(at.address, &message);
    }

    /// The UMP group for a message about `address`: any group of the block will do for the
    /// whole block, so it is `of_block`.
    fn group_of(&self, address: ChannelAddress, of_block: u8) -> u8 {
        match address.channel() {
            ChannelInGroup::WHOLE_BLOCK => of_block,
            _ => address.group(),
        }
    }
}

/// The profiles of other devices.
impl Device {
    /// What another device has reported about its profiles, or `None` if it is unknown. It
    /// reports the profiles at an address only after
    /// [`send_profile_inquiry`](Self::send_profile_inquiry).
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, Muid};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.remote_profiles(Muid::new(1)?), None);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getProfileStateForMuid")]
    #[must_use]
    pub fn remote_profiles(&self, muid: Muid) -> Option<&ProfileStates> {
        self.known.get(&muid).map(|known| &known.profiles)
    }

    /// Asks a device for its profiles at one address.
    /// [`DeviceListener::profiles_received`](crate::DeviceListener::profiles_received) hears
    /// the answer, and [`remote_profiles`](Self::remote_profiles) keeps it.
    ///
    /// [`MidiCiError::UnknownDevice`] when no such device was found.
    /// ```
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, MidiCiError, Muid};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let result = device.send_profile_inquiry(Muid::new(1)?, ChannelAddress::BLOCK);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendProfileInquiry")]
    pub fn send_profile_inquiry(
        &mut self,
        muid: Muid,
        address: ChannelAddress,
    ) -> Result<(), MidiCiError> {
        self.ask(muid, address, &Message::ProfileInquiry)
    }

    /// Asks a device to turn a profile on, with `channels` channels. The number has no meaning
    /// for a whole group or block. The device then reports what it did, which may be less.
    ///
    /// Fails like [`send_profile_inquiry`](Self::send_profile_inquiry).
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, MidiCiError, Muid, Profile};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// let result = device.request_profile_on(Muid::new(1)?, at, 1);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendProfileEnablement")]
    pub fn request_profile_on(
        &mut self,
        muid: Muid,
        at: ProfileAtAddress,
        channels: u16,
    ) -> Result<(), MidiCiError> {
        let profile = at.profile;
        let channels = match at.address.channel().channel_number() {
            Some(_) => channels.max(1),
            None => 0,
        };
        self.ask(muid, at.address, &Message::ProfileOn { profile, channels })
    }

    /// Asks a device to turn a profile off.
    ///
    /// Fails like [`send_profile_inquiry`](Self::send_profile_inquiry).
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, MidiCiError, Muid, Profile};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// let result = device.request_profile_off(Muid::new(1)?, at);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendProfileEnablement")]
    pub fn request_profile_off(
        &mut self,
        muid: Muid,
        at: ProfileAtAddress,
    ) -> Result<(), MidiCiError> {
        let profile = at.profile;
        self.ask(muid, at.address, &Message::ProfileOff { profile })
    }

    /// Asks a device for details of a profile. The profile's specification says which
    /// `target` numbers there are.
    /// [`DeviceListener::profile_details_received`](crate::DeviceListener::profile_details_received)
    /// hears the answer.
    ///
    /// Fails like [`send_profile_inquiry`](Self::send_profile_inquiry).
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, MidiCiError, Muid, Profile};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// let result = device.send_profile_details_inquiry(Muid::new(1)?, at, 0);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendProfileDetailsInquiry")]
    pub fn send_profile_details_inquiry(
        &mut self,
        muid: Muid,
        at: ProfileAtAddress,
        target: u8,
    ) -> Result<(), MidiCiError> {
        let profile = at.profile;
        let message = Message::ProfileDetailsInquiry { profile, target };
        self.ask(muid, at.address, &message)
    }

    /// Sends 7-bit data that the profile's specification defines, to a device's profile or
    /// from one of this device's own.
    ///
    /// Fails like [`send_profile_inquiry`](Self::send_profile_inquiry), and with
    /// [`MidiCiError::MessageTooLarge`] when the device does not take that much.
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, MidiCiError, Muid, Profile};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// let result = device.send_profile_specific_data(Muid::new(1)?, at, &[1, 2]);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendProfileSpecificData")]
    pub fn send_profile_specific_data(
        &mut self,
        muid: Muid,
        at: ProfileAtAddress,
        data: &[u8],
    ) -> Result<(), MidiCiError> {
        let (profile, data) = (at.profile, data.to_vec());
        let message = Message::ProfileSpecificData { profile, data };
        self.ask(muid, at.address, &message)
    }

    fn ask(
        &mut self,
        muid: Muid,
        address: ChannelAddress,
        message: &Message,
    ) -> Result<(), MidiCiError> {
        let device = self.device(muid).ok_or(MidiCiError::UnknownDevice)?;
        let group = self.group_of(address, device.group);
        self.send(group, address.channel(), muid, message)
    }
}

/// Received messages.
impl Device {
    /// Handles what a device says about its own profiles, to everyone or only to this device.
    /// Returns any other message.
    pub(super) fn handle_profile_report(
        &mut self,
        from: &Sender<'_>,
        message: Message,
    ) -> Option<Message> {
        let (muid, address) = (from.header.source, from.address());
        let at = |profile| ProfileAtAddress { profile, address };
        match message {
            Message::ProfileAdded { profile } => self.presence_reported(muid, at(profile), true),
            Message::ProfileRemoved { profile } => self.presence_reported(muid, at(profile), false),
            // Whole groups and blocks, and version 1, have no channel count.
            Message::ProfileEnabled { profile, channels } => {
                self.enablement_reported(muid, at(profile), channels.max(1));
            }
            Message::ProfileDisabled { profile, .. } => {
                self.enablement_reported(muid, at(profile), 0);
            }
            Message::ProfileSpecificData { profile, data } => {
                self.notify(|l| l.profile_data_received(muid, at(profile), &data));
            }
            other => return Some(other),
        }
        None
    }

    fn presence_reported(&mut self, muid: Muid, at: ProfileAtAddress, exists: bool) {
        if let Some(known) = self.known.get_mut(&muid) {
            known.profiles.presence_reported(at, exists);
            self.notify(|l| l.profile_presence_changed(muid, at, exists));
        }
    }

    fn enablement_reported(&mut self, muid: Muid, at: ProfileAtAddress, active: u16) {
        if let Some(known) = self.known.get_mut(&muid) {
            known.profiles.enablement_reported(at, active);
            self.notify(|l| l.profile_enablement_changed(muid, at, active));
        }
    }

    /// Handles a profile message to this device alone. Returns any other message.
    pub(super) fn handle_profile_message(
        &mut self,
        from: &Sender<'_>,
        message: Message,
    ) -> Option<Message> {
        let (muid, address) = (from.header.source, from.address());
        let at = |profile| ProfileAtAddress { profile, address };
        let supported = self.options.features.contains(DeviceFeatures::PROFILES);
        match message {
            Message::ProfileInquiryReply { enabled, disabled } => {
                if let Some(known) = self.known.get_mut(&muid) {
                    known.profiles.replied(address, &enabled, &disabled);
                    self.notify(|l| l.profiles_received(muid, address));
                }
            }
            Message::ProfileDetailsReply {
                profile,
                target,
                data,
            } => self.notify(|l| l.profile_details_received(muid, at(profile), target, &data)),
            // Without the feature, the requests below are refused like unknown messages.
            Message::ProfileInquiry if supported => {
                self.profiles.listed = true;
                let here = self.profiles.states.at(address);
                let reply = Message::ProfileInquiryReply {
                    enabled: here.active().collect(),
                    disabled: here.inactive().collect(),
                };
                self.reply(from, &reply);
            }
            Message::ProfileOn { profile, channels } if supported => {
                self.enablement_requested(from, profile, channels.max(1));
            }
            Message::ProfileOff { profile } if supported => {
                self.enablement_requested(from, profile, 0);
            }
            Message::ProfileDetailsInquiry { profile, target } if supported => {
                if !self.profiles.state(at(profile)).is_supported() {
                    self.send_nak(from, nak::PROFILE_NOT_SUPPORTED);
                } else if let Some(data) = self.profiles.delegate.details(at(profile), target) {
                    let reply = Message::ProfileDetailsReply {
                        profile,
                        target,
                        data,
                    };
                    self.reply(from, &reply);
                } else {
                    self.send_nak(from, nak::REFUSED);
                }
            }
            other => return Some(other),
        }
        None
    }

    fn enablement_requested(&mut self, from: &Sender<'_>, profile: Profile, channels: u16) {
        let address = from.address();
        let at = ProfileAtAddress { profile, address };
        let request = EnablementRequest {
            from: from.header.source,
            at,
            state: self.profiles.state(at),
            channels,
        };
        if !request.state.is_supported() {
            self.send_nak(from, nak::PROFILE_NOT_SUPPORTED);
            return;
        }
        let channels = self.profiles.delegate.enablement_requested(&request);
        // The report is also the answer, so it goes out even if nothing changed.
        if let Some([before, after]) = self.profiles.enable(at, channels) {
            self.report_enablement(at, before, after);
        }
    }
}
