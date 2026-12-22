// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Open UMP ports and virtual UMP endpoints.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use syrp_midi::UmpPacket;

use crate::services::{InputPort, Link, Listener};
use crate::{UmpEndpointInfo, WindowsMidiError};

/// Receives the packets of a [`UmpInput`] or [`VirtualUmpEndpoint`] on a thread of Windows MIDI
/// Services, each with its arrival time in performance-counter seconds.
/// ```
/// # #[cfg(windows)]
/// let _print: Box<syrp_midi_windows::UmpInputCallback> =
///     Box::new(|packet, seconds| println!("{seconds}: {packet:?}"));
/// ```
pub type UmpInputCallback = dyn FnMut(&UmpPacket, f64) + Send;

pub(crate) struct UmpListener(pub(crate) Box<UmpInputCallback>);

impl Listener for UmpListener {
    fn reset(&mut self) {}

    fn receive(&mut self, mut words: &[u32], seconds: f64) {
        // Words after a malformed packet are ignored, as its length cannot be trusted.
        while let Ok((packet, rest)) = UmpPacket::read(words) {
            (self.0)(&packet, seconds);
            words = rest;
        }
    }
}

/// An open UMP input. Dropping it closes it. Made by
/// [`MidiServicesDeviceType::open_ump_input`](crate::MidiServicesDeviceType::open_ump_input).
/// ```
/// # #[cfg(windows)]
/// fn listen(mut input: syrp_midi_windows::UmpInput) {
///     input.start().unwrap();
///     std::thread::sleep(std::time::Duration::from_secs(1));
///     input.stop();
/// }
/// ```
pub struct UmpInput {
    pub(crate) info: UmpEndpointInfo,
    pub(crate) port: InputPort,
}

impl UmpInput {
    /// The endpoint, as it was when the input was opened.
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(input: &syrp_midi_windows::UmpInput) {
    /// println!("{}", input.info().name());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Starts delivering packets to the callback.
    ///
    /// # Errors
    /// [`WindowsMidiError::PortRemoved`] if the endpoint has gone.
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(input: &mut syrp_midi_windows::UmpInput) {
    /// input.start().unwrap();
    /// # }
    /// ```
    pub fn start(&mut self) -> Result<(), WindowsMidiError> {
        self.port.start()
    }

    /// Stops delivery; packets arriving while stopped are discarded.
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(input: &mut syrp_midi_windows::UmpInput) {
    /// input.stop();
    /// # }
    /// ```
    pub fn stop(&mut self) {
        self.port.stop();
    }
}

/// An open UMP output. Dropping it closes it. Made by
/// [`MidiServicesDeviceType::open_ump_output`](crate::MidiServicesDeviceType::open_ump_output).
/// ```
/// # #[cfg(windows)]
/// fn play(mut output: syrp_midi_windows::UmpOutput) {
///     let note = syrp_midi::UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap();
///     output.send(&note).unwrap();
/// }
/// ```
pub struct UmpOutput {
    pub(crate) info: UmpEndpointInfo,
    pub(crate) link: Arc<Link>,
    pub(crate) removed: Arc<AtomicBool>,
}

impl UmpOutput {
    /// The endpoint, as it was when the output was opened.
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(output: &syrp_midi_windows::UmpOutput) {
    /// println!("{}", output.info().name());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Sends one packet now, unchanged.
    ///
    /// # Errors
    /// [`WindowsMidiError::PortRemoved`] if the endpoint has gone, or
    /// [`WindowsMidiError::System`].
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(output: &mut syrp_midi_windows::UmpOutput) {
    /// output.send(&syrp_midi::UmpPacket::noop()).unwrap();
    /// # }
    /// ```
    pub fn send(&mut self, packet: &UmpPacket) -> Result<(), WindowsMidiError> {
        if self.removed.load(Ordering::Acquire) {
            return Err(WindowsMidiError::PortRemoved);
        }
        self.link.send(packet.words())
    }
}

/// A UMP endpoint this program offers to others. Dropping it removes it. Made by
/// [`MidiServicesDeviceType::create_virtual_ump_endpoint`](crate::MidiServicesDeviceType::create_virtual_ump_endpoint).
/// ```
/// # #[cfg(windows)]
/// fn announce(endpoint: &mut syrp_midi_windows::VirtualUmpEndpoint) {
///     let note = syrp_midi::UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap();
///     endpoint.send(&note).unwrap();
/// }
/// ```
pub struct VirtualUmpEndpoint {
    pub(crate) info: UmpEndpointInfo,
    pub(crate) port: InputPort,
}

impl VirtualUmpEndpoint {
    /// The endpoint, with the id other programs open it by.
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(endpoint: &syrp_midi_windows::VirtualUmpEndpoint) {
    /// println!("{}", endpoint.info().id());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Sends one packet, unchanged, to every program that is listening.
    ///
    /// # Errors
    /// [`WindowsMidiError::System`].
    /// ```
    /// # #[cfg(windows)]
    /// # fn f(endpoint: &mut syrp_midi_windows::VirtualUmpEndpoint) {
    /// endpoint.send(&syrp_midi::UmpPacket::noop()).unwrap();
    /// # }
    /// ```
    pub fn send(&mut self, packet: &UmpPacket) -> Result<(), WindowsMidiError> {
        self.port.link().send(packet.words())
    }
}
