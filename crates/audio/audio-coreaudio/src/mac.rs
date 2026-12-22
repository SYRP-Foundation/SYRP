//! [`Hal`] on macOS: the audio-object property API of Core Audio.

use std::collections::BTreeMap;
use std::ffi::{CStr, c_void};
use std::mem::{MaybeUninit, offset_of, size_of};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareDestroyAggregateDevice,
    AudioObjectAddPropertyListener, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize,
    AudioObjectPropertyAddress, AudioObjectPropertyElement, AudioObjectPropertyListenerProc,
    AudioObjectPropertyScope, AudioObjectPropertySelector, AudioObjectRemovePropertyListener,
    AudioObjectSetPropertyData, kAudioAggregateDeviceIsPrivateKey,
    kAudioAggregateDeviceMainSubDeviceKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceSubDeviceListKey, kAudioAggregateDeviceUIDKey,
    kAudioDeviceProcessorOverload, kAudioDevicePropertyAvailableNominalSampleRates,
    kAudioDevicePropertyBufferFrameSize, kAudioDevicePropertyBufferFrameSizeRange,
    kAudioDevicePropertyDeviceIsAlive, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyLatency,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertySafetyOffset,
    kAudioDevicePropertyStreamConfiguration, kAudioDevicePropertyStreams,
    kAudioHardwareBadPropertySizeError, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyDevices, kAudioHardwarePropertyTranslateUIDToDevice,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyElementName, kAudioObjectPropertyName,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectPropertyScopeWildcard, kAudioObjectSystemObject,
    kAudioObjectUnknown, kAudioStreamPropertyLatency, kAudioStreamPropertyVirtualFormat,
    kAudioSubDeviceDriftCompensationKey, kAudioSubDeviceUIDKey,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, AudioTimeStampFlags,
    AudioValueRange, kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};

use crate::hal::{
    Aggregate, Direction, Event, Hal, HalError, HalResult, Listener, ObjectId, SYSTEM_OBJECT,
    Subscription,
};
use crate::io::{IoGate, RawBuffer};

const _: () = assert!(SYSTEM_OBJECT == kAudioObjectSystemObject as ObjectId);

/// Core Audio itself.
pub(crate) struct MacHal;

/// Types a property can be read into byte for byte.
///
/// # Safety
/// Every bit pattern must be a valid value, and the type must match the C type of the property.
unsafe trait Plain: Copy {}
// SAFETY: an integer accepts every bit pattern.
unsafe impl Plain for u32 {}
// SAFETY: a float accepts every bit pattern.
unsafe impl Plain for f64 {}
// SAFETY: a `repr(C)` pair of `f64`s without padding.
unsafe impl Plain for AudioValueRange {}
// SAFETY: a `repr(C)` `f64` and eight `u32`s without padding.
unsafe impl Plain for AudioStreamBasicDescription {}

// `RawBuffer` stands in for `AudioBuffer` in the buffer lists.
const _: () = {
    assert!(size_of::<RawBuffer>() == size_of::<AudioBuffer>());
    assert!(align_of::<RawBuffer>() == align_of::<AudioBuffer>());
    assert!(offset_of!(RawBuffer, channels) == offset_of!(AudioBuffer, mNumberChannels));
    assert!(offset_of!(RawBuffer, bytes) == offset_of!(AudioBuffer, mDataByteSize));
    assert!(offset_of!(RawBuffer, data) == offset_of!(AudioBuffer, mData));
};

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

    fn element(mut self, element: AudioObjectPropertyElement) -> Self {
        self.address.mElement = element;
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

    fn set<T: Plain>(&self, value: T) -> HalResult<()> {
        // SAFETY: the address and `value` are live locals, `value` has the property's type
        // (`T: Plain`) and its own size, and there is no qualifier.
        let status = unsafe {
            AudioObjectSetPropertyData(
                self.object,
                NonNull::from(&self.address),
                0,
                ptr::null(),
                size_of::<T>() as u32,
                NonNull::from(&value).cast(),
            )
        };
        check(self.operation, status)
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

/// The registered listeners by token. The HAL is given the token, not a pointer, so a call that
/// arrives after a listener was removed finds nothing instead of freed memory.
static LISTENERS: Mutex<BTreeMap<usize, Listener>> = Mutex::new(BTreeMap::new());

fn listeners() -> MutexGuard<'static, BTreeMap<usize, Listener>> {
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The listener procedure of every subscription.
extern "C-unwind" fn property_changed(
    _object: ObjectId,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    token: *mut c_void,
) -> i32 {
    // The guard is dropped before the call, so a listener may subscribe or unsubscribe.
    let listener = listeners().get(&token.addr()).map(Arc::clone);
    if let Some(listener) = listener {
        listener();
    }
    0
}

/// The listener procedure of processor overloads. The HAL may call it on the IO thread.
///
/// # Safety
/// `counter` must be the `&'static AtomicU64` it was registered with.
unsafe extern "C-unwind" fn overloaded(
    _object: ObjectId,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    counter: *mut c_void,
) -> i32 {
    // SAFETY: a `'static` counter (caller), shared as an atomic.
    let counter = unsafe { &*counter.cast::<AtomicU64>() };
    counter.fetch_add(1, Ordering::Relaxed);
    0
}

/// Registers `listener`, and unregisters it when the subscription is dropped.
///
/// # Safety
/// `listener` must accept `client` at any time from now on, even after unregistering.
unsafe fn add_listener(
    property: Property,
    listener: AudioObjectPropertyListenerProc,
    client: *mut c_void,
) -> HalResult<Subscription> {
    let Property {
        object, address, ..
    } = property;
    // SAFETY: the address is a live local; the listener accepts `client` (caller).
    let status = unsafe {
        AudioObjectAddPropertyListener(object, NonNull::from(&address), listener, client)
    };
    check(property.operation, status)?;
    let client = client.expose_provenance();
    Ok(Subscription::new(move || {
        let client = ptr::with_exposed_provenance_mut(client);
        // SAFETY: as above. Failure means the object, and so the registration, has gone.
        let _ = unsafe {
            AudioObjectRemovePropertyListener(object, NonNull::from(&address), listener, client)
        };
    }))
}

/// The buffers of a list the HAL passed to an IO procedure.
///
/// # Safety
/// `list` must be a valid `AudioBufferList` with all its `mNumberBuffers` buffers for `'a`.
unsafe fn buffers<'a>(list: NonNull<AudioBufferList>) -> &'a [RawBuffer] {
    let list = list.as_ptr();
    // SAFETY: the header is valid (caller), and `RawBuffer` has the layout of `AudioBuffer`
    // (checked above), of which `mNumberBuffers` follow it.
    unsafe {
        let first = (&raw const (*list).mBuffers).cast::<RawBuffer>();
        std::slice::from_raw_parts(first, (*list).mNumberBuffers as usize)
    }
}

/// The IO procedure of every running device.
///
/// # Safety
/// For the HAL only: the lists and times are valid for the call, and `gate` is the live
/// [`IoGate`] it was registered with.
unsafe extern "C-unwind" fn io_cycle(
    _device: ObjectId,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    input_time: NonNull<AudioTimeStamp>,
    output: NonNull<AudioBufferList>,
    output_time: NonNull<AudioTimeStamp>,
    gate: *mut c_void,
) -> i32 {
    let time = [output_time, input_time].into_iter().find_map(|t| {
        // SAFETY: a valid time stamp for the whole call (caller).
        let t = unsafe { t.as_ref() };
        let valid = t.mFlags.contains(AudioTimeStampFlags::SampleTimeValid);
        valid.then_some(t.mSampleTime)
    });
    // SAFETY: the gate is alive (caller). The HAL gives this call readable input buffers and
    // output buffers that only it writes, each `mDataByteSize` long or null.
    unsafe { (*gate.cast::<IoGate>()).run(buffers(input), buffers(output), time) };
    0
}

fn scope(side: Direction) -> AudioObjectPropertyScope {
    match side {
        Direction::Input => kAudioObjectPropertyScopeInput,
        Direction::Output => kAudioObjectPropertyScopeOutput,
    }
}

fn streams(device: ObjectId, side: Direction) -> HalResult<Vec<ObjectId>> {
    Property::new(
        device,
        kAudioDevicePropertyStreams,
        "read a device's streams",
    )
    .side(side)
    .get_all()
}

/// A dictionary from the HAL's C-string keys.
fn dictionary(entries: &[(&CStr, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let key = |(k, _): &(&CStr, _)| CFString::from_str(&k.to_string_lossy());
    let keys: Vec<_> = entries.iter().map(key).collect();
    let keys: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
    let values: Vec<&CFType> = entries.iter().map(|(_, v)| *v).collect();
    CFDictionary::from_slices(&keys, &values)
}

fn known(device: ObjectId) -> Option<ObjectId> {
    (device != kAudioObjectUnknown).then_some(device)
}

impl Hal for MacHal {
    fn devices(&self) -> HalResult<Vec<ObjectId>> {
        Property::new(
            SYSTEM_OBJECT,
            kAudioHardwarePropertyDevices,
            "read the device list",
        )
        .get_all()
    }

    fn default_output(&self) -> HalResult<Option<ObjectId>> {
        let selector = kAudioHardwarePropertyDefaultOutputDevice;
        Property::new(SYSTEM_OBJECT, selector, "read the default output device")
            .get()
            .map(known)
    }

    fn find(&self, uid: &str) -> HalResult<Option<ObjectId>> {
        let selector = kAudioHardwarePropertyTranslateUIDToDevice;
        Property::new(SYSTEM_OBJECT, selector, "look up a device UID")
            .get_qualified(Some(&CFString::from_str(uid)))
            .map(known)
    }

    fn uid(&self, device: ObjectId) -> HalResult<String> {
        Property::new(device, kAudioDevicePropertyDeviceUID, "read a device's UID").get_string()
    }

    fn name(&self, device: ObjectId) -> HalResult<String> {
        Property::new(device, kAudioObjectPropertyName, "read a device's name").get_string()
    }

    fn is_alive(&self, device: ObjectId) -> HalResult<bool> {
        let selector = kAudioDevicePropertyDeviceIsAlive;
        let alive: u32 = Property::new(device, selector, "check that a device is there").get()?;
        Ok(alive != 0)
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

    fn channel_name(&self, device: ObjectId, side: Direction, channel: u32) -> Option<String> {
        // Element 0 is the whole device; the channels are elements 1 and up.
        Property::new(
            device,
            kAudioObjectPropertyElementName,
            "read a channel's name",
        )
        .side(side)
        .element(channel + 1)
        .get_string()
        .ok()
    }

    fn rate_ranges(&self, device: ObjectId) -> HalResult<Vec<(f64, f64)>> {
        let selector = kAudioDevicePropertyAvailableNominalSampleRates;
        let ranges: Vec<AudioValueRange> =
            Property::new(device, selector, "read a device's sample rates").get_all()?;
        Ok(ranges.iter().map(|r| (r.mMinimum, r.mMaximum)).collect())
    }

    fn nominal_rate(&self, device: ObjectId) -> HalResult<f64> {
        let selector = kAudioDevicePropertyNominalSampleRate;
        Property::new(device, selector, "read a device's sample rate").get()
    }

    fn set_nominal_rate(&self, device: ObjectId, rate: f64) -> HalResult<()> {
        let selector = kAudioDevicePropertyNominalSampleRate;
        Property::new(device, selector, "set a device's sample rate").set(rate)
    }

    fn buffer_size_range(&self, device: ObjectId) -> HalResult<(u32, u32)> {
        let selector = kAudioDevicePropertyBufferFrameSizeRange;
        let range: AudioValueRange =
            Property::new(device, selector, "read a device's buffer sizes").get()?;
        // Whole frame counts stored as `f64`; the cast saturates on anything else.
        Ok((range.mMinimum as u32, range.mMaximum as u32))
    }

    fn buffer_size(&self, device: ObjectId) -> HalResult<u32> {
        let selector = kAudioDevicePropertyBufferFrameSize;
        Property::new(device, selector, "read a device's buffer size").get()
    }

    fn set_buffer_size(&self, device: ObjectId, frames: u32) -> HalResult<()> {
        let selector = kAudioDevicePropertyBufferFrameSize;
        Property::new(device, selector, "set a device's buffer size").set(frames)
    }

    fn listen(
        &self,
        device: ObjectId,
        event: Event,
        listener: Listener,
    ) -> HalResult<Subscription> {
        static LAST_TOKEN: AtomicUsize = AtomicUsize::new(0);
        let selector = match event {
            Event::NominalRate => kAudioDevicePropertyNominalSampleRate,
            Event::BufferSize => kAudioDevicePropertyBufferFrameSize,
            Event::Alive => kAudioDevicePropertyDeviceIsAlive,
            Event::DeviceList => kAudioHardwarePropertyDevices,
            Event::DefaultOutput => kAudioHardwarePropertyDefaultOutputDevice,
            Event::Streams => kAudioDevicePropertyStreams,
        };
        let mut property = Property::new(device, selector, "listen for changes");
        if event == Event::Streams {
            property.address.mScope = kAudioObjectPropertyScopeWildcard;
        }
        let token = LAST_TOKEN.fetch_add(1, Ordering::Relaxed) + 1;
        listeners().insert(token, listener);
        let forget = move || {
            // Bound first, so that the listener is dropped after the lock is released.
            let removed = listeners().remove(&token);
            drop(removed);
        };
        // SAFETY: `property_changed` takes any token and never dereferences it.
        let added = unsafe {
            let client = ptr::without_provenance_mut(token);
            add_listener(property, Some(property_changed), client)
        };
        match added {
            Ok(registered) => Ok(Subscription::new(move || {
                drop(registered);
                forget();
            })),
            Err(e) => {
                forget();
                Err(e)
            }
        }
    }

    fn watch_overloads(
        &self,
        device: ObjectId,
        counter: &'static AtomicU64,
    ) -> HalResult<Subscription> {
        let selector = kAudioDeviceProcessorOverload;
        let property = Property::new(device, selector, "listen for a device's overloads");
        let client = ptr::from_ref(counter).cast_mut().cast();
        // SAFETY: `client` is a `'static` counter, which `overloaded` accepts at any time.
        unsafe { add_listener(property, Some(overloaded), client) }
    }

    fn is_float(&self, device: ObjectId, side: Direction) -> HalResult<bool> {
        for stream in streams(device, side)? {
            let selector = kAudioStreamPropertyVirtualFormat;
            let format: AudioStreamBasicDescription =
                Property::new(stream, selector, "read a stream's format").get()?;
            let flags =
                format.mFormatFlags & (kAudioFormatFlagIsFloat | kAudioFormatFlagIsBigEndian);
            if format.mFormatID != kAudioFormatLinearPCM
                || flags != kAudioFormatFlagIsFloat
                || format.mBitsPerChannel != 32
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn start_io(&self, device: ObjectId, gate: Arc<IoGate>) -> HalResult<Subscription> {
        let client = Arc::as_ptr(&gate).cast_mut().cast();
        let mut id: AudioDeviceIOProcID = None;
        // SAFETY: `io_cycle` expects the gate it is given here, which `stop` below keeps alive
        // until the procedure is destroyed; `id` is a live local.
        let status = unsafe {
            AudioDeviceCreateIOProcID(device, Some(io_cycle), client, NonNull::from(&mut id))
        };
        check("create an IO procedure", status)?;
        let stop = Subscription::new(move || {
            // SAFETY: `id` was made for `device` above and is destroyed only here. Away from
            // the IO thread, stopping returns once no cycle is running.
            let status = unsafe {
                AudioDeviceStop(device, id);
                AudioDeviceDestroyIOProcID(device, id)
            };
            if status != 0 {
                // The HAL may still know the procedure, so its gate has to outlive it.
                std::mem::forget(gate);
            }
        });
        // SAFETY: `id` is a live procedure of `device`.
        check("start a device", unsafe { AudioDeviceStart(device, id) })?;
        Ok(stop)
    }

    fn create_aggregate(&self, aggregate: &Aggregate) -> HalResult<ObjectId> {
        let text = |s: &str| CFString::from_str(s);
        let (uid, name) = (text(&aggregate.uid), text(&aggregate.name));
        let (output, input) = (text(&aggregate.output), text(&aggregate.input));
        let yes = CFNumber::new_i32(1);
        let output_part = dictionary(&[(kAudioSubDeviceUIDKey, &output)]);
        let input_part = dictionary(&[
            (kAudioSubDeviceUIDKey, &input),
            (kAudioSubDeviceDriftCompensationKey, &yes),
        ]);
        let parts = CFArray::from_objects(&[&*output_part, &*input_part]);
        let description = dictionary(&[
            (kAudioAggregateDeviceUIDKey, &uid),
            (kAudioAggregateDeviceNameKey, &name),
            (kAudioAggregateDeviceSubDeviceListKey, &parts),
            (kAudioAggregateDeviceMainSubDeviceKey, &output),
            (kAudioAggregateDeviceIsPrivateKey, &yes),
        ]);
        let mut device = kAudioObjectUnknown;
        // SAFETY: the dictionary has the documented keys with values of their documented types,
        // and `device` is a live local.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(description.as_opaque(), NonNull::from(&mut device))
        };
        check("create an aggregate device", status)?;
        Ok(device)
    }

    fn destroy_aggregate(&self, device: ObjectId) -> HalResult<()> {
        // SAFETY: takes any id, and answers an error for one that is not an aggregate device.
        let status = unsafe { AudioHardwareDestroyAggregateDevice(device) };
        check("destroy an aggregate device", status)
    }

    fn device_latency(&self, device: ObjectId, side: Direction) -> HalResult<u32> {
        Property::new(
            device,
            kAudioDevicePropertyLatency,
            "read a device's latency",
        )
        .side(side)
        .get()
    }

    fn safety_offset(&self, device: ObjectId, side: Direction) -> HalResult<u32> {
        let selector = kAudioDevicePropertySafetyOffset;
        Property::new(device, selector, "read a device's safety offset")
            .side(side)
            .get()
    }

    fn stream_latencies(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>> {
        let latency = |s: &ObjectId| {
            Property::new(*s, kAudioStreamPropertyLatency, "read a stream's latency").get()
        };
        streams(device, side)?.iter().map(latency).collect()
    }
}
