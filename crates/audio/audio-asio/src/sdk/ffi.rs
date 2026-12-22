// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `src/sdk/shim.cpp` as Rust sees it. Keep the two in step.

use std::ffi::c_void;

/// An `IASIO*`, opaque here.
pub(super) type RawDriver = *mut c_void;
/// A Win32 event handle.
pub(super) type RawEvent = *mut c_void;

/// `SyrpHost` in the shim.
#[repr(C)]
pub(super) struct HostTable {
    pub(super) buffer_switch: extern "C" fn(half: i32),
    pub(super) sample_rate_changed: extern "C" fn(rate: f64),
    pub(super) message: extern "C" fn(message: i32, subject: i32) -> i32,
}

// `SyrpMessage` in the shim.
pub(super) const IS_SUPPORTED: i32 = 1;
pub(super) const ENGINE_VERSION: i32 = 2;
pub(super) const RESET_REQUEST: i32 = 3;
pub(super) const BUFFER_SIZE_CHANGE: i32 = 4;
pub(super) const RESYNC_REQUEST: i32 = 5;
pub(super) const LATENCIES_CHANGED: i32 = 6;
pub(super) const OVERLOAD: i32 = 7;
pub(super) const SUPPORTS_TIME_INFO: i32 = 8;
pub(super) const SUPPORTS_TIME_CODE: i32 = 9;

/// Room for a channel name, in UTF-16 units.
pub(super) const NAME_LEN: usize = 64;

// SAFETY (of the declarations): each signature matches its definition in shim.cpp, where `int`
// is `i32`, `double` is `f64` and `wchar_t` is `u16` on Windows.
unsafe extern "C" {
    pub(super) fn syrp_asio_event_new() -> RawEvent;
    pub(super) fn syrp_asio_event_set(event: RawEvent);
    pub(super) fn syrp_asio_event_free(event: RawEvent);
    pub(super) fn syrp_asio_thread_enter() -> i32;
    pub(super) fn syrp_asio_thread_leave();
    pub(super) fn syrp_asio_wait(event: RawEvent);

    pub(super) fn syrp_asio_load(clsid: *const u16, driver: *mut RawDriver) -> i32;
    pub(super) fn syrp_asio_unload(driver: RawDriver);
    pub(super) fn syrp_asio_init(driver: RawDriver) -> i32;

    pub(super) safe fn syrp_asio_status(code: i32) -> i32;
    pub(super) fn syrp_asio_channel_counts(d: RawDriver, i: *mut i32, o: *mut i32) -> i32;
    pub(super) fn syrp_asio_channel(
        driver: RawDriver,
        is_input: i32,
        index: i32,
        name: *mut u16,
        bytes: *mut i32,
        bits: *mut i32,
        is_float: *mut i32,
        big_endian: *mut i32,
    ) -> i32;
    pub(super) fn syrp_asio_buffer_limits(
        driver: RawDriver,
        min: *mut i32,
        max: *mut i32,
        preferred: *mut i32,
        granularity: *mut i32,
    ) -> i32;
    pub(super) fn syrp_asio_latencies(d: RawDriver, i: *mut i32, o: *mut i32) -> i32;
    pub(super) fn syrp_asio_supports_rate(driver: RawDriver, rate: f64) -> i32;
    pub(super) fn syrp_asio_sample_rate(driver: RawDriver, rate: *mut f64) -> i32;
    pub(super) fn syrp_asio_set_sample_rate(driver: RawDriver, rate: f64) -> i32;
    pub(super) fn syrp_asio_create_buffers(
        driver: RawDriver,
        is_input: *const i32,
        channels: *const i32,
        count: i32,
        frames: i32,
        host: *const HostTable,
        halves: *mut *mut u8,
    ) -> i32;
    pub(super) fn syrp_asio_dispose_buffers(driver: RawDriver) -> i32;
    pub(super) fn syrp_asio_start(driver: RawDriver) -> i32;
    pub(super) fn syrp_asio_stop(driver: RawDriver) -> i32;
    pub(super) fn syrp_asio_control_panel(driver: RawDriver) -> i32;
    pub(super) fn syrp_asio_signal_output_ready(driver: RawDriver) -> i32;
}
