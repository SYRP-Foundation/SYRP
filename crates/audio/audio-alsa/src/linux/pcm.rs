// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Pcm`] over alsa-lib.
//!
//! `alsa-sys` is used directly, not the `alsa` crate, because that crate cannot open a PCM
//! from a configuration text (`snd_pcm_open_lconf`).

use std::ffi::{CString, c_int, c_uint};
use std::ptr::{self, NonNull};
use std::time::Duration;

use alsa_sys as ffi;
use syrp_audio_basics::convert::SampleFormat;

use crate::pcm::{Direction, Errno, FORMATS, HwActual, HwCaps, HwRequest, Pcm, PcmSource, RATES};

/// Turns alsa-lib's "negative means errno" results into a `Result`.
pub(super) fn check(code: c_int) -> Result<c_int, Errno> {
    if code < 0 { Err(Errno(code)) } else { Ok(code) }
}

fn check_frames(code: ffi::snd_pcm_sframes_t) -> Result<usize, Errno> {
    usize::try_from(code).map_err(|_| Errno(i32::try_from(code).unwrap_or(Errno::INVAL.0)))
}

/// The alsa-lib format, in the little-endian layout the engine converts to and from.
const fn format_code(format: SampleFormat) -> ffi::snd_pcm_format_t {
    match format {
        SampleFormat::Float32 => ffi::SND_PCM_FORMAT_FLOAT_LE,
        SampleFormat::Int32 => ffi::SND_PCM_FORMAT_S32_LE,
        SampleFormat::Int24In32 => ffi::SND_PCM_FORMAT_S24_LE,
        SampleFormat::Int24 => ffi::SND_PCM_FORMAT_S24_3LE,
        // `FORMATS` holds nothing else.
        _ => ffi::SND_PCM_FORMAT_S16_LE,
    }
}

/// An alsa-lib configuration tree, freed on drop.
struct Config(NonNull<ffi::snd_config_t>);

impl Config {
    fn parse(text: &str) -> Result<Self, Errno> {
        let mut top = ptr::null_mut();
        // SAFETY: `text` is valid for `text.len()` bytes during the call, which copies what it
        // needs, and `top` receives a new tree that this value owns.
        check(unsafe { ffi::snd_config_load_string(&mut top, text.as_ptr().cast(), text.len()) })?;
        NonNull::new(top).map(Config).ok_or(Errno::INVAL)
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a tree from `snd_config_load_string` that nothing else owns.
        unsafe { ffi::snd_config_delete(self.0.as_ptr()) };
    }
}

/// Hardware parameters, freed on drop.
struct HwParams(NonNull<ffi::snd_pcm_hw_params_t>);

impl Drop for HwParams {
    fn drop(&mut self) {
        // SAFETY: allocated by `snd_pcm_hw_params_malloc` and freed only here.
        unsafe { ffi::snd_pcm_hw_params_free(self.0.as_ptr()) };
    }
}

/// Software parameters, freed on drop.
struct SwParams(NonNull<ffi::snd_pcm_sw_params_t>);

impl Drop for SwParams {
    fn drop(&mut self) {
        // SAFETY: allocated by `snd_pcm_sw_params_malloc` and freed only here.
        unsafe { ffi::snd_pcm_sw_params_free(self.0.as_ptr()) };
    }
}

/// An open alsa-lib PCM handle in non-blocking mode, closed on drop.
pub(crate) struct AlsaPcm {
    handle: NonNull<ffi::snd_pcm_t>,
    /// Bytes in one interleaved frame; 0 until configured.
    frame_bytes: usize,
}

// SAFETY: alsa-lib handles have no thread affinity; the value owns its handle and every use
// needs `&mut self`, so only one thread touches it at a time.
unsafe impl Send for AlsaPcm {}

impl AlsaPcm {
    pub fn open(source: &PcmSource, direction: Direction) -> Result<Self, Errno> {
        let c_string = |s: &str| CString::new(s).map_err(|_| Errno::INVAL);
        let stream = match direction {
            Direction::Capture => ffi::SND_PCM_STREAM_CAPTURE,
            Direction::Playback => ffi::SND_PCM_STREAM_PLAYBACK,
        };
        let mode = ffi::SND_PCM_NONBLOCK as c_int;
        let mut handle = ptr::null_mut();
        match source {
            PcmSource::Name(name) => {
                let name = c_string(name)?;
                // SAFETY: `name` is NUL-terminated and outlives the call; `handle` receives a
                // new PCM that this value owns.
                check(unsafe { ffi::snd_pcm_open(&mut handle, name.as_ptr(), stream, mode) })?;
            }
            PcmSource::Config { config, name } => {
                let (config, name) = (Config::parse(config)?, c_string(name)?);
                // SAFETY: as above; `config` is a valid tree that outlives the call, and
                // alsa-lib copies what the PCM needs from it.
                check(unsafe {
                    let config = config.0.as_ptr();
                    ffi::snd_pcm_open_lconf(&mut handle, name.as_ptr(), stream, mode, config)
                })?;
            }
        }
        let handle = NonNull::new(handle).ok_or(Errno::INVAL)?;
        Ok(AlsaPcm {
            handle,
            frame_bytes: 0,
        })
    }

    fn raw(&mut self) -> *mut ffi::snd_pcm_t {
        self.handle.as_ptr()
    }

    /// Every configuration the PCM allows with interleaved access.
    fn any_params(&mut self) -> Result<HwParams, Errno> {
        let mut raw = ptr::null_mut();
        // SAFETY: `raw` receives a new allocation, owned by the `HwParams` built next.
        check(unsafe { ffi::snd_pcm_hw_params_malloc(&mut raw) })?;
        let params = HwParams(NonNull::new(raw).ok_or(Errno::INVAL)?);
        let access = ffi::SND_PCM_ACCESS_RW_INTERLEAVED;
        // SAFETY: the handle is open and `raw` is a live parameter block for both calls.
        unsafe {
            check(ffi::snd_pcm_hw_params_any(self.raw(), raw))?;
            check(ffi::snd_pcm_hw_params_set_access(self.raw(), raw, access))?;
        }
        Ok(params)
    }
}

impl Drop for AlsaPcm {
    fn drop(&mut self) {
        // SAFETY: the handle is open and closed only here. Closing also unlinks it.
        unsafe { ffi::snd_pcm_close(self.handle.as_ptr()) };
    }
}

impl Pcm for AlsaPcm {
    fn caps(&mut self) -> Result<HwCaps, Errno> {
        let params = self.any_params()?;
        let (pcm, p) = (self.raw(), params.0.as_ptr());
        let (mut channels, mut rate) = ((0, 0), (0, 0));
        let (mut low, mut high) = (0, 0);
        // SAFETY: `p` is a live, filled parameter block and every out-pointer is a local of the
        // type the call writes. A null direction pointer is allowed.
        unsafe {
            check(ffi::snd_pcm_hw_params_get_channels_min(p, &mut channels.0))?;
            check(ffi::snd_pcm_hw_params_get_channels_max(p, &mut channels.1))?;
            check(ffi::snd_pcm_hw_params_get_rate_min(
                p,
                &mut rate.0,
                ptr::null_mut(),
            ))?;
            check(ffi::snd_pcm_hw_params_get_rate_max(
                p,
                &mut rate.1,
                ptr::null_mut(),
            ))?;
            check(ffi::snd_pcm_hw_params_get_period_size_min(
                p,
                &mut low,
                ptr::null_mut(),
            ))?;
            check(ffi::snd_pcm_hw_params_get_period_size_max(
                p,
                &mut high,
                ptr::null_mut(),
            ))?;
        }
        // SAFETY: the handle is open and `p` is live; testing does not change `p`.
        let rate_ok = |r: &u32| unsafe { ffi::snd_pcm_hw_params_test_rate(pcm, p, *r, 0) } == 0;
        // SAFETY: as above.
        let format_ok = |f: &SampleFormat| unsafe {
            ffi::snd_pcm_hw_params_test_format(pcm, p, format_code(*f)) == 0
        };
        let clamp = |frames| u32::try_from(frames).unwrap_or(u32::MAX);
        Ok(HwCaps {
            channels,
            rate,
            rates: RATES.into_iter().filter(rate_ok).collect(),
            period: (clamp(low), clamp(high)),
            formats: FORMATS.into_iter().filter(format_ok).collect(),
        })
    }

    fn set_hw(&mut self, request: &HwRequest) -> Result<HwActual, Errno> {
        // A handle that is already configured has to let go of that first; on a fresh one
        // this fails harmlessly.
        // SAFETY: the handle is open.
        unsafe { ffi::snd_pcm_hw_free(self.raw()) };
        let params = self.any_params()?;
        let (pcm, p) = (self.raw(), params.0.as_ptr());
        let mut rate: c_uint = request.rate;
        let mut period = ffi::snd_pcm_uframes_t::from(request.period);
        let mut periods: c_uint = request.periods;
        let mut buffer = 0;
        let format = format_code(request.format);
        let null = ptr::null_mut();
        // SAFETY: the handle is open, `p` is live, and the in-out pointers are locals of the
        // types the calls read and write. Null direction pointers mean "exactly".
        unsafe {
            check(ffi::snd_pcm_hw_params_set_format(pcm, p, format))?;
            check(ffi::snd_pcm_hw_params_set_channels(
                pcm,
                p,
                request.channels,
            ))?;
            check(ffi::snd_pcm_hw_params_set_rate_near(
                pcm, p, &mut rate, null,
            ))?;
            check(ffi::snd_pcm_hw_params_set_period_size_near(
                pcm,
                p,
                &mut period,
                null,
            ))?;
            check(ffi::snd_pcm_hw_params_set_periods_near(
                pcm,
                p,
                &mut periods,
                null,
            ))?;
            check(ffi::snd_pcm_hw_params(pcm, p))?;
            check(ffi::snd_pcm_hw_params_get_buffer_size(p, &mut buffer))?;
        }
        self.frame_bytes = request.channels as usize * request.format.bytes_per_sample();
        let frames = |n| u32::try_from(n).map_err(|_| Errno::INVAL);
        Ok(HwActual {
            rate,
            period: frames(period)?,
            buffer: frames(buffer)?,
        })
    }

    fn set_sw(&mut self, avail_min: u32, buffer: u32) -> Result<(), Errno> {
        let mut raw = ptr::null_mut();
        // SAFETY: `raw` receives a new allocation, owned by the `SwParams` built next.
        check(unsafe { ffi::snd_pcm_sw_params_malloc(&mut raw) })?;
        let _owner = SwParams(NonNull::new(raw).ok_or(Errno::INVAL)?);
        let pcm = self.raw();
        let mut boundary = 0;
        // SAFETY: the handle is open and configured, and `raw` is live. A start threshold at
        // the boundary is never reached, so only `snd_pcm_start` starts the stream.
        unsafe {
            check(ffi::snd_pcm_sw_params_current(pcm, raw))?;
            check(ffi::snd_pcm_sw_params_get_boundary(raw, &mut boundary))?;
            check(ffi::snd_pcm_sw_params_set_avail_min(
                pcm,
                raw,
                avail_min.into(),
            ))?;
            check(ffi::snd_pcm_sw_params_set_start_threshold(
                pcm, raw, boundary,
            ))?;
            check(ffi::snd_pcm_sw_params_set_stop_threshold(
                pcm,
                raw,
                buffer.into(),
            ))?;
            check(ffi::snd_pcm_sw_params(pcm, raw))?;
        }
        Ok(())
    }

    fn link(&mut self, other: &mut Self) -> Result<(), Errno> {
        // SAFETY: both handles are open and distinct (two `&mut`).
        check(unsafe { ffi::snd_pcm_link(self.raw(), other.raw()) }).map(drop)
    }

    fn prepare(&mut self) -> Result<(), Errno> {
        // SAFETY: the handle is open.
        check(unsafe { ffi::snd_pcm_prepare(self.raw()) }).map(drop)
    }

    fn start(&mut self) -> Result<(), Errno> {
        // SAFETY: the handle is open.
        check(unsafe { ffi::snd_pcm_start(self.raw()) }).map(drop)
    }

    fn halt(&mut self) -> Result<(), Errno> {
        // SAFETY: the handle is open.
        check(unsafe { ffi::snd_pcm_drop(self.raw()) }).map(drop)
    }

    fn resume(&mut self) -> Result<(), Errno> {
        // SAFETY: the handle is open.
        check(unsafe { ffi::snd_pcm_resume(self.raw()) }).map(drop)
    }

    fn wait(&mut self, timeout: Duration) -> Result<bool, Errno> {
        let ms = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
        // SAFETY: the handle is open.
        check(unsafe { ffi::snd_pcm_wait(self.raw(), ms) }).map(|ready| ready != 0)
    }

    fn avail(&mut self) -> Result<u32, Errno> {
        // SAFETY: the handle is open.
        let frames = check_frames(unsafe { ffi::snd_pcm_avail(self.raw()) })?;
        Ok(u32::try_from(frames).unwrap_or(u32::MAX))
    }

    fn delay(&mut self) -> Result<i64, Errno> {
        let mut frames = 0;
        // SAFETY: the handle is open and `frames` is a local of the type the call writes.
        check(unsafe { ffi::snd_pcm_delay(self.raw(), &mut frames) })?;
        // `snd_pcm_sframes_t` is a C long, which is 32 bits wide on 32-bit systems.
        #[allow(clippy::unnecessary_cast)]
        Ok(frames as i64)
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Errno> {
        let frames = buf
            .len()
            .checked_div(self.frame_bytes)
            .ok_or(Errno::INVAL)?;
        // SAFETY: the handle is open and configured, and `buf` has room for `frames` frames of
        // `frame_bytes` bytes each.
        check_frames(unsafe {
            ffi::snd_pcm_readi(self.raw(), buf.as_mut_ptr().cast(), frames as _)
        })
    }

    fn write(&mut self, buf: &[u8]) -> Result<usize, Errno> {
        let frames = buf
            .len()
            .checked_div(self.frame_bytes)
            .ok_or(Errno::INVAL)?;
        // SAFETY: the handle is open and configured, and `buf` holds `frames` frames of
        // `frame_bytes` bytes each.
        check_frames(unsafe { ffi::snd_pcm_writei(self.raw(), buf.as_ptr().cast(), frames as _) })
    }
}
