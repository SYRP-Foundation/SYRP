// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The manager's settings as XML, to save them between runs.
//!
//! ```xml
//! <AudioDevices type="ALSA" device="alsa:hw:USB" name="USB Interface" sampleRate="48000"
//!               bufferSize="128" inputs="0011" outputs="11">
//!   <MidiInput device="alsa:Keys"/>
//!   <MidiOutput device="alsa:Synth"/>
//! </AudioDevices>
//! ```
//! `inputs` and `outputs` have a digit for each channel, channel 0 first, and 1 is on. Without
//! `type`, no audio settings were chosen; without `device`, no audio device was. Unknown
//! attributes and elements are ignored, so that later versions can add some.

use syrp_device_api::{ChannelMask, DeviceId};
use syrp_loop_api::MessageThread;
use syrp_var::XmlElement;

use crate::{AudioDeviceManager, DeviceSetup, DevicesError};

const ROOT: &str = "AudioDevices";
const MIDI_INPUT: &str = "MidiInput";
const MIDI_OUTPUT: &str = "MidiOutput";

/// A device setup together with the names of the type and the device it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Choice {
    pub(crate) ty: String,
    /// Finds the device if its id has changed. Empty without a device.
    pub(crate) device_name: String,
    pub(crate) setup: DeviceSetup,
}

/// What the user chose.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct SavedState {
    pub(crate) audio: Option<Choice>,
    pub(crate) midi_inputs: Vec<DeviceId>,
    pub(crate) midi_output: Option<DeviceId>,
}

impl SavedState {
    fn to_xml(&self) -> XmlElement {
        let mut root = element(ROOT);
        if let Some(Choice {
            ty,
            device_name,
            setup,
        }) = &self.audio
        {
            set(&mut root, "type", ty);
            if let Some(id) = setup.device() {
                set(&mut root, "device", id.as_str());
                set(&mut root, "name", device_name);
                set(&mut root, "sampleRate", &setup.sample_rate().to_string());
                set(&mut root, "bufferSize", &setup.buffer_size().to_string());
                for (name, mask) in [("inputs", setup.inputs()), ("outputs", setup.outputs())] {
                    if let Some(mask) = mask {
                        set(&mut root, name, &digits(mask));
                    }
                }
            }
        }
        let inputs = self.midi_inputs.iter().map(|id| (MIDI_INPUT, id));
        let output = self.midi_output.iter().map(|id| (MIDI_OUTPUT, id));
        for (tag, id) in inputs.chain(output) {
            let mut port = element(tag);
            set(&mut port, "device", id.as_str());
            root.add_child_element(port);
        }
        root
    }

    pub(crate) fn from_xml(root: &XmlElement) -> Result<Self, DevicesError> {
        if !root.has_tag_name(ROOT) {
            return Err(invalid("the root element is not AudioDevices"));
        }
        let mut state = SavedState::default();
        if let Some(ty) = root.string_attribute("type") {
            state.audio = Some(Choice {
                ty: ty.to_owned(),
                device_name: root.string_attribute_or("name", "").to_owned(),
                setup: setup_from(root)?,
            });
        }
        for port in root.child_elements() {
            let id = || {
                let id = port.string_attribute("device").map(DeviceId::new);
                id.ok_or(invalid("a MIDI port has no device attribute"))
            };
            match port.tag_name() {
                MIDI_INPUT => state.midi_inputs.push(id()?),
                MIDI_OUTPUT => state.midi_output = Some(id()?),
                _ => {}
            }
        }
        Ok(state)
    }
}

fn setup_from(root: &XmlElement) -> Result<DeviceSetup, DevicesError> {
    let Some(id) = root.string_attribute("device") else {
        return Ok(DeviceSetup::default());
    };
    let mut setup = DeviceSetup::new(DeviceId::new(id));
    if let Some(rate) = root.string_attribute("sampleRate") {
        let rate = rate.parse().ok();
        let rate = rate.filter(|rate: &f64| rate.is_finite() && *rate >= 0.0);
        setup = setup.with_sample_rate(rate.ok_or(invalid("sampleRate is not a sample rate"))?);
    }
    if let Some(size) = root.string_attribute("bufferSize") {
        let size = size.parse();
        setup = setup.with_buffer_size(size.map_err(|_| invalid("bufferSize is not a number"))?);
    }
    if let Some(digits) = root.string_attribute("inputs") {
        let mask = mask(digits).ok_or(invalid("inputs is not a list of 0 and 1"))?;
        setup = setup.with_inputs(mask);
    }
    if let Some(digits) = root.string_attribute("outputs") {
        let mask = mask(digits).ok_or(invalid("outputs is not a list of 0 and 1"))?;
        setup = setup.with_outputs(mask);
    }
    Ok(setup)
}

fn invalid(reason: &'static str) -> DevicesError {
    DevicesError::InvalidState { reason }
}

fn element(tag: &str) -> XmlElement {
    XmlElement::new(tag).expect("the tag names here are valid")
}

fn set(element: &mut XmlElement, name: &str, value: &str) {
    let set = element.set_attribute(name, value);
    set.expect("the attribute names here are valid");
}

fn digits(mask: ChannelMask) -> String {
    let digit = |channel| if mask.contains(channel) { '1' } else { '0' };
    (0..mask.span()).map(digit).collect()
}

fn mask(digits: &str) -> Option<ChannelMask> {
    let mut mask = ChannelMask::first(0);
    for (channel, digit) in (0..).zip(digits.chars()) {
        mask = match digit {
            '1' if channel < ChannelMask::MAX_CHANNELS => mask.with(channel),
            '0' => mask,
            _ => return None,
        };
    }
    Some(mask)
}

/// Saving the settings.
impl AudioDeviceManager {
    /// The settings the user chose, for [`initialise`](Self::initialise) to restore in a later
    /// run: the last audio device and settings set with `treat_as_chosen`, the enabled MIDI
    /// inputs and the default MIDI output. `None` if none of these has been set.
    ///
    /// Settings that `initialise` restored count as chosen, even while their device is missing
    /// and another one is open.
    /// ```
    /// use syrp_device_api::fake::{FakeAudioDeviceType, FakeAudioSpec};
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// # let backend = FakeAudioDeviceType::new();
    /// # backend.add_device(FakeAudioSpec::new("Built-in", 0, 2));
    /// # manager.add_device_type(mt, Box::new(backend))?;
    /// manager.initialise(mt, 0, 2, None, true, None, None)?;
    /// assert!(manager.create_state_xml(mt).is_none()); // all defaults
    ///
    /// let setup = manager.audio_device_setup(mt).with_buffer_size(64);
    /// manager.set_audio_device_setup(mt, &setup, true)?;
    /// let saved = manager.create_state_xml(mt).unwrap();
    /// // In the next run:
    /// manager.initialise(mt, 0, 2, Some(&saved), true, None, None)?;
    /// assert_eq!(manager.audio_device_setup(mt), setup);
    /// # Ok::<(), syrp_devices::DevicesError>(()) }).unwrap();
    /// ```
    #[doc(alias = "createStateXml")]
    #[must_use]
    pub fn create_state_xml(&self, _mt: &MessageThread<'_>) -> Option<XmlElement> {
        let state = self.shared.state.borrow();
        let (midi_inputs, midi_output) = state.midi.wanted();
        let saved = SavedState {
            audio: state.chosen.clone(),
            midi_inputs,
            midi_output,
        };
        (saved != SavedState::default()).then(|| saved.to_xml())
    }
}
