//! [`Hal`] on macOS: the audio-object property API of Core Audio.

use std::ffi::c_void;
use std::mem::{MaybeUninit, offset_of, size_of};
use std::ptr::{self, NonNull};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectPropertyAddress,
    AudioObjectPropertyScope, AudioObjectPropertySelector, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyStreamConfiguration, kAudioHardwareBadPropertySizeError,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject, kAudioObjectUnknown,
};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList};
use objc2_core_foundation::{CFRetained, CFString};

use crate::hal::{Direction, Hal, HalError, HalResult, ObjectId};

const SYSTEM: ObjectId = kAudioObjectSystemObject as ObjectId;

/// Core Audio itself.
pub(crate) struct MacHal;

/// Types a property can be read into byte for byte.
///
/// # Safety
/// Every bit pattern must be a valid value, and the type must match the C type of the property.
unsafe trait Plain: Copy {}
// SAFETY: an integer accepts every bit pattern.
unsafe impl Plain for u32 {}

fn check(operation: &'static str, status: i32) -> HalResult<()> {
    match status {
        0 => Ok(()),
        status => Err(HalError { operation, status }),
    }
}

/// One property of one object, with the operation name its errors carry.
#[derive(Clone, Copy)]
struct Property {
    object: ObjectId,
    address: AudioObjectPropertyAddress,
    operation: &'static str,
}

impl Property {
    fn new(
        object: ObjectId,
        selector: AudioObjectPropertySelector,
        operation: &'static str,
    ) -> Self {
        Property {
            object,
            address: AudioObjectPropertyAddress {
                mSelector: selector,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain,
            },
            operation,
        }
    }

    fn side(mut self, side: Direction) -> Self {
        self.address.mScope = scope(side);
        self
    }

    /// Reads at most `size` bytes into `out` and returns how many the HAL wrote.
    ///
    /// # Safety
    /// `out` must be valid for writes of `size` bytes and aligned for the property's type.
    unsafe fn read_raw(
        &self,
        qualifier: Option<&CFString>,
        size: usize,
        out: NonNull<c_void>,
    ) -> HalResult<usize> {
        let mut used = u32::try_from(size).map_err(|_| self.bad_size())?;
        // The qualifier's data is the string reference itself, not the string's contents.
        let reference = qualifier.map_or(ptr::null(), ptr::from_ref);
        let (qualifier_size, qualifier_data) = match qualifier {
            Some(_) => (
                size_of::<*const CFString>() as u32,
                ptr::from_ref(&reference).cast(),
            ),
            None => (0, ptr::null()),
        };
        // SAFETY: the address, the qualifier and `used` are live locals; `out` holds `size`
        // writable bytes (caller), and the HAL writes at most `used` of them.
        let status = unsafe {
            AudioObjectGetPropertyData(
                self.object,
                NonNull::from(&self.address),
                qualifier_size,
                qualifier_data,
                NonNull::from(&mut used),
                out,
            )
        };
        check(self.operation, status)?;
        Ok(used as usize)
    }

    fn byte_size(&self) -> HalResult<usize> {
        let mut size = 0_u32;
        // SAFETY: the address and `size` are live locals, and there is no qualifier.
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                self.object,
                NonNull::from(&self.address),
                0,
                ptr::null(),
                NonNull::from(&mut size),
            )
        };
        check(self.operation, status)?;
        Ok(size as usize)
    }

    fn bad_size(&self) -> HalError {
        HalError {
            operation: self.operation,
            status: kAudioHardwareBadPropertySizeError,
        }
    }

    fn get<T: Plain>(&self) -> HalResult<T> {
        self.get_qualified(None)
    }

    fn get_qualified<T: Plain>(&self, qualifier: Option<&CFString>) -> HalResult<T> {
        let mut value = MaybeUninit::<T>::uninit();
        let out = NonNull::from(&mut value).cast();
        // SAFETY: `value` is a writable, aligned `T`.
        let used = unsafe { self.read_raw(qualifier, size_of::<T>(), out) }?;
        if used != size_of::<T>() {
            return Err(self.bad_size());
        }
        // SAFETY: the HAL wrote every byte, and any bytes are a valid `T: Plain`.
        Ok(unsafe { value.assume_init() })
    }

    fn get_all<T: Plain>(&self) -> HalResult<Vec<T>> {
        let count = self.byte_size()? / size_of::<T>();
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut values = Vec::<T>::with_capacity(count);
        let out = NonNull::from(values.spare_capacity_mut()).cast();
        // SAFETY: the vector owns `count` writable, aligned `T`s.
        let used = unsafe { self.read_raw(None, count * size_of::<T>(), out) }?;
        // SAFETY: the HAL initialised the first `used` bytes, at most the capacity, and any
        // bytes are a valid `T: Plain`. The list may have shrunk since its size was read.
        unsafe { values.set_len((used / size_of::<T>()).min(count)) };
        Ok(values)
    }

    /// Reads a string property. The caller must own what these properties return, and does:
    /// the HAL's names and UIDs are documented as references the caller releases.
    fn get_string(&self) -> HalResult<String> {
        let mut value: *const CFString = ptr::null();
        let out = NonNull::from(&mut value).cast();
        // SAFETY: `value` is a writable, aligned pointer, the type of a string property.
        let used = unsafe { self.read_raw(None, size_of::<*const CFString>(), out) }?;
        if used != size_of::<*const CFString>() {
            return Err(self.bad_size());
        }
        let Some(string) = NonNull::new(value.cast_mut()) else {
            return Ok(String::new());
        };
        // SAFETY: a non-null result is a valid string with a reference that is ours to release.
        Ok(unsafe { CFRetained::from_raw(string) }.to_string())
    }
}

fn scope(side: Direction) -> AudioObjectPropertyScope {
    match side {
        Direction::Input => kAudioObjectPropertyScopeInput,
        Direction::Output => kAudioObjectPropertyScopeOutput,
    }
}

fn known(device: ObjectId) -> Option<ObjectId> {
    (device != kAudioObjectUnknown).then_some(device)
}

impl Hal for MacHal {
    fn devices(&self) -> HalResult<Vec<ObjectId>> {
        Property::new(
            SYSTEM,
            kAudioHardwarePropertyDevices,
            "read the device list",
        )
        .get_all()
    }

    fn default_output(&self) -> HalResult<Option<ObjectId>> {
        let selector = kAudioHardwarePropertyDefaultOutputDevice;
        Property::new(SYSTEM, selector, "read the default output device")
            .get()
            .map(known)
    }

    fn find(&self, uid: &str) -> HalResult<Option<ObjectId>> {
        let selector = kAudioHardwarePropertyTranslateUIDToDevice;
        Property::new(SYSTEM, selector, "look up a device UID")
            .get_qualified(Some(&CFString::from_str(uid)))
            .map(known)
    }

    fn uid(&self, device: ObjectId) -> HalResult<String> {
        Property::new(device, kAudioDevicePropertyDeviceUID, "read a device's UID").get_string()
    }

    fn name(&self, device: ObjectId) -> HalResult<String> {
        Property::new(device, kAudioObjectPropertyName, "read a device's name").get_string()
    }

    fn stream_channels(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>> {
        let selector = kAudioDevicePropertyStreamConfiguration;
        let property =
            Property::new(device, selector, "read a device's stream configuration").side(side);
        let size = property.byte_size()?;
        // An `AudioBufferList` is a header and a variable number of buffers, aligned to 8.
        let mut words = vec![0_u64; size.div_ceil(size_of::<u64>())];
        let out = NonNull::from(words.as_mut_slice()).cast();
        // SAFETY: `words` owns at least `size` writable bytes, aligned to 8.
        let used = unsafe { property.read_raw(None, size, out) }?;
        let first = offset_of!(AudioBufferList, mBuffers);
        if used < first {
            return Ok(Vec::new());
        }
        let list = words.as_ptr().cast::<u8>();
        // SAFETY: the list starts with its `u32` buffer count, inside the initialised `words`.
        let count = unsafe { list.cast::<u32>().read() } as usize;
        let count = count.min((used - first) / size_of::<AudioBuffer>());
        let channels = |i| {
            // SAFETY: `i < count`, so the whole `AudioBuffer` lies in the `used` bytes, and
            // `first` and the size of a buffer keep it aligned.
            unsafe { list.add(first).cast::<AudioBuffer>().add(i).read() }.mNumberChannels
        };
        Ok((0..count).map(channels).collect())
    }
}
