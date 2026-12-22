// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Windows implementation of the endpoint seam: MMDevice and WASAPI through COM.
//!
//! COM objects never leave the thread that made them. `ComBackend::run` gives each group of
//! calls its own thread in the multithreaded apartment, so a caller's apartment is neither
//! needed nor changed.

use std::marker::PhantomData;

use syrp_device_api::{DeviceError, DeviceId, DeviceInfo};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{E_INVALIDARG, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE, DEVICE_STATE_ACTIVE, EDataFlow,
    IAudioClient, IAudioClient3, IMMDevice, IMMDeviceEnumerator, IMMEndpoint, MMDeviceEnumerator,
    WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eCapture,
    eConsole, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::core::{HSTRING, Interface, PWSTR};

use crate::endpoint::{Backend, DevicePeriods, Endpoint, EnginePeriods, Flow};
use crate::format::{Encoding, WireFormat};
use crate::{WasapiError, WasapiErrorKind};

/// Names the failed call in an error made from a `windows` one.
fn failed(operation: &'static str) -> impl Fn(windows::core::Error) -> WasapiError {
    move |e| WasapiError::from_hresult(operation, e.code().0)
}

fn not_found(operation: &'static str) -> WasapiError {
    WasapiError::new(WasapiErrorKind::Contract(DeviceError::NotFound), operation)
}

/// Keeps the current thread in the multithreaded apartment. Not `Send`: the thread that joined
/// has to be the one that leaves.
struct Apartment(PhantomData<*const ()>);

impl Apartment {
    fn join() -> Result<Self, WasapiError> {
        // SAFETY: the reserved argument is absent, as documented. `run` calls this on a thread
        // it has just started, and a success is balanced by CoUninitialize in `drop`.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        hr.ok().map_err(failed("CoInitializeEx"))?;
        Ok(Apartment(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful CoInitializeEx of `join` on this same thread (the
        // type is not Send), after every COM object of the `run` closure was released.
        unsafe { CoUninitialize() };
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator, WasapiError> {
    // SAFETY: the class id is the documented one for the requested interface, there is no
    // outer object, and callers are inside `run`, so COM is initialised on this thread.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(failed("CoCreateInstance(MMDeviceEnumerator)"))
}

/// Copies a string the system allocated and frees the original.
fn take_string(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: `text` is non-null and came from a COM call that returns a NUL-terminated
    // UTF-16 string this function now owns.
    let copy = String::from_utf16_lossy(unsafe { text.as_wide() });
    // SAFETY: the string was allocated with CoTaskMemAlloc by contract of the calls that
    // return one, and nothing uses it after this.
    unsafe { CoTaskMemFree(Some(text.0 as *const _)) };
    copy
}

fn id_of(device: &IMMDevice) -> Result<DeviceId, WasapiError> {
    // SAFETY: a live interface; the returned string is owned by `take_string`.
    let id = unsafe { device.GetId() }.map_err(failed("IMMDevice::GetId"))?;
    Ok(DeviceId::new(take_string(id)))
}

/// The endpoint's id and friendly name. An endpoint whose name cannot be read shows its id.
fn info_of(device: &IMMDevice) -> Result<DeviceInfo, WasapiError> {
    let id = id_of(device)?;
    // SAFETY: a live interface, asked for read access only.
    let store = unsafe { device.OpenPropertyStore(STGM_READ) };
    // SAFETY: a live interface and a key constant that outlives the call. The returned
    // PROPVARIANT owns its value and clears it when dropped.
    let name = store.and_then(|s| unsafe { s.GetValue(&PKEY_Device_FriendlyName) });
    let name = name.map(|v| v.to_string()).unwrap_or_default();
    let name = if name.is_empty() {
        id.as_str().to_owned()
    } else {
        name
    };
    Ok(DeviceInfo::new(id, name))
}

/// Reads a format structure. `None` if this crate cannot convert its samples.
///
/// # Safety
/// `format` must be non-null and point to a readable `WAVEFORMATEX` followed by the `cbSize`
/// extra bytes it announces. It need not be aligned.
unsafe fn read_format(format: *const WAVEFORMATEX) -> Option<WireFormat> {
    // SAFETY: the caller guarantees a readable WAVEFORMATEX; the structure is packed, so any
    // address is aligned for it.
    let base = unsafe { *format };
    let extra = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
    let tag = u32::from(base.wFormatTag);
    let (float, valid, speakers) =
        if tag == WAVE_FORMAT_EXTENSIBLE && usize::from(base.cbSize) >= extra {
            // SAFETY: the tag and cbSize say that a whole WAVEFORMATEXTENSIBLE is there, and the
            // caller guarantees that cbSize is truthful.
            let ext = unsafe { *format.cast::<WAVEFORMATEXTENSIBLE>() };
            let sub_format = ext.SubFormat;
            let float = match sub_format {
                KSDATAFORMAT_SUBTYPE_IEEE_FLOAT => true,
                KSDATAFORMAT_SUBTYPE_PCM => false,
                _ => return None,
            };
            // SAFETY: every member of the union is a u16, so any bit pattern is valid.
            let valid = unsafe { ext.Samples.wValidBitsPerSample };
            (float, valid, ext.dwChannelMask)
        } else {
            match tag {
                WAVE_FORMAT_IEEE_FLOAT => (true, base.wBitsPerSample, 0),
                WAVE_FORMAT_PCM => (false, base.wBitsPerSample, 0),
                _ => return None,
            }
        };
    let encoding = Encoding::from_bits(float, base.wBitsPerSample, valid)?;
    Some(WireFormat {
        encoding,
        channels: base.nChannels,
        rate: base.nSamplesPerSec,
        speakers,
    })
}

fn write_format(f: &WireFormat) -> WAVEFORMATEXTENSIBLE {
    let bytes = f.encoding.bytes();
    let align = f.channels.saturating_mul(bytes);
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: f.channels,
            nSamplesPerSec: f.rate,
            nAvgBytesPerSec: f.rate.saturating_mul(u32::from(align)),
            nBlockAlign: align,
            wBitsPerSample: bytes * 8,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: f.encoding.valid_bits(),
        },
        dwChannelMask: f.speakers,
        SubFormat: match f.encoding {
            Encoding::F32 => KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
            _ => KSDATAFORMAT_SUBTYPE_PCM,
        },
    }
}

const fn data_flow(flow: Flow) -> EDataFlow {
    match flow {
        Flow::Render => eRender,
        Flow::Capture => eCapture,
    }
}

/// The endpoints of this computer.
pub(crate) struct ComBackend;

impl Backend for ComBackend {
    type Endpoint = ComEndpoint;

    fn run<R: Send>(
        &self,
        f: impl FnOnce(&Self) -> Result<R, WasapiError> + Send,
    ) -> Result<R, WasapiError> {
        std::thread::scope(|scope| {
            let worker = std::thread::Builder::new()
                .name("syrp-wasapi-query".into())
                .spawn_scoped(scope, || {
                    let _apartment = Apartment::join()?;
                    f(self)
                })
                .map_err(|_| WasapiError::new(WasapiErrorKind::ThreadFailed, "query"))?;
            worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }

    fn list(&self, flow: Flow) -> Result<Vec<DeviceInfo>, WasapiError> {
        let all = enumerator()?;
        // SAFETY: a live interface and documented constants.
        let found = unsafe { all.EnumAudioEndpoints(data_flow(flow), DEVICE_STATE_ACTIVE) }
            .map_err(failed("IMMDeviceEnumerator::EnumAudioEndpoints"))?;
        // SAFETY: a live interface.
        let count = unsafe { found.GetCount() }.map_err(failed("IMMDeviceCollection::GetCount"))?;
        (0..count)
            .map(|i| {
                // SAFETY: a live interface; `i` is below the count it reported.
                let device =
                    unsafe { found.Item(i) }.map_err(failed("IMMDeviceCollection::Item"))?;
                info_of(&device)
            })
            .collect()
    }

    fn default_render(&self) -> Result<Option<DeviceId>, WasapiError> {
        // SAFETY: a live interface and documented constants.
        let device = unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(failed("IMMDeviceEnumerator::GetDefaultAudioEndpoint"));
        match device {
            Ok(device) => id_of(&device).map(Some),
            Err(e) if e.to_device_error() == DeviceError::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn endpoint(&self, id: &DeviceId) -> Result<ComEndpoint, WasapiError> {
        const GET: &str = "IMMDeviceEnumerator::GetDevice";
        // SAFETY: a live interface and a NUL-terminated string that outlives the call.
        let device = unsafe { enumerator()?.GetDevice(&HSTRING::from(id.as_str())) };
        let device = device.map_err(|e| match e.code() {
            // An id that no endpoint could have, such as one from another backend.
            E_INVALIDARG => not_found(GET),
            _ => failed(GET)(e),
        })?;
        // SAFETY: a live interface.
        let state = unsafe { device.GetState() }.map_err(failed("IMMDevice::GetState"))?;
        if state != DEVICE_STATE_ACTIVE {
            return Err(not_found("IMMDevice::GetState"));
        }
        // SAFETY: a live interface; IAudioClient takes no activation parameters.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(failed("IMMDevice::Activate(IAudioClient)"))?;
        Ok(ComEndpoint { device, client })
    }
}

/// One active endpoint, with a client that is never initialised and only answers queries.
pub(crate) struct ComEndpoint {
    device: IMMDevice,
    client: IAudioClient,
}

impl Endpoint for ComEndpoint {
    fn info(&self) -> Result<DeviceInfo, WasapiError> {
        info_of(&self.device)
    }

    fn flow(&self) -> Result<Flow, WasapiError> {
        let endpoint: IMMEndpoint = self
            .device
            .cast()
            .map_err(failed("IMMDevice::QueryInterface(IMMEndpoint)"))?;
        // SAFETY: a live interface.
        let flow = unsafe { endpoint.GetDataFlow() }.map_err(failed("IMMEndpoint::GetDataFlow"))?;
        Ok(if flow == eCapture {
            Flow::Capture
        } else {
            Flow::Render
        })
    }

    fn mix_format(&self) -> Result<WireFormat, WasapiError> {
        const GET: &str = "IAudioClient::GetMixFormat";
        // SAFETY: a live interface; the returned structure is freed below.
        let raw = unsafe { self.client.GetMixFormat() }.map_err(failed(GET))?;
        // SAFETY: a successful GetMixFormat returns a non-null format structure whose cbSize
        // counts the bytes that follow it.
        let format = unsafe { read_format(raw) };
        // SAFETY: the structure was allocated with CoTaskMemAlloc and is not used again.
        unsafe { CoTaskMemFree(Some(raw as *const _)) };
        format.ok_or(WasapiError::new(WasapiErrorKind::UnsupportedFormat, GET))
    }

    fn accepts_exclusive(&self, format: &WireFormat) -> Result<bool, WasapiError> {
        let wave = write_format(format);
        let wave: *const WAVEFORMATEXTENSIBLE = &wave;
        // SAFETY: a live interface; `wave` points to a whole WAVEFORMATEXTENSIBLE on this
        // frame. In exclusive mode there is no closest match to return.
        let hr = unsafe {
            self.client
                .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, wave.cast(), None)
        };
        match hr {
            S_OK => Ok(true),
            AUDCLNT_E_UNSUPPORTED_FORMAT | E_INVALIDARG => Ok(false),
            hr if hr.is_ok() => Ok(false),
            hr => Err(WasapiError::from_hresult(
                "IAudioClient::IsFormatSupported",
                hr.0,
            )),
        }
    }

    fn device_periods(&self) -> Result<DevicePeriods, WasapiError> {
        let (mut default, mut minimum) = (0i64, 0i64);
        // SAFETY: a live interface; both out-pointers are valid for the call.
        unsafe {
            self.client
                .GetDevicePeriod(Some(&mut default), Some(&mut minimum))
        }
        .map_err(failed("IAudioClient::GetDevicePeriod"))?;
        Ok(DevicePeriods { default, minimum })
    }

    fn engine_periods(&self, format: &WireFormat) -> Result<EnginePeriods, WasapiError> {
        let client: IAudioClient3 = self
            .client
            .cast()
            .map_err(failed("IAudioClient::QueryInterface(IAudioClient3)"))?;
        let wave = write_format(format);
        let wave: *const WAVEFORMATEXTENSIBLE = &wave;
        let mut p = EnginePeriods {
            default: 0,
            fundamental: 0,
            minimum: 0,
            maximum: 0,
        };
        // SAFETY: a live interface; `wave` points to a whole WAVEFORMATEXTENSIBLE on this
        // frame and the four out-pointers are valid for the call.
        unsafe {
            client.GetSharedModeEnginePeriod(
                wave.cast(),
                &mut p.default,
                &mut p.fundamental,
                &mut p.minimum,
                &mut p.maximum,
            )
        }
        .map_err(failed("IAudioClient3::GetSharedModeEnginePeriod"))?;
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::ERROR_NOT_FOUND;
    use windows::Win32::Media::Audio as audio;

    #[test]
    fn b1_hresults_match_the_windows_crate() {
        let kind = |hr: windows::core::HRESULT| WasapiError::from_hresult("t", hr.0).kind();
        use WasapiErrorKind as K;
        assert_eq!(kind(audio::AUDCLNT_E_DEVICE_IN_USE), K::DeviceInUse);
        assert_eq!(
            kind(audio::AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED),
            K::ExclusiveModeNotAllowed
        );
        assert_eq!(kind(AUDCLNT_E_UNSUPPORTED_FORMAT), K::UnsupportedFormat);
        assert_eq!(kind(audio::AUDCLNT_E_DEVICE_INVALIDATED), K::Invalidated);
        assert_eq!(kind(audio::AUDCLNT_E_RESOURCES_INVALIDATED), K::Invalidated);
        assert_eq!(
            kind(audio::AUDCLNT_E_SERVICE_NOT_RUNNING),
            K::ServiceNotRunning
        );
        assert_eq!(
            kind(ERROR_NOT_FOUND.to_hresult()),
            K::Contract(DeviceError::NotFound)
        );
    }

    #[test]
    fn b1_formats_survive_a_round_trip_through_the_windows_structure() {
        for encoding in Encoding::PREFERENCE {
            let format = WireFormat {
                encoding,
                channels: 6,
                rate: 96_000,
                speakers: 0x3F,
            };
            let wave = write_format(&format);
            let wave: *const WAVEFORMATEXTENSIBLE = &wave;
            // SAFETY: `wave` points to a whole structure whose cbSize covers its extension.
            assert_eq!(unsafe { read_format(wave.cast()) }, Some(format));
        }
    }
}
