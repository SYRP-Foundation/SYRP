// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Event-driven WASAPI streams.

use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_ERROR,
    AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IAudioClient3,
    IAudioRenderClient, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

use crate::WasapiError;
use crate::com::{ComEndpoint, failed, write_format};
use crate::endpoint::{Endpoint, Flow, Packet, Sharing, Stream, Streaming};
use crate::format::{WireFormat, frames_to_hns};

/// How long one wait lasts at most, and so how late a stop request can be noticed when no
/// buffer events come.
const WAIT_MS: u32 = 100;

/// An auto-reset event, closed on drop.
struct Event(HANDLE);

impl Event {
    fn new() -> Result<Self, WasapiError> {
        // SAFETY: default security, no name; the handle is closed exactly once, in `drop`.
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) };
        handle.map(Event).map_err(failed("CreateEventW"))
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateEventW and nothing uses it after this. Closing a
        // valid handle does not fail, and there is nothing to do if it did.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

enum Service {
    Render(IAudioRenderClient),
    Capture(IAudioCaptureClient),
}

/// An initialised stream. Fields drop in order: the service, the client, then the event that
/// the client signals.
pub(crate) struct ComStream {
    service: Service,
    client: IAudioClient,
    event: Event,
    /// Bytes in one frame.
    frame: usize,
    capacity: u32,
    opened: Instant,
}

impl Streaming for ComEndpoint {
    type Stream = ComStream;

    fn open(&self, format: &WireFormat, sharing: Sharing) -> Result<ComStream, WasapiError> {
        let client = self.initialised_client(format, sharing)?;
        let event = Event::new()?;
        // SAFETY: a live interface and a live event handle. The stream closes the handle only
        // after it has released the client.
        unsafe { client.SetEventHandle(event.0) }
            .map_err(failed("IAudioClient::SetEventHandle"))?;
        // SAFETY: a live, initialised client.
        let capacity = unsafe { client.GetBufferSize() };
        let service = match self.flow()? {
            // SAFETY: a live, initialised client of a render endpoint.
            Flow::Render => unsafe { client.GetService() }.map(Service::Render),
            // SAFETY: a live, initialised client of a capture endpoint.
            Flow::Capture => unsafe { client.GetService() }.map(Service::Capture),
        };
        Ok(ComStream {
            service: service.map_err(failed("IAudioClient::GetService"))?,
            capacity: capacity.map_err(failed("IAudioClient::GetBufferSize"))?,
            client,
            event,
            frame: usize::from(format.channels) * usize::from(format.encoding.bytes()),
            opened: Instant::now(),
        })
    }
}

impl ComEndpoint {
    fn new_client<T: Interface>(&self, call: &'static str) -> Result<T, WasapiError> {
        // SAFETY: a live interface; audio clients take no activation parameters.
        unsafe { self.device.Activate(CLSCTX_ALL, None) }.map_err(failed(call))
    }

    /// A client initialised for event-driven buffering. A client can be initialised only once,
    /// so each attempt activates a new one.
    fn initialised_client(
        &self,
        format: &WireFormat,
        sharing: Sharing,
    ) -> Result<IAudioClient, WasapiError> {
        const ACTIVATE: &str = "IMMDevice::Activate(IAudioClient)";
        const INITIALIZE: &str = "IAudioClient::Initialize";
        let wave = write_format(format);
        let wave: *const WAVEFORMATEXTENSIBLE = &wave;
        let wave: *const WAVEFORMATEX = wave.cast();
        match sharing {
            Sharing::Engine { buffer } => {
                let client: IAudioClient = self.new_client(ACTIVATE)?;
                let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                let length = frames_to_hns(buffer, format.rate) as i64;
                // SAFETY: a live interface; `wave` points to a whole WAVEFORMATEXTENSIBLE on
                // this frame. Shared streams take a period of 0.
                unsafe {
                    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, length, 0, wave, None)
                }
                .map_err(failed(INITIALIZE))?;
                Ok(client)
            }
            Sharing::LowLatency { period } => {
                let client: IAudioClient3 =
                    self.new_client("IMMDevice::Activate(IAudioClient3)")?;
                let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
                // SAFETY: a live interface; `wave` points to a whole WAVEFORMATEXTENSIBLE on
                // this frame.
                unsafe { client.InitializeSharedAudioStream(flags, period, wave, None) }
                    .map_err(failed("IAudioClient3::InitializeSharedAudioStream"))?;
                client
                    .cast()
                    .map_err(failed("IAudioClient3::QueryInterface(IAudioClient)"))
            }
            Sharing::Exclusive { period } => {
                let exclusive = |client: &IAudioClient, frames| {
                    let length = frames_to_hns(frames, format.rate) as i64;
                    // SAFETY: a live interface; `wave` points to a whole WAVEFORMATEXTENSIBLE
                    // that outlives this closure. Exclusive event-driven streams need the
                    // buffer length and the period to be equal.
                    unsafe {
                        client.Initialize(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            length,
                            length,
                            wave,
                            None,
                        )
                    }
                };
                let client: IAudioClient = self.new_client(ACTIVATE)?;
                match exclusive(&client, period) {
                    Ok(()) => Ok(client),
                    Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                        // SAFETY: a live interface; after this failure Microsoft documents the
                        // call as returning the next aligned size.
                        let aligned = unsafe { client.GetBufferSize() }
                            .map_err(failed("IAudioClient::GetBufferSize"))?;
                        drop(client);
                        let client: IAudioClient = self.new_client(ACTIVATE)?;
                        exclusive(&client, aligned).map_err(failed(INITIALIZE))?;
                        Ok(client)
                    }
                    Err(e) => Err(failed(INITIALIZE)(e)),
                }
            }
        }
    }
}

/// `Ok(None)` when Windows had no buffer to give, which only costs this pass.
fn unless_unavailable<T>(
    result: windows::core::Result<T>,
    call: &'static str,
) -> Result<Option<T>, WasapiError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code() == AUDCLNT_E_BUFFER_ERROR => Ok(None),
        Err(e) => Err(failed(call)(e)),
    }
}

impl Stream for ComStream {
    fn capacity(&self) -> u32 {
        self.capacity
    }

    fn latency(&self) -> Result<i64, WasapiError> {
        // SAFETY: a live, initialised client.
        unsafe { self.client.GetStreamLatency() }.map_err(failed("IAudioClient::GetStreamLatency"))
    }

    fn start(&mut self) -> Result<(), WasapiError> {
        // SAFETY: a live, initialised client with its event handle set.
        unsafe { self.client.Start() }.map_err(failed("IAudioClient::Start"))
    }

    fn stop(&mut self) -> Result<(), WasapiError> {
        // SAFETY: a live, initialised client.
        unsafe { self.client.Stop() }.map_err(failed("IAudioClient::Stop"))?;
        // SAFETY: as above; the stream is stopped and no buffer is held, as Reset requires.
        unsafe { self.client.Reset() }.map_err(failed("IAudioClient::Reset"))
    }

    fn wait(&mut self) -> Result<bool, WasapiError> {
        // SAFETY: `self.event` is a live event handle.
        match unsafe { WaitForSingleObject(self.event.0, WAIT_MS) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(failed("WaitForSingleObject")(
                windows::core::Error::from_thread(),
            )),
        }
    }

    fn now(&self) -> u64 {
        u64::try_from(self.opened.elapsed().as_nanos() / 100).unwrap_or(u64::MAX)
    }

    fn padding(&self) -> Result<u32, WasapiError> {
        // SAFETY: a live, initialised client.
        unsafe { self.client.GetCurrentPadding() }
            .map_err(failed("IAudioClient::GetCurrentPadding"))
    }

    fn write(&mut self, frames: u32, fill: impl FnOnce(&mut [u8])) -> Result<bool, WasapiError> {
        let Service::Render(render) = &self.service else {
            return Ok(false);
        };
        // SAFETY: a live interface on the thread that will release the buffer.
        let data = unless_unavailable(
            unsafe { render.GetBuffer(frames) },
            "IAudioRenderClient::GetBuffer",
        )?;
        let Some(data) = data.filter(|d| !d.is_null()) else {
            return Ok(false);
        };
        // SAFETY: a successful GetBuffer lends `frames` whole frames of writable memory until
        // ReleaseBuffer, and nothing else touches them meanwhile. Bytes need no alignment.
        fill(unsafe { std::slice::from_raw_parts_mut(data, frames as usize * self.frame) });
        // SAFETY: releases the buffer obtained above, on the same thread, with its full size.
        unsafe { render.ReleaseBuffer(frames, 0) }
            .map_err(failed("IAudioRenderClient::ReleaseBuffer"))?;
        Ok(true)
    }

    fn read(&mut self, take: impl FnOnce(Packet<'_>)) -> Result<bool, WasapiError> {
        let Service::Capture(capture) = &self.service else {
            return Ok(false);
        };
        let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
        let mut position = 0u64;
        // SAFETY: a live interface on the thread that will release the packet; every
        // out-pointer is valid for the call.
        let got = unsafe {
            capture.GetBuffer(
                &mut data,
                &mut frames,
                &mut flags,
                Some(&mut position),
                None,
            )
        };
        let got = unless_unavailable(got, "IAudioCaptureClient::GetBuffer")?;
        // An empty buffer is a success with no frames, and needs no release.
        if got.is_none() || frames == 0 {
            return Ok(false);
        }
        let has = |flag: i32| flags & flag as u32 != 0;
        let wire = if data.is_null() {
            &[]
        } else {
            // SAFETY: a successful GetBuffer lends `frames` whole frames of readable memory
            // until ReleaseBuffer, which comes after `take` has returned.
            unsafe { std::slice::from_raw_parts(data, frames as usize * self.frame) }
        };
        take(Packet {
            wire,
            frames,
            position,
            discontinuity: has(AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0),
            silent: has(AUDCLNT_BUFFERFLAGS_SILENT.0) || data.is_null(),
        });
        // SAFETY: releases the packet obtained above, on the same thread, with its full size.
        unsafe { capture.ReleaseBuffer(frames) }
            .map_err(failed("IAudioCaptureClient::ReleaseBuffer"))?;
        Ok(true)
    }
}
