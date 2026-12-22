// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! alsa-lib: the sequencer client, the receive thread and the public device type.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::fmt;
use std::io::{PipeReader, PipeWriter, pipe};
use std::os::fd::AsRawFd;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::time::Duration;

use alsa_sys as alsa;
use syrp_device_api::{
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType, MidiInput,
    MidiInputCallback, MidiOutput,
};
use syrp_thread::{Priority, Thread, ThreadHandle, current_thread_id, sleep};

use crate::AlsaMidiError;
use crate::backend::{self, Backend, EAGAIN, EINTR, ENOMEM, Seq};
use crate::event::{Addr, Received, SeqEvent, kind};
use crate::ports::{Direction, PortDesc};

mod api;
mod ump;
mod virtual_ump;

pub use ump::{UmpInput, UmpInputCallback, UmpOutput};
pub use virtual_ump::VirtualUmpEndpoint;

/// Events that may wait for this client; the sequencer's documented maximum is 2000.
const INPUT_POOL: usize = 2000;
/// alsa-lib's input buffer. It must hold the longest event that fits the pool.
const INPUT_BUFFER: usize = 128 * 1024;
/// The sequencer's limit on names, without the final NUL.
const MAX_NAME: usize = 63;
/// Address and queue numbers with a special meaning.
const SUBSCRIBERS: u8 = 254;
const DIRECT: u8 = 253;

/// Turns alsa-lib's convention (negative is an error) into a `Result`.
fn check(result: c_int) -> Result<c_int, i32> {
    if result < 0 { Err(result) } else { Ok(result) }
}

/// `name` as the sequencer takes it: no NUL, at most [`MAX_NAME`] bytes, whole characters.
fn seq_name(name: &str) -> String {
    let mut name = name.replace('\0', "");
    name.truncate(name.floor_char_boundary(MAX_NAME));
    name
}

fn c_name(name: &str) -> CString {
    // `seq_name` has removed every NUL, so this never falls back.
    CString::new(seq_name(name)).unwrap_or_default()
}

/// Copies a string out of alsa-lib.
///
/// # Safety
/// `text` is null, or points to a NUL-terminated string that stays valid during the call.
unsafe fn owned_text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: not null, and the caller guarantees the rest.
    let text = unsafe { CStr::from_ptr(text) };
    text.to_string_lossy().into_owned()
}

/// An information container allocated by alsa-lib, freed on drop.
struct Info<T> {
    ptr: NonNull<T>,
    free: unsafe extern "C" fn(*mut T),
}

impl<T> Info<T> {
    /// # Safety
    /// `malloc` stores a pointer that `free` may free, or returns an error.
    unsafe fn new(
        malloc: unsafe extern "C" fn(*mut *mut T) -> c_int,
        free: unsafe extern "C" fn(*mut T),
    ) -> Result<Self, i32> {
        let mut ptr = ptr::null_mut();
        // SAFETY: `ptr` is a valid place for the pointer.
        check(unsafe { malloc(&mut ptr) })?;
        let ptr = NonNull::new(ptr).ok_or(-ENOMEM)?;
        Ok(Info { ptr, free })
    }

    fn get(&self) -> *mut T {
        self.ptr.as_ptr()
    }
}

impl<T> Drop for Info<T> {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from the matching malloc and is freed only here.
        unsafe { (self.free)(self.ptr.as_ptr()) }
    }
}

fn client_info() -> Result<Info<alsa::snd_seq_client_info_t>, i32> {
    // SAFETY: alsa-lib documents these two as a pair.
    unsafe {
        Info::new(
            alsa::snd_seq_client_info_malloc,
            alsa::snd_seq_client_info_free,
        )
    }
}

fn port_info() -> Result<Info<alsa::snd_seq_port_info_t>, i32> {
    // SAFETY: alsa-lib documents these two as a pair.
    unsafe { Info::new(alsa::snd_seq_port_info_malloc, alsa::snd_seq_port_info_free) }
}

/// An open, non-blocking sequencer client.
struct LinuxSeq {
    handle: NonNull<alsa::snd_seq_t>,
    client: c_int,
}

// SAFETY: alsa-lib does not tie a sequencer handle to the thread that opened it. `LinuxSeq` is
// not `Sync` and is used through `&mut`, so calls never overlap.
unsafe impl Send for LinuxSeq {}

impl LinuxSeq {
    fn open(name: &str) -> Result<Self, i32> {
        let name = c_name(name);
        let mut handle = ptr::null_mut();
        // SAFETY: `handle` is a valid place for the handle and the device name is a C string.
        check(unsafe {
            alsa::snd_seq_open(
                &mut handle,
                c"default".as_ptr(),
                alsa::SND_SEQ_OPEN_DUPLEX as c_int,
                alsa::SND_SEQ_NONBLOCK as c_int,
            )
        })?;
        let handle = NonNull::new(handle).ok_or(-ENOMEM)?;
        // SAFETY: the handle is open.
        let client = unsafe { alsa::snd_seq_client_id(handle.as_ptr()) };
        // From here on dropping `seq` closes the handle.
        let seq = LinuxSeq { handle, client };
        // SAFETY: the handle is open and the name is a C string that outlives the call.
        check(unsafe { alsa::snd_seq_set_client_name(seq.raw(), name.as_ptr()) })?;
        // SAFETY: the handle is open and nothing has been read from it yet.
        check(unsafe { alsa::snd_seq_set_input_buffer_size(seq.raw(), INPUT_BUFFER) })?;
        // SAFETY: the handle is open. A refusal leaves the default size, which works too.
        let _ = unsafe { alsa::snd_seq_set_client_pool_input(seq.raw(), INPUT_POOL) };
        Ok(seq)
    }

    fn raw(&self) -> *mut alsa::snd_seq_t {
        self.handle.as_ptr()
    }

    /// The file descriptors to wait on for input. They stay open as long as `self`.
    fn poll_fds(&self) -> Result<Vec<libc::pollfd>, i32> {
        // SAFETY: the handle is open.
        let count = unsafe { alsa::snd_seq_poll_descriptors_count(self.raw(), libc::POLLIN) };
        let empty = libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        };
        let mut fds = vec![empty; check(count)? as usize];
        // SAFETY: the handle is open and `fds` has room for the `count` entries announced.
        let filled = check(unsafe {
            alsa::snd_seq_poll_descriptors(
                self.raw(),
                fds.as_mut_ptr(),
                count as c_uint,
                libc::POLLIN,
            )
        })?;
        fds.truncate(filled as usize);
        Ok(fds)
    }
}

impl Drop for LinuxSeq {
    fn drop(&mut self) {
        // SAFETY: the handle is open and closed only here. There is nothing to do on an error.
        let _ = unsafe { alsa::snd_seq_close(self.raw()) };
    }
}

impl Seq for LinuxSeq {
    fn ports(&mut self) -> Result<Vec<PortDesc>, i32> {
        let (client, port) = (client_info()?, port_info()?);
        let mut ports = Vec::new();
        // Clients are numbered from 0, the system client, which is skipped.
        // SAFETY: a live container.
        unsafe { alsa::snd_seq_client_info_set_client(client.get(), 0) };
        // SAFETY: the handle is open and `client` is a live container. An error ends the list.
        while unsafe { alsa::snd_seq_query_next_client(self.raw(), client.get()) } >= 0 {
            // SAFETY: a live container.
            let number = unsafe { alsa::snd_seq_client_info_get_client(client.get()) };
            let Ok(client_number) = u8::try_from(number) else {
                break;
            };
            if number == self.client {
                continue;
            }
            // SAFETY: the name is a C string inside the live container.
            let client_name =
                unsafe { owned_text(alsa::snd_seq_client_info_get_name(client.get())) };
            // SAFETY: a live container.
            unsafe { alsa::snd_seq_port_info_set_client(port.get(), number) };
            // SAFETY: a live container. Port -1 starts the search at port 0.
            unsafe { alsa::snd_seq_port_info_set_port(port.get(), -1) };
            // SAFETY: the handle is open and `port` is a live container.
            while unsafe { alsa::snd_seq_query_next_port(self.raw(), port.get()) } >= 0 {
                // SAFETY: a live container.
                let port_number = unsafe { alsa::snd_seq_port_info_get_port(port.get()) };
                let Ok(port_number) = u8::try_from(port_number) else {
                    break;
                };
                ports.push(PortDesc {
                    addr: Addr {
                        client: client_number,
                        port: port_number,
                    },
                    client_name: client_name.clone(),
                    // SAFETY: the name is a C string inside the live container.
                    port_name: unsafe { owned_text(alsa::snd_seq_port_info_get_name(port.get())) },
                    // SAFETY: a live container.
                    caps: unsafe { alsa::snd_seq_port_info_get_capability(port.get()) },
                });
            }
        }
        Ok(ports)
    }

    fn create_port(&mut self, name: &str, caps: u32) -> Result<u8, i32> {
        let kind = alsa::SND_SEQ_PORT_TYPE_MIDI_GENERIC | alsa::SND_SEQ_PORT_TYPE_APPLICATION;
        let name = c_name(name);
        // SAFETY: the handle is open and the name is a C string that outlives the call.
        let port = check(unsafe {
            alsa::snd_seq_create_simple_port(self.raw(), name.as_ptr(), caps, kind)
        })?;
        u8::try_from(port).map_err(|_| -ENOMEM)
    }

    fn delete_port(&mut self, port: u8) {
        // SAFETY: the handle is open. An error means the port has already gone.
        let _ = unsafe { alsa::snd_seq_delete_simple_port(self.raw(), port.into()) };
    }

    fn connect_from(&mut self, port: u8, from: Addr) -> Result<(), i32> {
        let (client, source) = (from.client.into(), from.port.into());
        // SAFETY: the handle is open.
        check(unsafe { alsa::snd_seq_connect_from(self.raw(), port.into(), client, source) })
            .map(drop)
    }

    fn connect_to(&mut self, port: u8, to: Addr) -> Result<(), i32> {
        let (client, dest) = (to.client.into(), to.port.into());
        // SAFETY: the handle is open.
        check(unsafe { alsa::snd_seq_connect_to(self.raw(), port.into(), client, dest) }).map(drop)
    }

    fn read(&mut self) -> Result<Option<Received>, i32> {
        let mut event = ptr::null_mut();
        // SAFETY: the handle is open and `event` is a valid place for the pointer.
        let result = unsafe { alsa::snd_seq_event_input(self.raw(), &mut event) };
        if result == -EAGAIN {
            return Ok(None);
        }
        check(result)?;
        // SAFETY: on success `event` is null or points to an event in alsa-lib's input buffer,
        // which stays valid until the next input call; `self` is borrowed until then.
        let Some(event) = (unsafe { event.as_ref() }) else {
            return Ok(None);
        };
        // SAFETY: `event` is as alsa-lib returned it, and still valid.
        Ok(Some(unsafe { received(event) }))
    }

    fn send(&mut self, port: u8, event: &SeqEvent<&[u8]>) -> Result<(), i32> {
        // SAFETY: an event is plain data, for which all zeros is a valid value.
        let mut raw: alsa::snd_seq_event_t = unsafe { std::mem::zeroed() };
        raw.type_ = event.kind;
        raw.queue = DIRECT;
        raw.source.port = port;
        raw.dest.client = SUBSCRIBERS;
        raw.dest.port = SUBSCRIBERS;
        if event.kind == kind::SYSEX {
            raw.flags = alsa::SND_SEQ_EVENT_LENGTH_VARIABLE as u8;
            raw.data.ext = alsa::snd_seq_ev_ext {
                len: event.ext.len() as c_uint,
                ptr: event.ext.as_ptr().cast_mut().cast::<c_void>(),
            };
        } else {
            raw.data.raw8 = alsa::snd_seq_ev_raw8 { d: event.data };
        }
        // SAFETY: the handle is open, `raw` is a complete event, and the bytes `ext` points to
        // are only read, and outlive the call.
        check(unsafe { alsa::snd_seq_event_output_direct(self.raw(), &mut raw) }).map(drop)
    }

    fn subscribers(&mut self, port: u8) -> usize {
        let Ok(info) = port_info() else {
            return 0;
        };
        // SAFETY: the handle is open and `info` is a live container.
        if unsafe { alsa::snd_seq_get_port_info(self.raw(), port.into(), info.get()) } < 0 {
            return 0;
        }
        // SAFETY: a live container.
        let count = unsafe { alsa::snd_seq_port_info_get_read_use(info.get()) };
        usize::try_from(count).unwrap_or(0)
    }
}

/// Copies an event.
///
/// # Safety
/// alsa-lib returned `event`, and there has been no other input call since.
unsafe fn received(event: &alsa::snd_seq_event_t) -> Received {
    // SAFETY: every field of the data union is plain bytes, all of them initialised.
    let data = unsafe { event.data.raw8 }.d;
    let ext = if event.type_ == kind::SYSEX {
        // SAFETY: a SysEx event is of variable length, so `ext` is the active field, and the
        // caller guarantees that its bytes are still valid.
        unsafe { variable_data(event.data.ext) }
    } else {
        Vec::new()
    };
    Received {
        source: Addr {
            client: event.source.client,
            port: event.source.port,
        },
        port: event.dest.port,
        event: SeqEvent {
            kind: event.type_,
            data,
            ext,
        },
    }
}

/// Copies the bytes of a variable-length event.
///
/// # Safety
/// `ext` belongs to an event that alsa-lib returned and that is still valid.
unsafe fn variable_data(ext: alsa::snd_seq_ev_ext) -> Vec<u8> {
    // The top two bits of the length are flags.
    let (len, data) = ((ext.len & 0x3FFF_FFFF) as usize, ext.ptr);
    if data.is_null() || len == 0 {
        return Vec::new();
    }
    // SAFETY: the caller guarantees that `len` bytes at `data` are initialised and stay
    // unchanged during the call; the pointer is not null.
    unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec()
}

/// Seconds on `CLOCK_MONOTONIC`.
fn monotonic_seconds() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid place for the result. This clock always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

/// Starts a thread that calls `ready` whenever one of `fds` is, until the returned `Receiver`
/// is dropped or `ready` fails. `ready` returns how much it has read. The descriptors must stay
/// open as long as `ready` exists.
fn receive(
    mut fds: Vec<libc::pollfd>,
    mut ready: impl FnMut() -> Result<usize, i32> + Send + 'static,
) -> Result<Receiver, AlsaMidiError> {
    let (stop, writer) = pipe().map_err(|_| AlsaMidiError::ThreadStart)?;
    fds.push(libc::pollfd {
        fd: stop.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    let body = move || {
        // Owned here, so that its descriptor stays open.
        let _stop: PipeReader = stop;
        loop {
            // SAFETY: `fds` is a valid array of its length. A descriptor that was closed would
            // give an error or a spurious wake-up, never undefined behaviour.
            let count = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
            if count < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                    continue;
                }
                return;
            }
            if fds.last().is_none_or(|stop| stop.revents != 0) {
                return;
            }
            match ready() {
                // Something is ready but cannot be read: do not spin on it.
                Ok(0) => sleep(Duration::from_millis(1)),
                Ok(_) => {}
                Err(_) => return,
            }
        }
    };
    let thread = Thread::builder("syrp-midi-alsa")
        .priority(Priority::High)
        .drop_timeout(Duration::ZERO)
        .spawn(move |_| body())
        .map_err(|_| AlsaMidiError::ThreadStart)?;
    Ok(Receiver {
        stop: Some(writer),
        thread: Some(thread),
    })
}

/// Keeps a receive thread running, and waits for it to end when dropped.
struct Receiver {
    stop: Option<PipeWriter>,
    thread: Option<ThreadHandle>,
}

impl Drop for Receiver {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take()
            && thread.id() != current_thread_id()
        {
            // It ends after the callback it may be running. If that takes longer, let it go.
            let _ = thread.stop(Duration::from_secs(5));
        }
        // On the receive thread itself the handle's drop, which waits for no time, detaches it.
    }
}

/// The ALSA sequencer as a MIDI backend: one sequencer client with its receive thread.
///
/// Inputs are the readable, subscribable ports of other clients, outputs their writable ones.
/// Messages arrive on a thread that this type owns, stamped with the time of their receipt in
/// seconds on `CLOCK_MONOTONIC`. A [`DeviceId`] is made of the client's and the port's name.
/// Open ports keep working after the device type is dropped.
/// ```no_run
/// use syrp_device_api::MidiDeviceType;
/// use syrp_midi_alsa::AlsaMidiDeviceType;
/// let midi = AlsaMidiDeviceType::new("My Synth")?;
/// for input in midi.inputs() {
///     println!("{} ({})", input.name(), input.id());
/// }
/// # Ok::<(), syrp_midi_alsa::AlsaMidiError>(())
/// ```
pub struct AlsaMidiDeviceType {
    receiver: Arc<Receiver>,
    backend: Arc<Backend<LinuxSeq>>,
}

impl AlsaMidiDeviceType {
    /// Opens a sequencer client. Other programs show `client_name`, cut to 63 bytes.
    ///
    /// # Errors
    /// [`AlsaMidiError::Open`] if there is no sequencer (the `snd-seq` kernel module is not
    /// loaded, or the user may not use `/dev/snd/seq`), and [`AlsaMidiError::PortCreate`],
    /// [`AlsaMidiError::Connect`] or [`AlsaMidiError::ThreadStart`] if setting it up fails.
    /// ```no_run
    /// let midi = syrp_midi_alsa::AlsaMidiDeviceType::new("My Synth")?;
    /// # Ok::<(), syrp_midi_alsa::AlsaMidiError>(())
    /// ```
    pub fn new(client_name: &str) -> Result<Self, AlsaMidiError> {
        let open = |errno| AlsaMidiError::Open { errno };
        let seq = LinuxSeq::open(client_name).map_err(open)?;
        let backend = Arc::new(Backend::new(seq, seq_name(client_name))?);
        let fds = backend.with_seq(|seq| seq.poll_fds()).map_err(open)?;
        let shared = Arc::clone(&backend);
        let receiver = Arc::new(receive(fds, move || shared.pump(monotonic_seconds))?);
        Ok(AlsaMidiDeviceType { receiver, backend })
    }

    /// Creates a port that other programs can send MIDI to. It delivers to `callback` once
    /// started, and disappears when the returned input is dropped.
    ///
    /// # Errors
    /// [`AlsaMidiError::PortCreate`] if ALSA refuses the port.
    /// ```no_run
    /// let midi = syrp_midi_alsa::AlsaMidiDeviceType::new("My Synth")?;
    /// let mut input = midi.create_virtual_input("Notes", Box::new(|m: &syrp_midi::MidiMessage| {
    ///     println!("{m:?}");
    /// }))?;
    /// input.start()?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[doc(alias = "createNewDevice")]
    pub fn create_virtual_input(
        &self,
        name: &str,
        callback: Box<dyn MidiInputCallback>,
    ) -> Result<Box<dyn MidiInput>, AlsaMidiError> {
        let keep = Arc::clone(&self.receiver);
        backend::virtual_input(&self.backend, keep, &seq_name(name), callback)
    }

    /// Creates a port that other programs can receive MIDI from. It disappears when the
    /// returned output is dropped. Sending with nobody connected succeeds and does nothing.
    ///
    /// # Errors
    /// [`AlsaMidiError::PortCreate`] if ALSA refuses the port.
    /// ```no_run
    /// let midi = syrp_midi_alsa::AlsaMidiDeviceType::new("My Sequencer")?;
    /// let mut output = midi.create_virtual_output("Clock")?;
    /// output.send(&syrp_midi::MidiMessage::from_bytes(&[0xF8])?)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[doc(alias = "createNewDevice")]
    pub fn create_virtual_output(&self, name: &str) -> Result<Box<dyn MidiOutput>, AlsaMidiError> {
        let keep = Arc::clone(&self.receiver);
        backend::virtual_output(&self.backend, keep, &seq_name(name))
    }
}

impl fmt::Debug for AlsaMidiDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlsaMidiDeviceType").finish_non_exhaustive()
    }
}

impl MidiDeviceType for AlsaMidiDeviceType {
    fn name(&self) -> &str {
        "ALSA"
    }

    fn inputs(&self) -> Vec<DeviceInfo> {
        self.backend.devices(Direction::Input)
    }

    fn outputs(&self) -> Vec<DeviceInfo> {
        self.backend.devices(Direction::Output)
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
    ) -> Result<Box<dyn MidiInput>, DeviceError> {
        backend::open_input(&self.backend, Arc::clone(&self.receiver), id, callback)
    }

    fn open_output(&self, id: &DeviceId) -> Result<Box<dyn MidiOutput>, DeviceError> {
        backend::open_output(&self.backend, Arc::clone(&self.receiver), id)
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.backend.set_notifier(notifier);
    }
}
