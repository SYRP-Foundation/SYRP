// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Real drivers, through the C++ shim that the build script compiles against the user's SDK.

mod ffi;
mod thread;

use std::ptr::NonNull;

use syrp_device_api::DeviceId;

use crate::driver::{AsioDriver, BufferLimits, Channel, Direction, Halves, OutputReady};
use crate::error::{AsioError, AsioErrorKind};
use crate::host::{HOST, Message, Query};
use crate::sample::{Encoding, SampleType};
use thread::DriverThread;

static HOST_TABLE: ffi::HostTable = ffi::HostTable {
    buffer_switch: on_buffer_switch,
    sample_rate_changed: on_sample_rate_changed,
    message: on_message,
};

extern "C" fn on_buffer_switch(half: i32) {
    if let Ok(half) = usize::try_from(half) {
        HOST.buffer_switch(half);
    }
}

extern "C" fn on_sample_rate_changed(rate: f64) {
    HOST.sample_rate_changed(rate);
}

extern "C" fn on_message(message: i32, subject: i32) -> i32 {
    let message = match message {
        ffi::IS_SUPPORTED => Message::IsSupported(query(subject)),
        ffi::ENGINE_VERSION => Message::EngineVersion,
        ffi::RESET_REQUEST => Message::ResetRequest,
        ffi::BUFFER_SIZE_CHANGE => Message::BufferSizeChange,
        ffi::RESYNC_REQUEST => Message::ResyncRequest,
        ffi::LATENCIES_CHANGED => Message::LatenciesChanged,
        ffi::OVERLOAD => Message::Overload,
        ffi::SUPPORTS_TIME_INFO => Message::SupportsTimeInfo,
        ffi::SUPPORTS_TIME_CODE => Message::SupportsTimeCode,
        _ => Message::Unknown,
    };
    HOST.message(message)
}

fn query(subject: i32) -> Option<Query> {
    Some(match subject {
        ffi::IS_SUPPORTED => Query::IsSupported,
        ffi::ENGINE_VERSION => Query::EngineVersion,
        ffi::RESET_REQUEST => Query::ResetRequest,
        ffi::BUFFER_SIZE_CHANGE => Query::BufferSizeChange,
        ffi::RESYNC_REQUEST => Query::ResyncRequest,
        ffi::LATENCIES_CHANGED => Query::LatenciesChanged,
        ffi::OVERLOAD => Query::Overload,
        ffi::SUPPORTS_TIME_INFO => Query::SupportsTimeInfo,
        ffi::SUPPORTS_TIME_CODE => Query::SupportsTimeCode,
        _ => return None,
    })
}

/// A loaded driver's address.
#[derive(Clone, Copy)]
struct Raw(ffi::RawDriver);

// SAFETY: the address is only used on the driver's own thread, except for the output-ready
// call, which ASIO allows from the thread that runs the buffer switch.
unsafe impl Send for Raw {}
// SAFETY: as for `Send`.
unsafe impl Sync for Raw {}

impl Raw {
    /// The address. A method, so that closures capture the whole `Raw` and stay `Send`.
    fn get(self) -> ffi::RawDriver {
        self.0
    }
}

/// A driver and the thread it lives on.
struct SdkDriver {
    raw: Raw,
    thread: DriverThread,
    has_buffers: bool,
}

/// Loads the driver whose class id is `id`.
pub(crate) fn load(id: &DeviceId) -> Result<Box<dyn AsioDriver>, AsioError> {
    let thread = DriverThread::spawn()?;
    let clsid: Vec<u16> = id.as_str().encode_utf16().chain([0]).collect();
    let (hresult, raw) = thread.call(move || {
        let mut raw = std::ptr::null_mut();
        // SAFETY: `clsid` is null-terminated and `raw` is a valid place for the result; this is
        // the driver thread, which is in a COM apartment.
        let hresult = unsafe { ffi::syrp_asio_load(clsid.as_ptr(), &raw mut raw) };
        (hresult, Raw(raw))
    })?;
    if hresult < 0 || raw.get().is_null() {
        let kind = AsioErrorKind::LoadFailed;
        return Err(AsioError::with_code(kind, "load driver", hresult));
    }
    Ok(Box::new(SdkDriver {
        raw,
        thread,
        has_buffers: false,
    }))
}

/// Turns a driver's return code into a result.
fn check(operation: &'static str, code: i32) -> Result<(), AsioError> {
    let kind = match ffi::syrp_asio_status(code) {
        0 => return Ok(()),
        1 => AsioErrorKind::HardwareMissing,
        _ => AsioErrorKind::CallFailed,
    };
    Err(AsioError::with_code(kind, operation, code))
}

/// A count or latency, which a driver must not report as negative.
fn unsigned(operation: &'static str, value: i32) -> Result<u32, AsioError> {
    u32::try_from(value).map_err(|_| AsioError::new(AsioErrorKind::InvalidReport, operation))
}

impl SdkDriver {
    /// Runs `f` with the driver's address on the driver's thread and checks the code it
    /// returns beside its result.
    fn call<R: Send + 'static>(
        &self,
        operation: &'static str,
        f: impl FnOnce(ffi::RawDriver) -> (i32, R) + Send + 'static,
    ) -> Result<R, AsioError> {
        let raw = self.raw;
        let (code, result) = self.thread.call(move || f(raw.get()))?;
        check(operation, code)?;
        Ok(result)
    }
}

// Every `unsafe` block below runs inside `SdkDriver::call`, so on the driver's thread, with the
// address of a driver that stays loaded until `drop`.
impl AsioDriver for SdkDriver {
    fn init(&mut self) -> Result<(), AsioError> {
        let raw = self.raw;
        // SAFETY: a loaded driver, on its own thread.
        let ok = self
            .thread
            .call(move || unsafe { ffi::syrp_asio_init(raw.get()) })?;
        if ok == 1 {
            Ok(())
        } else {
            Err(AsioError::new(AsioErrorKind::InitFailed, "init driver"))
        }
    }

    fn channel_counts(&mut self) -> Result<(u32, u32), AsioError> {
        let operation = "get channel counts";
        let (inputs, outputs) = self.call(operation, |driver| {
            let (mut inputs, mut outputs) = (0, 0);
            // SAFETY: a loaded driver, on its own thread; both results are valid places.
            let code =
                unsafe { ffi::syrp_asio_channel_counts(driver, &raw mut inputs, &raw mut outputs) };
            (code, (inputs, outputs))
        })?;
        Ok((unsigned(operation, inputs)?, unsigned(operation, outputs)?))
    }

    fn channel(&mut self, direction: Direction, index: u32) -> Result<Channel, AsioError> {
        let is_input = i32::from(direction == Direction::Input);
        self.call("get channel info", move |driver| {
            let mut name = [0_u16; ffi::NAME_LEN];
            let [mut bytes, mut bits, mut is_float, mut big_endian] = [0_i32; 4];
            // SAFETY: a loaded driver, on its own thread; `name` has the `NAME_LEN` units the
            // shim may write and the other results are valid places.
            let code = unsafe {
                ffi::syrp_asio_channel(
                    driver,
                    is_input,
                    index as i32,
                    name.as_mut_ptr(),
                    &raw mut bytes,
                    &raw mut bits,
                    &raw mut is_float,
                    &raw mut big_endian,
                )
            };
            let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
            let encoding = match (bytes, is_float) {
                (2, 0) => Some(Encoding::I16),
                (3, 0) => Some(Encoding::I24),
                (4, 0) => Some(Encoding::I32 { bits: bits as u32 }),
                (4, 1) => Some(Encoding::F32),
                (8, 1) => Some(Encoding::F64),
                _ => None,
            };
            let channel = Channel {
                name: String::from_utf16_lossy(&name[..len]),
                sample_type: encoding.map(|encoding| SampleType {
                    encoding,
                    big_endian: big_endian != 0,
                }),
            };
            (code, channel)
        })
    }

    fn buffer_limits(&mut self) -> Result<BufferLimits, AsioError> {
        self.call("get buffer sizes", |driver| {
            let [mut min, mut max, mut preferred, mut granularity] = [0; 4];
            // SAFETY: a loaded driver, on its own thread; the results are valid places.
            let code = unsafe {
                ffi::syrp_asio_buffer_limits(
                    driver,
                    &raw mut min,
                    &raw mut max,
                    &raw mut preferred,
                    &raw mut granularity,
                )
            };
            let limits = BufferLimits {
                min,
                max,
                preferred,
                granularity,
            };
            (code, limits)
        })
    }

    fn latencies(&mut self) -> Result<(u32, u32), AsioError> {
        let operation = "get latencies";
        let (input, output) = self.call(operation, |driver| {
            let (mut input, mut output) = (0, 0);
            // SAFETY: a loaded driver, on its own thread; both results are valid places.
            let code = unsafe { ffi::syrp_asio_latencies(driver, &raw mut input, &raw mut output) };
            (code, (input, output))
        })?;
        Ok((unsigned(operation, input)?, unsigned(operation, output)?))
    }

    fn supports_rate(&mut self, rate: f64) -> bool {
        // SAFETY: a loaded driver, on its own thread.
        let supports = move |driver| (unsafe { ffi::syrp_asio_supports_rate(driver, rate) }, ());
        self.call("query sample rate", supports).is_ok()
    }

    fn sample_rate(&mut self) -> Result<f64, AsioError> {
        self.call("get sample rate", |driver| {
            let mut rate = 0.0;
            // SAFETY: a loaded driver, on its own thread; `rate` is a valid place.
            let code = unsafe { ffi::syrp_asio_sample_rate(driver, &raw mut rate) };
            (code, rate)
        })
    }

    fn set_sample_rate(&mut self, rate: f64) -> Result<(), AsioError> {
        // SAFETY: a loaded driver, on its own thread.
        let set = move |driver| (unsafe { ffi::syrp_asio_set_sample_rate(driver, rate) }, ());
        self.call("set sample rate", set)
    }

    fn create_buffers(
        &mut self,
        channels: &[(Direction, u32)],
        frames: u32,
    ) -> Result<Vec<Halves>, AsioError> {
        let is_input: Vec<i32> = channels
            .iter()
            .map(|(direction, _)| i32::from(*direction == Direction::Input))
            .collect();
        let indices: Vec<i32> = channels.iter().map(|(_, index)| *index as i32).collect();
        let halves = self.call("create buffers", move |driver| {
            let count = is_input.len();
            let mut halves = vec![std::ptr::null_mut::<u8>(); 2 * count];
            // SAFETY: a loaded driver, on its own thread; `is_input` and `indices` have `count`
            // entries, `halves` has two per channel, and the shim copies the host table.
            let code = unsafe {
                ffi::syrp_asio_create_buffers(
                    driver,
                    is_input.as_ptr(),
                    indices.as_ptr(),
                    count as i32,
                    frames as i32,
                    &raw const HOST_TABLE,
                    halves.as_mut_ptr(),
                )
            };
            let halves: Option<Vec<Halves>> = halves
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[a, b]| Some(Halves([NonNull::new(*a)?, NonNull::new(*b)?])))
                .collect();
            (code, halves)
        })?;
        self.has_buffers = true;
        let kind = AsioErrorKind::InvalidReport;
        halves.ok_or(AsioError::new(kind, "create buffers"))
    }

    fn dispose_buffers(&mut self) {
        if std::mem::take(&mut self.has_buffers) {
            // SAFETY: a loaded driver, on its own thread.
            let dispose = |driver| (unsafe { ffi::syrp_asio_dispose_buffers(driver) }, ());
            // Nothing can be done about a failure; unloading the driver follows.
            let _failed = self.call("dispose buffers", dispose);
        }
    }

    fn output_ready(&mut self) -> Option<OutputReady> {
        // SAFETY: a loaded driver, on its own thread.
        let probe = |driver| (unsafe { ffi::syrp_asio_signal_output_ready(driver) }, ());
        self.call("signal output ready", probe).ok()?;
        let raw = self.raw;
        Some(Box::new(move || {
            // SAFETY: the driver outlives this closure (`AsioDriver::output_ready` ends its
            // validity at drop), and ASIO has the host make this call from the buffer switch.
            let _checked_once = unsafe { ffi::syrp_asio_signal_output_ready(raw.get()) };
        }))
    }

    fn start(&mut self) -> Result<(), AsioError> {
        // SAFETY: a loaded driver, on its own thread.
        let start = |driver| (unsafe { ffi::syrp_asio_start(driver) }, ());
        self.call("start", start)
    }

    fn stop(&mut self) -> Result<(), AsioError> {
        // SAFETY: a loaded driver, on its own thread.
        let stop = |driver| (unsafe { ffi::syrp_asio_stop(driver) }, ());
        self.call("stop", stop)
    }

    fn control_panel(&mut self) -> Result<(), AsioError> {
        // SAFETY: a loaded driver, on its own thread.
        let show = |driver| (unsafe { ffi::syrp_asio_control_panel(driver) }, ());
        self.call("show control panel", show)
    }
}

impl Drop for SdkDriver {
    fn drop(&mut self) {
        self.dispose_buffers();
        let raw = self.raw;
        // SAFETY: a loaded driver, on its own thread, and released once: `raw` is not used
        // again, because the output-ready closure is dropped before the driver.
        let unload = move || unsafe { ffi::syrp_asio_unload(raw.get()) };
        let _thread_died = self.thread.call(unload);
    }
}
