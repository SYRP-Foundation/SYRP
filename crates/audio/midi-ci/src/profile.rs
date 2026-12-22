// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Profiles: which ones a device supports, where, and which are on.
//!
//! These are the types that describe the state of a profile.

use std::collections::BTreeMap;

use crate::{ChannelAddress, Profile};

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
