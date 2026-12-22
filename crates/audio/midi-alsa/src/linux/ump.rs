// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI 2.0 devices of the kernel.

use std::ffi::{CString, c_int, c_uint};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::ThreadId;

use alsa_sys as alsa;
use syrp_device_api::{DeviceError, DeviceId};
use syrp_midi::UmpPacket;
use syrp_thread::current_thread_id;

use super::api::{UMP, UmpApi, VIRTUAL};
use super::{AlsaMidiDeviceType, Info, Receiver, check, monotonic_seconds, owned_text, receive};
use crate::AlsaMidiError;
use crate::backend::{EAGAIN, EINTR, ENOMEM, lock, send_when_free};
use crate::ports::ump_device_id;
use crate::ump::{
    PacketReader, UmpDeviceIdentity, UmpDirection, UmpEndpointDetails, UmpEndpointInfo,
    UmpFunctionBlock, UmpProtocol,
};

/// The size asked for the kernel's buffer of each open direction, in bytes.
const KERNEL_BUFFER: usize = 64 * 1024;

pub(super) type EndpointInfo = Info<alsa::snd_ump_endpoint_info_t>;
pub(super) type BlockInfo = Info<alsa::snd_ump_block_info_t>;

/// Receives the packets of a [`UmpInput`] or [`VirtualUmpEndpoint`](super::VirtualUmpEndpoint) on a thread of the backend,
/// each with its arrival time in seconds on `CLOCK_MONOTONIC`.
/// ```
/// let _print: Box<syrp_midi_alsa::UmpInputCallback> =
///     Box::new(|packet, time| println!("{time}: {:08X?}", packet.words()));
/// ```
pub type UmpInputCallback = dyn FnMut(&UmpPacket, f64) + Send;

/// The receiving end of an input or a virtual endpoint.
pub(super) struct Sink {
    pub(super) started: AtomicBool,
    gone: AtomicBool,
    thread: OnceLock<ThreadId>,
    /// Held while the callback runs.
    receiver: Mutex<(PacketReader, Box<UmpInputCallback>)>,
}

impl Sink {
    pub(super) fn new(callback: Box<UmpInputCallback>) -> Arc<Self> {
        Arc::new(Sink {
            started: AtomicBool::new(false),
            gone: AtomicBool::new(false),
            thread: OnceLock::new(),
            receiver: Mutex::new((PacketReader::default(), callback)),
        })
    }

    pub(super) fn receive(&self, words: &[u32]) {
        self.thread.get_or_init(current_thread_id);
        let mut receiver = lock(&self.receiver);
        let (reader, callback) = &mut *receiver;
        let time = monotonic_seconds();
        let started = || self.started.load(Ordering::Acquire);
        // The packets are read even when stopped, to stay in step with their boundaries. A
        // malformed one has been dropped; there is nowhere to report it.
        let result = catch_unwind(AssertUnwindSafe(|| {
            reader.feed(words, |packet| {
                if started() {
                    callback(packet, time);
                }
            })
        }));
        if result.is_err() {
            *reader = PacketReader::default();
            self.stop_delivery();
        }
    }

    fn stop_delivery(&self) {
        self.started.store(false, Ordering::Release);
    }

    /// Stops delivery and waits for a running callback, unless this is that callback.
    pub(super) fn stop(&self) {
        self.stop_delivery();
        if self.thread.get() != Some(&current_thread_id()) {
            drop(lock(&self.receiver));
        }
    }
}

/// One open direction of a kernel UMP device.
struct Device {
    api: &'static UmpApi,
    ump: NonNull<alsa::snd_ump_t>,
}

// SAFETY: alsa-lib does not tie the handle to the thread that opened it. `Device` is not `Sync`
// and each is owned by one thread or port at a time, so calls never overlap.
unsafe impl Send for Device {}

impl Device {
    /// Opens device `hw:<card>,<device>`, not blocking.
    fn open(
        api: &'static UmpApi,
        (card, device): (c_int, c_int),
        input: bool,
    ) -> Result<Self, i32> {
        let name = CString::new(format!("hw:{card},{device}")).unwrap_or_default();
        let mut ump = ptr::null_mut();
        let (receive, send) = if input {
            (&raw mut ump, ptr::null_mut())
        } else {
            (ptr::null_mut(), &raw mut ump)
        };
        let mode = alsa::SND_RAWMIDI_NONBLOCK as c_int;
        // SAFETY: one of the two is a valid place for a handle, the other is null, which asks
        // for no handle; the name is a C string.
        check(unsafe { (api.snd_ump_open)(receive, send, name.as_ptr(), mode) })?;
        let ump = NonNull::new(ump).ok_or(-ENOMEM)?;
        let mut device = Device { api, ump };
        // A refusal leaves the default size, which works for all but large bursts.
        let _ = device.grow_buffer();
        Ok(device)
    }

    /// Asks the kernel for a buffer of [`KERNEL_BUFFER`] bytes. When the default 4 KiB overflow
    /// on input, the kernel drops words without regard to packets.
    fn grow_buffer(&mut self) -> Result<(), i32> {
        // SAFETY: alsa-lib documents these two as a pair.
        let params = unsafe {
            Info::new(
                alsa::snd_rawmidi_params_malloc,
                alsa::snd_rawmidi_params_free,
            )
        }?;
        // SAFETY: the handle is open and `params` is a live container.
        check(unsafe {
            (self.api.snd_ump_rawmidi_params_current)(self.ump.as_ptr(), params.get())
        })?;
        // SAFETY: the handle is open, so it has a raw MIDI handle, and `params` is live.
        check(unsafe {
            alsa::snd_rawmidi_params_set_buffer_size(
                (self.api.snd_ump_rawmidi)(self.ump.as_ptr()),
                params.get(),
                KERNEL_BUFFER,
            )
        })?;
        // SAFETY: the handle is open and `params` is a live container.
        check(unsafe { (self.api.snd_ump_rawmidi_params)(self.ump.as_ptr(), params.get()) })
            .map(drop)
    }

    fn poll_fds(&self) -> Result<Vec<libc::pollfd>, i32> {
        // SAFETY: the handle is open.
        let count = check(unsafe { (self.api.snd_ump_poll_descriptors_count)(self.ump.as_ptr()) })?;
        let empty = libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        };
        let mut fds = vec![empty; count as usize];
        // SAFETY: the handle is open and `fds` has room for the `count` entries announced.
        let filled = check(unsafe {
            (self.api.snd_ump_poll_descriptors)(
                self.ump.as_ptr(),
                fds.as_mut_ptr(),
                count as c_uint,
            )
        })?;
        fds.truncate(filled as usize);
        Ok(fds)
    }

    /// Reads what has arrived, up to the size of `words`.
    fn read<'a>(&mut self, words: &'a mut [u32]) -> Result<&'a [u32], i32> {
        // SAFETY: the handle is open and the buffer is valid for writes of its size.
        let size = unsafe {
            (self.api.snd_ump_read)(
                self.ump.as_ptr(),
                words.as_mut_ptr().cast(),
                size_of_val(words),
            )
        };
        match i32::try_from(size).unwrap_or(0) {
            error if error == -EAGAIN || error == -EINTR => Ok(&[]),
            error @ ..0 => Err(error),
            // The kernel transfers whole words.
            size => Ok(&words[..size as usize / size_of::<u32>()]),
        }
    }

    /// Writes a packet, or returns the error with how many words were written before it.
    fn write(&mut self, words: &[u32]) -> Result<usize, i32> {
        // SAFETY: the handle is open and the buffer is valid for reads of its size.
        let size = unsafe {
            (self.api.snd_ump_write)(self.ump.as_ptr(), words.as_ptr().cast(), size_of_val(words))
        };
        let size = check(i32::try_from(size).unwrap_or(0))?;
        Ok(size as usize / size_of::<u32>())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the handle is open and closed only here. There is nothing to do on an error.
        let _ = unsafe { (self.api.snd_ump_close)(self.ump.as_ptr()) };
    }
}

/// An open UMP input. Dropping it closes it. Made by [`AlsaMidiDeviceType::open_ump_input`].
/// ```
/// fn listen(mut input: syrp_midi_alsa::UmpInput) {
///     input.start().unwrap();
/// }
/// ```
pub struct UmpInput {
    info: UmpEndpointInfo,
    sink: Arc<Sink>,
    _receiver: Receiver,
}

impl UmpInput {
    /// The endpoint, as it was when the input was opened.
    /// ```
    /// # fn f(input: &syrp_midi_alsa::UmpInput) {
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
    /// [`AlsaMidiError::Device`] with `Disconnected` if the endpoint has gone.
    /// ```
    /// # fn f(input: &mut syrp_midi_alsa::UmpInput) {
    /// input.start().unwrap();
    /// # }
    /// ```
    pub fn start(&mut self) -> Result<(), AlsaMidiError> {
        if self.sink.gone.load(Ordering::Acquire) {
            return Err(AlsaMidiError::Device(DeviceError::Disconnected));
        }
        self.sink.started.store(true, Ordering::Release);
        Ok(())
    }

    /// Stops delivery; packets arriving while stopped are discarded.
    /// ```
    /// # fn f(input: &mut syrp_midi_alsa::UmpInput) {
    /// input.stop();
    /// # }
    /// ```
    pub fn stop(&mut self) {
        self.sink.stop();
    }
}

impl Drop for UmpInput {
    fn drop(&mut self) {
        self.sink.stop();
    }
}

/// An open UMP output. Dropping it closes it. Made by [`AlsaMidiDeviceType::open_ump_output`].
/// ```
/// fn play(output: &mut syrp_midi_alsa::UmpOutput) {
///     let note = syrp_midi::UmpPacket::midi2_note_on(0, 1, 60, 0xC000, 0, 0).unwrap();
///     output.send(&note).unwrap();
/// }
/// ```
pub struct UmpOutput {
    info: UmpEndpointInfo,
    device: Device,
}

impl UmpOutput {
    /// The endpoint, as it was when the output was opened.
    /// ```
    /// # fn f(output: &syrp_midi_alsa::UmpOutput) {
    /// println!("{}", output.info().name());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Sends one packet, unchanged. Waits up to two seconds while the device's buffer is full.
    ///
    /// # Errors
    /// [`AlsaMidiError::Device`] with `Disconnected` if the endpoint has gone, or
    /// [`AlsaMidiError::Send`].
    /// ```
    /// # fn f(output: &mut syrp_midi_alsa::UmpOutput) {
    /// output.send(&syrp_midi::UmpPacket::noop()).unwrap();
    /// # }
    /// ```
    pub fn send(&mut self, packet: &UmpPacket) -> Result<(), AlsaMidiError> {
        let mut rest = packet.words();
        let sent = send_when_free(|| {
            while !rest.is_empty() {
                match self.device.write(rest) {
                    Ok(0) => return Err((-EAGAIN, true)),
                    Ok(words) => rest = rest.get(words..).unwrap_or_default(),
                    Err(errno) => return Err((errno, true)),
                }
            }
            Ok(())
        });
        sent.map_err(gone)
    }
}

/// Uses the contract's `Disconnected` where that is what the error means.
fn gone(error: AlsaMidiError) -> AlsaMidiError {
    match DeviceError::from(error) {
        DeviceError::Disconnected => AlsaMidiError::Device(DeviceError::Disconnected),
        _ => error,
    }
}

pub(super) fn endpoint_info(api: &UmpApi) -> Result<EndpointInfo, i32> {
    // SAFETY: alsa-lib documents these two as a pair.
    unsafe {
        Info::new(
            api.snd_ump_endpoint_info_malloc,
            api.snd_ump_endpoint_info_free,
        )
    }
}

pub(super) fn block_info(api: &UmpApi) -> Result<BlockInfo, i32> {
    // SAFETY: alsa-lib documents these two as a pair.
    unsafe { Info::new(api.snd_ump_block_info_malloc, api.snd_ump_block_info_free) }
}

/// Where a kernel device is: card and device number.
type Place = (c_int, c_int);

/// Every UMP device of the kernel, with its place.
fn devices() -> Vec<(Place, UmpEndpointInfo)> {
    let Some(api) = UMP.as_ref() else {
        return Vec::new();
    };
    let mut found: Vec<(Place, UmpEndpointInfo)> = Vec::new();
    let mut card = -1;
    // SAFETY: `card` is a valid place for the number.
    while unsafe { alsa::snd_card_next(&mut card) } >= 0 && card >= 0 {
        let Some(ctl) = Control::open(card) else {
            continue;
        };
        let mut device = -1;
        // SAFETY: the handle is open and `device` is a valid place for the number.
        while unsafe { (api.snd_ctl_ump_next_device)(ctl.0.as_ptr(), &mut device) } >= 0
            && device >= 0
        {
            if let Some(mut info) = describe(api, &ctl, device) {
                let details = info.details.as_ref();
                let product = details.map_or("", |d| d.product_instance_id());
                // One of the first `found.len() + 1` ids is free.
                let id = (1..)
                    .map(|nth| ump_device_id(&info.name, product, nth))
                    .find(|id| found.iter().all(|(_, other)| other.id != *id));
                info.id = id.unwrap_or(info.id);
                found.push(((card, device), info));
            }
        }
    }
    found
}

/// The control interface of a sound card.
struct Control(NonNull<alsa::snd_ctl_t>);

impl Control {
    fn open(card: c_int) -> Option<Self> {
        let name = CString::new(format!("hw:{card}")).ok()?;
        let mut ctl = ptr::null_mut();
        // SAFETY: `ctl` is a valid place for the handle and the name is a C string.
        check(unsafe { alsa::snd_ctl_open(&mut ctl, name.as_ptr(), 0) }).ok()?;
        NonNull::new(ctl).map(Control)
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: the handle is open and closed only here. There is nothing to do on an error.
        let _ = unsafe { alsa::snd_ctl_close(self.0.as_ptr()) };
    }
}

/// Asks a card about one of its UMP devices. The id is only a placeholder.
fn describe(api: &UmpApi, ctl: &Control, device: c_int) -> Option<UmpEndpointInfo> {
    let info = endpoint_info(api).ok()?;
    let block = block_info(api).ok()?;
    if let Some(set) = VIRTUAL.as_ref() {
        // SAFETY: two live containers.
        unsafe {
            (set.snd_ump_endpoint_info_set_device)(info.get(), device as c_uint);
            (set.snd_ump_block_info_set_device)(block.get(), device as c_uint);
        }
    } else if device != 0 {
        // Before alsa-lib 1.2.13 there is no way to ask about any but a card's first device.
        return None;
    }
    // SAFETY: the handle is open and `info` is a live container.
    check(unsafe { (api.snd_ctl_ump_endpoint_info)(ctl.0.as_ptr(), info.get()) }).ok()?;
    let e = info.get().cast_const();
    // SAFETY: a live container.
    if unsafe { (api.snd_ump_endpoint_info_get_device)(e) } != device {
        return None;
    }
    // SAFETY: a live container, which alsa-lib has filled; its strings are C strings inside it
    // and its revision is four bytes.
    let (name, product, revision) = unsafe {
        (
            owned_text((api.snd_ump_endpoint_info_get_name)(e)),
            owned_text((api.snd_ump_endpoint_info_get_product_id)(e)),
            *(api.snd_ump_endpoint_info_get_sw_revision)(e).cast::<[u8; 4]>(),
        )
    };
    // SAFETY: as above; these return numbers.
    let (manufacturer, family, model, flags, protocol, count) = unsafe {
        (
            (api.snd_ump_endpoint_info_get_manufacturer_id)(e),
            (api.snd_ump_endpoint_info_get_family_id)(e),
            (api.snd_ump_endpoint_info_get_model_id)(e),
            (api.snd_ump_endpoint_info_get_flags)(e),
            (api.snd_ump_endpoint_info_get_protocol)(e),
            (api.snd_ump_endpoint_info_get_num_blocks)(e),
        )
    };
    let protocol = if protocol & alsa::SND_UMP_EP_INFO_PROTO_MIDI2 != 0 {
        UmpProtocol::Midi2
    } else {
        UmpProtocol::Midi1
    };
    let [_, m1, m2, m3] = manufacturer.to_be_bytes();
    let mut details = UmpEndpointDetails::new()
        .with_protocol(protocol)
        .with_product_instance_id(product.as_str())
        .with_static_blocks(flags & alsa::SND_UMP_EP_INFO_STATIC_BLOCKS != 0)
        .with_identity(UmpDeviceIdentity::new(
            [m1, m2, m3],
            from_packed(family),
            from_packed(model),
            revision,
        ));
    for number in 0..count.min(alsa::SND_UMP_MAX_BLOCKS) {
        // SAFETY: a live container.
        unsafe { (api.snd_ump_block_info_set_block_id)(block.get(), number) };
        // SAFETY: the handle is open and `block` is a live container.
        if unsafe { (api.snd_ctl_ump_block_info)(ctl.0.as_ptr(), block.get()) } < 0 {
            continue;
        }
        let b = block.get().cast_const();
        // SAFETY: a live container, which alsa-lib has filled; its name is a C string inside it.
        let (name, direction, first, groups, active) = unsafe {
            (
                owned_text((api.snd_ump_block_info_get_name)(b)),
                (api.snd_ump_block_info_get_direction)(b),
                (api.snd_ump_block_info_get_first_group)(b),
                (api.snd_ump_block_info_get_num_groups)(b),
                (api.snd_ump_block_info_get_active)(b),
            )
        };
        let direction = match direction {
            alsa::SND_UMP_DIR_INPUT => UmpDirection::Input,
            alsa::SND_UMP_DIR_OUTPUT => UmpDirection::Output,
            alsa::SND_UMP_DIR_BIDIRECTION => UmpDirection::Bidirectional,
            _ => UmpDirection::Unknown,
        };
        details = details.with_function_block(
            UmpFunctionBlock::new(name, first as u8, groups as u8)
                .with_direction(direction)
                .with_active(active != 0),
        );
    }
    Some(UmpEndpointInfo {
        id: ump_device_id(&name, &product, 1),
        name,
        protocol,
        details: Some(details),
    })
}

/// ALSA keeps a 14-bit number as in the UMP specification's message: two 7-bit bytes, low first.
fn from_packed(raw: c_uint) -> u16 {
    (((raw & 0x7F) << 7) | ((raw >> 8) & 0x7F)) as u16
}

impl AlsaMidiDeviceType {
    /// The MIDI 2.0 devices the kernel knows now. Empty if this kernel or alsa-lib has no UMP
    /// support. With alsa-lib older than 1.2.13, only the first one of each sound card.
    /// ```no_run
    /// let midi = syrp_midi_alsa::AlsaMidiDeviceType::new("My Synth")?;
    /// for endpoint in midi.ump_endpoints() {
    ///     println!("{} {:?}", endpoint.name(), endpoint.protocol());
    /// }
    /// # Ok::<(), syrp_midi_alsa::AlsaMidiError>(())
    /// ```
    #[must_use]
    pub fn ump_endpoints(&self) -> Vec<UmpEndpointInfo> {
        devices().into_iter().map(|(_, info)| info).collect()
    }

    /// Opens a UMP endpoint, stopped, to receive its packets unchanged.
    ///
    /// # Errors
    /// [`AlsaMidiError::Device`] with `NotFound` if no endpoint has `id`,
    /// [`AlsaMidiError::UmpOpen`] if it cannot be received from or another program is doing so,
    /// [`AlsaMidiError::ThreadStart`], or [`AlsaMidiError::UmpUnsupported`].
    /// ```no_run
    /// let midi = syrp_midi_alsa::AlsaMidiDeviceType::new("My Synth")?;
    /// for endpoint in midi.ump_endpoints() {
    ///     midi.open_ump_input(endpoint.id(), Box::new(|_packet, _time| {}))?.start()?;
    /// }
    /// # Ok::<(), syrp_midi_alsa::AlsaMidiError>(())
    /// ```
    pub fn open_ump_input(
        &self,
        id: &DeviceId,
        callback: Box<UmpInputCallback>,
    ) -> Result<UmpInput, AlsaMidiError> {
        let (mut device, info) = open(id, true)?;
        let fds = device.poll_fds();
        let fds = fds.map_err(|errno| AlsaMidiError::UmpOpen { errno })?;
        let sink = Sink::new(callback);
        let shared = Arc::clone(&sink);
        let _receiver = receive(fds, move || {
            let mut words = [0; 256];
            match device.read(&mut words) {
                Ok(words) => {
                    shared.receive(words);
                    Ok(words.len())
                }
                Err(errno) => {
                    shared.gone.store(true, Ordering::Release);
                    Err(errno)
                }
            }
        })?;
        Ok(UmpInput {
            info,
            sink,
            _receiver,
        })
    }

    /// Opens a UMP endpoint to send packets to it unchanged.
    ///
    /// # Errors
    /// [`AlsaMidiError::Device`] with `NotFound` if no endpoint has `id`,
    /// [`AlsaMidiError::UmpOpen`] if it cannot be sent to or another program is doing so, or
    /// [`AlsaMidiError::UmpUnsupported`].
    /// ```no_run
    /// let midi = syrp_midi_alsa::AlsaMidiDeviceType::new("My Sequencer")?;
    /// for endpoint in midi.ump_endpoints() {
    ///     midi.open_ump_output(endpoint.id())?.send(&syrp_midi::UmpPacket::noop())?;
    /// }
    /// # Ok::<(), syrp_midi_alsa::AlsaMidiError>(())
    /// ```
    pub fn open_ump_output(&self, id: &DeviceId) -> Result<UmpOutput, AlsaMidiError> {
        let (device, info) = open(id, false)?;
        Ok(UmpOutput { info, device })
    }
}

/// Finds the endpoint `id` and opens one direction of it.
fn open(id: &DeviceId, input: bool) -> Result<(Device, UmpEndpointInfo), AlsaMidiError> {
    let api = UMP.as_ref().ok_or(AlsaMidiError::UmpUnsupported)?;
    let found = devices().into_iter().find(|(_, info)| info.id == *id);
    let (place, info) = found.ok_or(AlsaMidiError::Device(DeviceError::NotFound))?;
    let device = Device::open(api, place, input).map_err(|errno| AlsaMidiError::UmpOpen { errno });
    Ok((device?, info))
}
