// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The WinMM driver and the public device type over it.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{addr_of, addr_of_mut, null, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant};

use syrp_device_api::{
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType, MidiInput,
    MidiInputCallback, MidiOutput,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation as cm;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_GEN_FAILURE, GetLastError, HANDLE};
use windows_sys::Win32::Media::Audio as mm;
use windows_sys::Win32::Media::Multimedia::{
    DRV_QUERYDEVICEINTERFACE, DRV_QUERYDEVICEINTERFACESIZE,
};
use windows_sys::Win32::Media::{MM_MIM_DATA, MM_MIM_LONGDATA, MM_MIM_LONGERROR};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::WindowsMidiError;
use crate::backend::Backend;
use crate::codec::sysex_timeout;
use crate::driver::{
    BUFFER_COUNT, ChangeSignal, Direction, InputEvent, InputPort, OutputPort, PortRecord, Result,
    WinMmDriver,
};
use crate::input::InputSink;
use crate::ports::{RESCAN_DELAYS, WinMmPorts};

/// Size of each SysEx input buffer; longer messages span several.
const BUFFER_BYTES: usize = 4096;
#[allow(clippy::cast_possible_truncation)]
const HEADER_BYTES: u32 = size_of::<mm::MIDIHDR>() as u32;

/// MIDI 1.0 ports through WinMM, the MIDI API every version of Windows has.
///
/// - Port ids come from the device interface path, so they survive reboots and replugging into
///   the same socket. Repeated names get a number: `Keys`, `Keys (2)`.
/// - Input callbacks run on WinMM's own callback thread. WinMM may deadlock if its functions
///   are called there, so a callback must not send to an output of this type, nor start, stop
///   or drop a port: hand the message to another thread.
/// - Timestamps are performance-counter seconds, with WinMM's millisecond resolution.
/// - `send` returns once the driver has a short message, or has finished a SysEx.
/// ```
/// use syrp_device_api::MidiDeviceType;
/// let midi = syrp_midi_windows::WinMmDeviceType::new();
/// for port in midi.inputs() {
///     println!("{}: {}", port.id(), port.name());
/// }
/// ```
#[doc(alias = "MidiInput")]
#[doc(alias = "MidiOutput")]
pub struct WinMmDeviceType(Backend);

impl WinMmDeviceType {
    /// The WinMM backend. Nothing is opened, and no device watched, until it is needed.
    /// ```
    /// use syrp_device_api::MidiDeviceType;
    /// assert_eq!(syrp_midi_windows::WinMmDeviceType::new().name(), "WinMM");
    /// ```
    #[must_use]
    pub fn new() -> Self {
        let ports = WinMmPorts(Arc::new(Driver));
        WinMmDeviceType(Backend::new(Box::new(ports), &RESCAN_DELAYS))
    }

    /// The last failure of this device type or an output it opened, with the Windows error
    /// code that [`DeviceError`] cannot carry. It is not cleared by later successes.
    /// ```
    /// use syrp_device_api::{DeviceId, MidiDeviceType};
    /// use syrp_midi_windows::{WinMmDeviceType, WindowsMidiError};
    /// let midi = WinMmDeviceType::new();
    /// assert!(midi.open_output(&DeviceId::new("nothing")).is_err());
    /// assert_eq!(midi.last_error(), Some(WindowsMidiError::PortNotFound));
    /// ```
    #[must_use]
    pub fn last_error(&self) -> Option<WindowsMidiError> {
        self.0.last_error()
    }
}

/// Virtual ports, which WinMM does not have.
impl WinMmDeviceType {
    /// Always fails.
    /// [`MidiServicesDeviceType`](crate::MidiServicesDeviceType::create_virtual_input) can.
    ///
    /// # Errors
    /// [`WindowsMidiError::VirtualUnsupported`].
    /// ```
    /// use syrp_midi_windows::{WinMmDeviceType, WindowsMidiError};
    /// let made = WinMmDeviceType::new().create_virtual_input("Synth", Box::new(|_: &_| {}));
    /// assert_eq!(made.err(), Some(WindowsMidiError::VirtualUnsupported));
    /// ```
    pub fn create_virtual_input(
        &self,
        _name: &str,
        _callback: Box<dyn MidiInputCallback>,
    ) -> std::result::Result<Box<dyn MidiInput>, WindowsMidiError> {
        Err(WindowsMidiError::VirtualUnsupported)
    }

    /// Always fails.
    /// [`MidiServicesDeviceType`](crate::MidiServicesDeviceType::create_virtual_output) can.
    ///
    /// # Errors
    /// [`WindowsMidiError::VirtualUnsupported`].
    /// ```
    /// use syrp_midi_windows::{WinMmDeviceType, WindowsMidiError};
    /// let made = WinMmDeviceType::new().create_virtual_output("Synth");
    /// assert_eq!(made.err(), Some(WindowsMidiError::VirtualUnsupported));
    /// ```
    pub fn create_virtual_output(
        &self,
        _name: &str,
    ) -> std::result::Result<Box<dyn MidiOutput>, WindowsMidiError> {
        Err(WindowsMidiError::VirtualUnsupported)
    }
}

impl Default for WinMmDeviceType {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiDeviceType for WinMmDeviceType {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        self.0.inputs()
    }

    fn outputs(&self) -> Vec<DeviceInfo> {
        self.0.outputs()
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
    ) -> std::result::Result<Box<dyn MidiInput>, DeviceError> {
        self.0.open_input(id, callback)
    }

    fn open_output(&self, id: &DeviceId) -> std::result::Result<Box<dyn MidiOutput>, DeviceError> {
        self.0.open_output(id)
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.0.set_change_notifier(notifier);
    }
}

fn check(call: &'static str, mmresult: u32) -> Result<()> {
    if mmresult == 0 {
        Ok(())
    } else {
        Err(WindowsMidiError::WinMm { call, mmresult })
    }
}

/// A Win32 error as a [`WindowsMidiError`], converted as `HRESULT_FROM_WIN32` does.
fn system_error(call: &'static str, win32: u32) -> WindowsMidiError {
    let hresult = (0x8007_0000 | (win32 & 0xFFFF)).cast_signed();
    WindowsMidiError::System { call, hresult }
}

struct Driver;

impl WinMmDriver for Driver {
    fn ports(&self, direction: Direction) -> Vec<PortRecord> {
        // SAFETY: neither function has preconditions.
        let count = unsafe {
            match direction {
                Direction::Input => mm::midiInGetNumDevs(),
                Direction::Output => mm::midiOutGetNumDevs(),
            }
        };
        (0..count)
            .filter_map(|index| {
                Some(PortRecord {
                    index,
                    name: port_name(direction, index)?,
                    interface: interface_path(direction, index),
                })
            })
            .collect()
    }

    fn now(&self) -> f64 {
        let (mut ticks, mut frequency) = (0_i64, 0_i64);
        // SAFETY: both pointers are to live, writable `i64`s.
        unsafe {
            QueryPerformanceCounter(&mut ticks);
            QueryPerformanceFrequency(&mut frequency);
        }
        #[allow(clippy::cast_precision_loss)]
        let seconds = ticks as f64 / frequency.max(1) as f64;
        seconds
    }

    fn open_input(&self, index: u32, sink: Arc<InputSink>) -> Result<Arc<dyn InputPort>> {
        let sink = Arc::into_raw(sink);
        let mut handle: mm::HMIDIIN = null_mut();
        // SAFETY: `handle` is writable, `input_callback` has the `MidiInProc` signature, and
        // its instance value is a sink that `Input` keeps alive until the port has closed.
        let opened = check("midiInOpen", unsafe {
            mm::midiInOpen(
                &mut handle,
                index,
                input_callback as *const () as usize,
                sink as usize,
                mm::CALLBACK_FUNCTION,
            )
        });
        if let Err(e) = opened {
            // SAFETY: `sink` came from `Arc::into_raw` above, and the port did not open, so
            // WinMM did not keep it.
            drop(unsafe { Arc::from_raw(sink) });
            return Err(e);
        }
        let mut port = Input {
            handle,
            sink,
            buffers: Vec::with_capacity(BUFFER_COUNT),
        };
        for slot in 0..BUFFER_COUNT {
            let buffer = Buffer::boxed(vec![0; BUFFER_BYTES], slot);
            // SAFETY: `handle` is open, and `buffer` is a valid header whose data stays put
            // until `Input::drop` has unprepared it.
            let prepared = unsafe { mm::midiInPrepareHeader(handle, buffer, HEADER_BYTES) };
            if let Err(e) = check("midiInPrepareHeader", prepared) {
                // SAFETY: `buffer` is from `Buffer::boxed` and the driver did not take it.
                unsafe { Buffer::free(buffer) };
                return Err(e);
            }
            port.buffers.push(buffer);
        }
        Ok(Arc::new(port))
    }

    fn open_output(&self, index: u32) -> Result<Box<dyn OutputPort>> {
        // SAFETY: null attributes and name are allowed: an unnamed auto-reset event.
        let event = unsafe { CreateEventW(null(), 0, 0, null()) };
        if event.is_null() {
            // SAFETY: no preconditions.
            return Err(system_error("CreateEventW", unsafe { GetLastError() }));
        }
        let mut handle: mm::HMIDIOUT = null_mut();
        // SAFETY: `handle` is writable, and `event` is an event handle that `Output` closes
        // only after the port.
        let opened = check("midiOutOpen", unsafe {
            mm::midiOutOpen(&mut handle, index, event as usize, 0, mm::CALLBACK_EVENT)
        });
        if let Err(e) = opened {
            // SAFETY: `event` is ours, and the port that would have used it did not open.
            unsafe { CloseHandle(event) };
            return Err(e);
        }
        Ok(Box::new(Output { handle, event }))
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>> {
        let mut filter = cm::CM_NOTIFY_FILTER {
            #[allow(clippy::cast_possible_truncation)]
            cbSize: size_of::<cm::CM_NOTIFY_FILTER>() as u32,
            // MIDI ports appear under several interface classes, so watch them all.
            Flags: cm::CM_NOTIFY_FILTER_FLAG_ALL_INTERFACE_CLASSES,
            FilterType: cm::CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        let signal = Box::into_raw(Box::new(signal));
        let mut registration = null_mut();
        // SAFETY: `filter` is initialised with its own size, `registration` is writable, and
        // `signal` lives until `Watch::drop` has unregistered the callback.
        let result = unsafe {
            cm::CM_Register_Notification(
                &raw mut filter,
                signal.cast::<c_void>(),
                Some(change_callback),
                &mut registration,
            )
        };
        if result != cm::CR_SUCCESS {
            // SAFETY: `signal` came from `Box::into_raw` above, and nothing was registered.
            drop(unsafe { Box::from_raw(signal) });
            // SAFETY: no preconditions.
            let win32 = unsafe { cm::CM_MapCrToWin32Err(result, ERROR_GEN_FAILURE) };
            return Err(system_error("CM_Register_Notification", win32));
        }
        Ok(Box::new(Watch {
            registration,
            signal,
        }))
    }
}

fn port_name(direction: Direction, index: u32) -> Option<String> {
    let (result, name) = match direction {
        Direction::Input => {
            let mut caps = mm::MIDIINCAPSW::default();
            #[allow(clippy::cast_possible_truncation)]
            let size = size_of::<mm::MIDIINCAPSW>() as u32;
            // SAFETY: `caps` is writable for `size` bytes.
            let result = unsafe { mm::midiInGetDevCapsW(index as usize, &mut caps, size) };
            (result, caps.szPname)
        }
        Direction::Output => {
            let mut caps = mm::MIDIOUTCAPSW::default();
            #[allow(clippy::cast_possible_truncation)]
            let size = size_of::<mm::MIDIOUTCAPSW>() as u32;
            // SAFETY: `caps` is writable for `size` bytes.
            let result = unsafe { mm::midiOutGetDevCapsW(index as usize, &mut caps, size) };
            (result, caps.szPname)
        }
    };
    (result == 0).then(|| until_nul(&name))
}

fn until_nul(text: &[u16]) -> String {
    let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..len])
}

/// The port's device interface path, or `None` for ports without one.
fn interface_path(direction: Direction, index: u32) -> Option<String> {
    let message = |message, p1, p2| {
        // SAFETY: these two messages take a device number in place of the handle, and are
        // called below with pointers to memory of the size they write.
        unsafe {
            match direction {
                Direction::Input => mm::midiInMessage(index as usize as _, message, p1, p2),
                Direction::Output => mm::midiOutMessage(index as usize as _, message, p1, p2),
            }
        }
    };
    let mut bytes = 0_u32;
    let size_result = message(DRV_QUERYDEVICEINTERFACESIZE, &raw mut bytes as usize, 0);
    if size_result != 0 || bytes < 2 {
        return None;
    }
    let mut path = vec![0_u16; (bytes as usize).div_ceil(2)];
    let result = message(
        DRV_QUERYDEVICEINTERFACE,
        path.as_mut_ptr() as usize,
        bytes as usize,
    );
    let path = until_nul(&path);
    (result == 0 && !path.is_empty()).then_some(path)
}

/// A `MIDIHDR` with the memory it points to, at a fixed address the driver may write to.
#[repr(C)]
struct Buffer {
    /// First, so a pointer to the header is a pointer to the whole.
    header: mm::MIDIHDR,
    data: Vec<u8>,
}

impl Buffer {
    /// Moves `data` to the heap with a header for it, which keeps `slot` as its user value.
    /// The caller owns the result and gives it back to [`free`](Self::free).
    fn boxed(data: Vec<u8>, slot: usize) -> *mut mm::MIDIHDR {
        let buffer = Box::into_raw(Box::new(Buffer {
            header: mm::MIDIHDR::default(),
            data,
        }));
        // SAFETY: `buffer` is a live allocation nothing else refers to.
        unsafe {
            let data = &mut (*buffer).data;
            let (bytes, len) = (data.as_mut_ptr(), data.len());
            (*buffer).header.lpData = bytes;
            // Callers pass at most `u32::MAX` bytes.
            (*buffer).header.dwBufferLength = u32::try_from(len).unwrap_or(u32::MAX);
            (*buffer).header.dwUser = slot;
        }
        buffer.cast()
    }

    /// # Safety
    /// `header` must come from [`boxed`](Self::boxed), not have been freed, and be neither
    /// prepared nor in a driver's queue.
    unsafe fn free(header: *mut mm::MIDIHDR) {
        // SAFETY: `header` is the first field of a boxed `repr(C)` `Buffer`, by the contract.
        drop(unsafe { Box::from_raw(header.cast::<Buffer>()) });
    }
}

struct Input {
    handle: mm::HMIDIIN,
    /// From `Arc::into_raw`; the callback borrows it while the port is open.
    sink: *const InputSink,
    buffers: Vec<*mut mm::MIDIHDR>,
}

// SAFETY: WinMM handles may be used from any thread. The buffers are touched only by the
// driver between `midiInAddBuffer` and their return, and otherwise by the one thread that
// queues them or by `drop`. `InputSink` is itself `Send` and `Sync`.
unsafe impl Send for Input {}
// SAFETY: as for `Send`: no method gives two threads access to the same buffer.
unsafe impl Sync for Input {}

impl InputPort for Input {
    fn queue(&self, slot: usize) -> Result<()> {
        // SAFETY: the handle is open, and the buffer is prepared and not with the driver.
        check("midiInAddBuffer", unsafe {
            mm::midiInAddBuffer(self.handle, self.buffers[slot], HEADER_BYTES)
        })
    }

    fn start(&self) -> Result<()> {
        // SAFETY: the handle is open.
        check("midiInStart", unsafe { mm::midiInStart(self.handle) })
    }

    fn stop(&self) -> Result<()> {
        // SAFETY: the handle is open.
        check("midiInStop", unsafe { mm::midiInStop(self.handle) })
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: the handle is open and every buffer is a prepared one of ours. Memory is
        // freed only when WinMM confirms it is done with it. If it does not (the driver
        // failed, say) that memory is leaked, as the driver might still write to it.
        unsafe {
            mm::midiInReset(self.handle);
            for &buffer in &self.buffers {
                if mm::midiInUnprepareHeader(self.handle, buffer, HEADER_BYTES) == 0 {
                    Buffer::free(buffer);
                }
            }
            if mm::midiInClose(self.handle) == 0 {
                drop(Arc::from_raw(self.sink));
            }
        }
    }
}

/// WinMM's `MidiInProc`.
///
/// # Safety
/// Called by WinMM with `instance` from `midiInOpen`, a pointer to a live [`InputSink`], and,
/// for long messages, `param1` pointing to a header queued on the port.
unsafe extern "system" fn input_callback(
    _handle: mm::HMIDIIN,
    message: u32,
    instance: usize,
    param1: usize,
    param2: usize,
) {
    // SAFETY: `Input` holds the sink until the port has closed, after which WinMM makes no calls.
    let sink = unsafe { &*(instance as *const InputSink) };
    #[allow(clippy::cast_possible_truncation)] // both are DWORDs in pointer-sized parameters
    let (word, millis) = (param1 as u32, param2 as u32);
    let event = match message {
        MM_MIM_DATA => InputEvent::Short { word, millis },
        MM_MIM_LONGDATA | MM_MIM_LONGERROR => {
            let header = param1 as *const mm::MIDIHDR;
            // SAFETY: the driver has returned this buffer, so nothing writes to it until the
            // sink has it queued again. `dwBytesRecorded` bytes of its data were written, and
            // are clamped to its length. `MIDIHDR` is packed, so fields are copied out.
            let (slot, bytes) = unsafe {
                let len = addr_of!((*header).dwBytesRecorded).read_unaligned() as usize;
                let data = addr_of!((*header).lpData).read_unaligned();
                let slot = addr_of!((*header).dwUser).read_unaligned();
                (
                    slot,
                    std::slice::from_raw_parts(data, len.min(BUFFER_BYTES)),
                )
            };
            InputEvent::Long {
                slot,
                bytes,
                millis,
                valid: message == MM_MIM_LONGDATA,
            }
        }
        _ => return,
    };
    // A panic must not cross into WinMM. The sink never calls a callback that panicked again.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink.handle(event)));
}

struct Output {
    handle: mm::HMIDIOUT,
    /// Signalled by WinMM when a long message is done.
    event: HANDLE,
}

// SAFETY: WinMM and event handles may be used from any thread, and `Output` is their only owner.
unsafe impl Send for Output {}

impl Output {
    /// Waits until the driver marks `header` done; false if it takes too long.
    fn wait(&self, header: *mut mm::MIDIHDR, len: usize) -> bool {
        let deadline = Instant::now() + sysex_timeout(len);
        loop {
            // SAFETY: `header` is live. The driver may be writing the flags, hence volatile;
            // they are the header's fifth field, 4-byte aligned in the driver's packed layout
            // because everything before it is a multiple of 4 bytes and the box is aligned.
            let flags = unsafe { addr_of_mut!((*header).dwFlags).read_volatile() };
            if flags & mm::MHDR_DONE != 0 {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // Look again at least every 50 ms, in case a driver sets the flag late.
            let millis = u32::try_from(left.as_millis()).unwrap_or(50).clamp(1, 50);
            // SAFETY: `event` is a live event handle.
            unsafe { WaitForSingleObject(self.event, millis) };
        }
    }
}

/// Calls `send` until the driver is ready for it, giving up after 100 tries 1 ms apart.
fn when_ready(call: &'static str, send: impl Fn() -> u32) -> Result<()> {
    for _ in 0..100 {
        match send() {
            mm::MIDIERR_NOTREADY => std::thread::sleep(Duration::from_millis(1)),
            result => return check(call, result),
        }
    }
    check(call, mm::MIDIERR_NOTREADY)
}

impl OutputPort for Output {
    fn send_short(&mut self, word: u32) -> Result<()> {
        // SAFETY: the handle is open.
        when_ready("midiOutShortMsg", || unsafe {
            mm::midiOutShortMsg(self.handle, word)
        })
    }

    fn send_long(&mut self, bytes: &[u8]) -> Result<()> {
        let mut data = Vec::new();
        if u32::try_from(bytes.len()).is_err() || data.try_reserve_exact(bytes.len()).is_err() {
            return Err(WindowsMidiError::OutOfMemory);
        }
        data.extend_from_slice(bytes);
        let header = Buffer::boxed(data, 0);
        // SAFETY: the handle is open and `header` valid. It is sent only once prepared, and
        // freed only if it never was prepared or WinMM confirms it is done with it; otherwise
        // it is leaked, as the driver might still read it.
        unsafe {
            let prepared = mm::midiOutPrepareHeader(self.handle, header, HEADER_BYTES);
            if let Err(e) = check("midiOutPrepareHeader", prepared) {
                Buffer::free(header);
                return Err(e);
            }
            let mut result = when_ready("midiOutLongMsg", || {
                mm::midiOutLongMsg(self.handle, header, HEADER_BYTES)
            });
            if result.is_ok() && !self.wait(header, bytes.len()) {
                mm::midiOutReset(self.handle); // makes the driver give the buffer back
                result = Err(WindowsMidiError::SysExTimeout);
            }
            if mm::midiOutUnprepareHeader(self.handle, header, HEADER_BYTES) == 0 {
                Buffer::free(header);
            }
            result
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: both handles are open and ours. The event outlives the port that signals it,
        // so it is kept if the port does not close.
        unsafe {
            if mm::midiOutClose(self.handle) == 0 {
                CloseHandle(self.event);
            }
        }
    }
}

struct Watch {
    registration: cm::HCMNOTIFICATION,
    /// From `Box::into_raw`; the callback borrows it while registered.
    signal: *mut ChangeSignal,
}

// SAFETY: a registration may be ended from any thread, and `ChangeSignal` is `Send + Sync`.
unsafe impl Send for Watch {}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: `registration` is live. Unregistering waits for running callbacks, so the
        // signal is unused after it succeeds; if it fails the signal is leaked.
        unsafe {
            if cm::CM_Unregister_Notification(self.registration) == cm::CR_SUCCESS {
                drop(Box::from_raw(self.signal));
            }
        }
    }
}

/// The device-interface notification callback.
///
/// # Safety
/// Called by Windows with `context` from `CM_Register_Notification`, a pointer to a live
/// [`ChangeSignal`].
unsafe extern "system" fn change_callback(
    _registration: cm::HCMNOTIFICATION,
    context: *const c_void,
    _action: cm::CM_NOTIFY_ACTION,
    _data: *const cm::CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // SAFETY: `Watch` holds the signal until the callback is unregistered.
    let signal = unsafe { &*context.cast::<ChangeSignal>() };
    signal();
    0 // ERROR_SUCCESS
}
