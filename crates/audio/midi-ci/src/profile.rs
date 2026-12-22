// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Profiles: which ones a device supports, where, and which are on.
//!
//! A [`Device`](crate::Device) keeps a [`ProfileHost`] for its own profiles and a
//! [`ProfileStates`] for each other device, filled from what that device reports.

use std::collections::BTreeMap;

use crate::{ChannelAddress, ChannelInGroup, MidiCiError, Muid, Profile};

/// How many channels a profile can use at one address, and how many it uses now.
///
/// A profile of a whole group or block uses all of its channels. It counts as 1 when it is
/// supported or on.
/// ```
/// use syrp_midi_ci::profile::SupportedAndActive;
/// let state = SupportedAndActive { supported: 4, active: 0 };
/// assert!(state.is_supported() && !state.is_active());
/// ```
#[doc(alias = "midi_ci::SupportedAndActive")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SupportedAndActive {
    /// The most channels it can use. 0: the profile is not supported.
    pub supported: u16,
    /// The channels it uses. 0: the profile is off.
    pub active: u16,
}

impl SupportedAndActive {
    /// Whether the profile is supported.
    /// ```
    /// assert!(!syrp_midi_ci::profile::SupportedAndActive::default().is_supported());
    /// ```
    #[must_use]
    pub const fn is_supported(self) -> bool {
        self.supported > 0
    }

    /// Whether the profile is on.
    /// ```
    /// assert!(!syrp_midi_ci::profile::SupportedAndActive::default().is_active());
    /// ```
    #[must_use]
    pub const fn is_active(self) -> bool {
        self.active > 0
    }
}

/// A profile at the first channel it uses, or at a whole group or block.
/// ```
/// use syrp_midi_ci::profile::ProfileAtAddress;
/// use syrp_midi_ci::{ChannelAddress, ChannelInGroup, Profile};
/// let address = ChannelAddress::new(0, ChannelInGroup::channel(1)?)?;
/// let piano = ProfileAtAddress { profile: Profile([0x7E, 1, 2, 3, 4]), address };
/// assert_eq!(piano.address.group(), 0);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::ProfileAtAddress")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProfileAtAddress {
    /// The profile.
    pub profile: Profile,
    /// Where it is.
    pub address: ChannelAddress,
}

/// The profiles at one address, in the order of their ids.
/// ```
/// use syrp_midi_ci::profile::ChannelProfileStates;
/// assert_eq!(ChannelProfileStates::default().iter().count(), 0);
/// ```
#[doc(alias = "midi_ci::ChannelProfileStates")]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChannelProfileStates(BTreeMap<Profile, SupportedAndActive>);

impl ChannelProfileStates {
    /// The state of one profile; all zero if it is not supported.
    /// ```
    /// use syrp_midi_ci::{Profile, profile::ChannelProfileStates};
    /// let states = ChannelProfileStates::default();
    /// assert!(!states.get(Profile::default()).is_supported());
    /// ```
    #[must_use]
    pub fn get(&self, profile: Profile) -> SupportedAndActive {
        self.0.get(&profile).copied().unwrap_or_default()
    }

    /// Every supported profile and its state.
    /// ```
    /// use syrp_midi_ci::profile::ChannelProfileStates;
    /// let states = ChannelProfileStates::default();
    /// assert!(states.iter().all(|(_, state)| state.is_supported()));
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (Profile, SupportedAndActive)> + '_ {
        self.0.iter().map(|(&profile, &state)| (profile, state))
    }

    /// The profiles that are on.
    /// ```
    /// use syrp_midi_ci::profile::ChannelProfileStates;
    /// assert_eq!(ChannelProfileStates::default().active().count(), 0);
    /// ```
    #[doc(alias = "getActive")]
    pub fn active(&self) -> impl Iterator<Item = Profile> + '_ {
        self.iter().filter(|(_, s)| s.is_active()).map(|(p, _)| p)
    }

    /// The profiles that are supported and off.
    /// ```
    /// use syrp_midi_ci::profile::ChannelProfileStates;
    /// assert_eq!(ChannelProfileStates::default().inactive().count(), 0);
    /// ```
    #[doc(alias = "getInactive")]
    pub fn inactive(&self) -> impl Iterator<Item = Profile> + '_ {
        self.iter().filter(|(_, s)| !s.is_active()).map(|(p, _)| p)
    }
}

/// The most profiles that are remembered for one other device (Syrp's choice), so that a
/// faulty or hostile one cannot use up the memory.
const MAX_REMOTE_PROFILES: usize = 1024;

/// The profiles of a whole device: at the function block, at its groups and at channels.
/// ```
/// use syrp_midi_ci::profile::ProfileStates;
/// use syrp_midi_ci::{ChannelAddress, ChannelInGroup};
/// let states = ProfileStates::default();
/// let block = ChannelAddress::new(0, ChannelInGroup::WHOLE_BLOCK)?;
/// assert_eq!(states.at(block).active().count(), 0);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::BlockProfileStates")]
#[doc(alias = "midi_ci::GroupProfileStates")]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProfileStates {
    /// Never holds an empty entry.
    addresses: BTreeMap<ChannelAddress, ChannelProfileStates>,
}

impl ProfileStates {
    /// The profiles at one address. The group does not matter for a whole block.
    /// ```
    /// use syrp_midi_ci::profile::ProfileStates;
    /// use syrp_midi_ci::{ChannelAddress, ChannelInGroup};
    /// let group = ChannelAddress::new(2, ChannelInGroup::WHOLE_GROUP)?;
    /// assert_eq!(ProfileStates::default().at(group).iter().count(), 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getStateForDestination")]
    #[must_use]
    pub fn at(&self, address: ChannelAddress) -> &ChannelProfileStates {
        static EMPTY: ChannelProfileStates = ChannelProfileStates(BTreeMap::new());
        self.addresses.get(&place(address)).unwrap_or(&EMPTY)
    }

    /// Every address that has a profile, by group, and within it the channels, the whole
    /// group and the whole block. The whole block is listed under group 0.
    /// ```
    /// use syrp_midi_ci::profile::ProfileStates;
    /// assert_eq!(ProfileStates::default().iter().count(), 0);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (ChannelAddress, &ChannelProfileStates)> {
        self.addresses.iter().map(|(&address, at)| (address, at))
    }

    fn get(&self, at: ProfileAtAddress) -> SupportedAndActive {
        self.at(at.address).get(at.profile)
    }

    /// Stores a state; one that is not supported removes the profile.
    fn set(&mut self, at: ProfileAtAddress, state: SupportedAndActive) {
        let place = place(at.address);
        if state.is_supported() {
            let here = self.addresses.entry(place).or_default();
            here.0.insert(at.profile, state);
        } else if let Some(here) = self.addresses.get_mut(&place) {
            here.0.remove(&at.profile);
            if here.0.is_empty() {
                self.addresses.remove(&place);
            }
        }
    }

    /// Stores what another device reports, if there is room for it.
    fn set_remote(&mut self, at: ProfileAtAddress, state: SupportedAndActive) {
        let len: usize = self.addresses.values().map(|here| here.0.len()).sum();
        if len < MAX_REMOTE_PROFILES || self.get(at).is_supported() {
            self.set(at, state);
        }
    }

    /// Replaces everything at an address with another device's reply. A reply does not say
    /// how many channels a profile uses, so an active one counts as 1 unless more is known.
    pub(crate) fn replied(
        &mut self,
        address: ChannelAddress,
        enabled: &[Profile],
        disabled: &[Profile],
    ) {
        let before = self.addresses.remove(&place(address)).unwrap_or_default();
        for (profiles, on) in [(disabled, false), (enabled, true)] {
            for &profile in profiles {
                let old = before.get(profile);
                let state = SupportedAndActive {
                    supported: old.supported.max(1),
                    active: if on { old.active.max(1) } else { 0 },
                };
                self.set_remote(ProfileAtAddress { profile, address }, state);
            }
        }
    }

    /// Another device added or removed a profile.
    pub(crate) fn presence_reported(&mut self, at: ProfileAtAddress, exists: bool) {
        if exists {
            let mut state = self.get(at);
            state.supported = state.supported.max(1);
            self.set_remote(at, state);
        } else {
            self.set(at, SupportedAndActive::default());
        }
    }

    /// Another device turned a profile on, with `active` channels, or off, with 0.
    pub(crate) fn enablement_reported(&mut self, at: ProfileAtAddress, active: u16) {
        let supported = self.get(at).supported.max(active).max(1);
        self.set_remote(at, SupportedAndActive { supported, active });
    }
}

/// The address under which profiles are stored: a whole block has no group.
fn place(address: ChannelAddress) -> ChannelAddress {
    match address.channel() {
        ChannelInGroup::WHOLE_BLOCK => ChannelAddress::BLOCK,
        _ => address,
    }
}

/// Decides about the requests of other devices for this device's profiles.
/// ```
/// use syrp_midi_ci::profile::{EnablementRequest, ProfileDelegate};
/// /// Never lets a profile be turned off.
/// struct AlwaysOn;
/// impl ProfileDelegate for AlwaysOn {
///     fn enablement_requested(&mut self, request: &EnablementRequest) -> u16 {
///         request.channels.max(request.state.active)
///     }
/// }
/// ```
#[doc(alias = "midi_ci::ProfileDelegate")]
pub trait ProfileDelegate: Send {
    /// Another device asks to turn a profile on or off. Returns how many channels the
    /// profile uses from now on, 0 for off. More than it supports counts as all it supports.
    /// The device then reports the result to everyone.
    ///
    /// By default every request is granted.
    /// ```
    /// use syrp_midi_ci::profile::{EnablementRequest, ProfileDelegate, SupportedAndActive};
    /// # use syrp_midi_ci::{ChannelAddress, Muid, Profile, profile::ProfileAtAddress};
    /// struct Default;
    /// impl ProfileDelegate for Default {}
    /// # let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// # let state = SupportedAndActive { supported: 1, active: 0 };
    /// let request = EnablementRequest { from: Muid::new(1)?, at, state, channels: 1 };
    /// assert_eq!(Default.enablement_requested(&request), 1);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "profileEnablementRequested")]
    fn enablement_requested(&mut self, request: &EnablementRequest) -> u16 {
        request.channels
    }

    /// Another device asks for details of a profile. The profile's specification says what
    /// `target` means and what the 7-bit answer holds. `None`, the default, refuses.
    /// ```
    /// use syrp_midi_ci::profile::{ProfileAtAddress, ProfileDelegate};
    /// struct Tiny;
    /// impl ProfileDelegate for Tiny {
    ///     fn details(&mut self, _: ProfileAtAddress, target: u8) -> Option<Vec<u8>> {
    ///         (target == 0x40).then(|| vec![1])
    ///     }
    /// }
    /// ```
    fn details(&mut self, _at: ProfileAtAddress, _target: u8) -> Option<Vec<u8>> {
        None
    }
}

/// The default answers.
struct Permissive;
impl ProfileDelegate for Permissive {}

/// A request to turn one of this device's profiles on or off.
/// ```
/// use syrp_midi_ci::profile::EnablementRequest;
/// fn turns_off(request: &EnablementRequest) -> bool { request.channels == 0 }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnablementRequest {
    /// The device that asks.
    pub from: Muid,
    /// The profile, which is supported.
    pub at: ProfileAtAddress,
    /// Its state now.
    pub state: SupportedAndActive,
    /// How many channels to use, or 0 to turn the profile off. A request to turn it on with
    /// no channel count, as MIDI-CI 1.1 devices send, arrives as 1.
    pub channels: u16,
}

/// This device's own profiles. [`Device::add_profile`](crate::Device::add_profile) and its
/// neighbours change them, because other devices must be told.
/// ```
/// use syrp_midi_ci::{Device, DeviceOptions};
/// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
/// assert_eq!(device.profile_host().states().iter().count(), 0);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::ProfileHost")]
pub struct ProfileHost {
    pub(crate) states: ProfileStates,
    pub(crate) delegate: Box<dyn ProfileDelegate>,
    /// Whether another device has seen the list of profiles, and so must hear of changes.
    pub(crate) listed: bool,
}

impl ProfileHost {
    pub(crate) fn new() -> Self {
        ProfileHost {
            states: ProfileStates::default(),
            delegate: Box::new(Permissive),
            listed: false,
        }
    }

    /// All profiles and where they are.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, profile::ProfileStates};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.profile_host().states(), &ProfileStates::default());
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getProfileStates")]
    #[must_use]
    pub fn states(&self) -> &ProfileStates {
        &self.states
    }

    /// The state of one profile; all zero if it is not supported there.
    /// ```
    /// use syrp_midi_ci::profile::ProfileAtAddress;
    /// use syrp_midi_ci::{ChannelAddress, Device, DeviceOptions, Profile};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let at = ProfileAtAddress { profile: Profile::default(), address: ChannelAddress::BLOCK };
    /// assert!(!device.profile_host().state(at).is_supported());
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getState")]
    #[must_use]
    pub fn state(&self, at: ProfileAtAddress) -> SupportedAndActive {
        self.states.get(at)
    }

    /// Adds a profile, or changes how many channels it supports. Returns its states before
    /// and after.
    pub(crate) fn add(
        &mut self,
        at: ProfileAtAddress,
        max_channels: u16,
    ) -> Result<[SupportedAndActive; 2], MidiCiError> {
        // The channels follow each other from the address on, over all 16 groups.
        let room = match at.address.channel().channel_number() {
            Some(channel) => 257 - u16::from(at.address.group()) * 16 - u16::from(channel),
            None => 1,
        };
        if !(1..=room).contains(&max_channels) {
            return Err(MidiCiError::ValueOutOfRange);
        }
        let before = self.state(at);
        let after = SupportedAndActive {
            supported: max_channels,
            active: before.active.min(max_channels),
        };
        self.states.set(at, after);
        Ok([before, after])
    }

    /// Removes a profile. Returns its last state, or `None` if it was not supported.
    pub(crate) fn remove(&mut self, at: ProfileAtAddress) -> Option<SupportedAndActive> {
        let before = self.state(at);
        self.states.set(at, SupportedAndActive::default());
        before.is_supported().then_some(before)
    }

    /// Uses up to `channels` channels. Returns the states before and after, or `None` if the
    /// profile is not supported.
    pub(crate) fn enable(
        &mut self,
        at: ProfileAtAddress,
        channels: u16,
    ) -> Option<[SupportedAndActive; 2]> {
        let before = self.state(at);
        let after = SupportedAndActive {
            active: channels.min(before.supported),
            ..before
        };
        self.states.set(at, after);
        before.is_supported().then_some([before, after])
    }
}
