//! The libpipewire functions, method tables and structs this backend uses, loaded at run time.
//! The declarations follow the public PipeWire 1.0 API documentation.

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::OnceLock;

macro_rules! opaque {
    ($($name:ident)*) => {$(
        #[repr(C)]
        pub(super) struct $name {
            _opaque: [u8; 0],
        }
    )*};
}
opaque!(Loop ThreadLoop Context Properties Filter);

/// `struct spa_dict_item`.
#[repr(C)]
pub(super) struct DictItem {
    pub(super) key: *const c_char,
    pub(super) value: *const c_char,
}

/// `struct spa_dict`.
#[repr(C)]
pub(super) struct Dict {
    flags: u32,
    pub(super) n_items: u32,
    pub(super) items: *const DictItem,
}

/// `struct spa_hook`: one listener. The library links it into lists, so it must not move.
#[repr(C)]
pub(super) struct Hook([*mut c_void; 6]);

impl Hook {
    pub(super) fn new() -> Box<Self> {
        Box::new(Hook([null_mut(); 6]))
    }
}

/// `struct spa_interface`: what every proxy starts with.
#[repr(C)]
pub(super) struct Proxy {
    _type: *const c_char,
    _version: u32,
    pub(super) funcs: *const c_void,
    pub(super) data: *mut c_void,
}

/// `struct pw_core_methods`.
#[repr(C)]
pub(super) struct CoreMethods {
    _version: u32,
    pub(super) add_listener:
        unsafe extern "C" fn(*mut c_void, *mut Hook, *const CoreEvents, *mut c_void) -> c_int,
    _hello: *const c_void,
    pub(super) sync: unsafe extern "C" fn(*mut c_void, u32, c_int) -> c_int,
    _pong: *const c_void,
    _error: *const c_void,
    pub(super) get_registry: unsafe extern "C" fn(*mut c_void, u32, usize) -> *mut Proxy,
    pub(super) create_object: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_char,
        u32,
        *const Dict,
        usize,
    ) -> *mut Proxy,
}

/// The start of `struct pw_core_events`; version 0 promises no field after `remove_mem`.
#[repr(C)]
pub(super) struct CoreEvents {
    pub(super) version: u32,
    pub(super) info: *const c_void,
    pub(super) done: unsafe extern "C" fn(*mut c_void, u32, c_int),
    pub(super) ping: *const c_void,
    pub(super) error: unsafe extern "C" fn(*mut c_void, u32, c_int, c_int, *const c_char),
    pub(super) unused: [*const c_void; 4],
}

/// `struct pw_registry_methods`.
#[repr(C)]
pub(super) struct RegistryMethods {
    _version: u32,
    pub(super) add_listener:
        unsafe extern "C" fn(*mut c_void, *mut Hook, *const RegistryEvents, *mut c_void) -> c_int,
    pub(super) bind:
        unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, usize) -> *mut Proxy,
}

/// `struct pw_registry_events`, version 0.
#[repr(C)]
pub(super) struct RegistryEvents {
    pub(super) version: u32,
    pub(super) global: unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, u32, *const Dict),
    pub(super) global_remove: unsafe extern "C" fn(*mut c_void, u32),
}

/// The start of `struct pw_metadata_methods`.
#[repr(C)]
pub(super) struct MetadataMethods {
    _version: u32,
    pub(super) add_listener:
        unsafe extern "C" fn(*mut c_void, *mut Hook, *const MetadataEvents, *mut c_void) -> c_int,
}

/// `struct pw_metadata_events`, version 0.
#[repr(C)]
pub(super) struct MetadataEvents {
    pub(super) version: u32,
    pub(super) property: unsafe extern "C" fn(
        *mut c_void,
        u32,
        *const c_char,
        *const c_char,
        *const c_char,
    ) -> c_int,
}

/// `struct pw_filter_events`, version 0: no field after `drained`.
#[repr(C)]
pub(super) struct FilterEvents {
    pub(super) version: u32,
    pub(super) destroy: *const c_void,
    pub(super) state_changed: unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char),
    pub(super) unused: [*const c_void; 4],
    pub(super) process: unsafe extern "C" fn(*mut c_void, *const IoClock),
    pub(super) drained: *const c_void,
}

/// `struct spa_fraction`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Fraction {
    pub(super) num: u32,
    pub(super) denom: u32,
}

/// `struct spa_io_clock`, the first field of the `struct spa_io_position` a cycle gets.
#[repr(C)]
pub(super) struct IoClock {
    _flags: u32,
    _id: u32,
    _name: [u8; 64],
    _nsec: u64,
    pub(super) rate: Fraction,
    _position: u64,
    pub(super) duration: u64,
    pub(super) delay: i64,
    _rate_diff: f64,
    _next_nsec: u64,
    _target_rate: Fraction,
    _target_duration: u64,
    _target_seq: u32,
    _padding: u32,
    pub(super) xrun: u64,
}

const _: () = {
    assert!(size_of::<Hook>() == 6 * size_of::<usize>());
    assert!(size_of::<IoClock>() == 160);
    assert!(std::mem::offset_of!(IoClock, duration) == 96);
    assert!(std::mem::offset_of!(IoClock, xrun) == 152);
};

/// A `spa_dict` that owns its strings.
pub(super) struct OwnedDict {
    _strings: Vec<CString>,
    _items: Vec<DictItem>,
    dict: Dict,
}

/// `text` as a C string; text after a NUL cannot reach C and is dropped.
pub(super) fn c_string(text: &str) -> CString {
    let text = text.split('\0').next().unwrap_or_default();
    CString::new(text).unwrap_or_default()
}

impl OwnedDict {
    pub(super) fn new(entries: &[(&str, &str)]) -> Self {
        let strings: Vec<CString> = entries
            .iter()
            .flat_map(|(k, v)| [c_string(k), c_string(v)])
            .collect();
        let item = |pair: &[CString]| DictItem {
            key: pair[0].as_ptr(),
            value: pair[1].as_ptr(),
        };
        let items: Vec<DictItem> = strings.chunks_exact(2).map(item).collect();
        let dict = Dict {
            flags: 0,
            n_items: items.len() as u32,
            items: items.as_ptr(),
        };
        OwnedDict {
            _strings: strings,
            _items: items,
            dict,
        }
    }

    /// Valid as long as `self`.
    pub(super) fn as_ptr(&self) -> *const Dict {
        &raw const self.dict
    }
}

/// The exported functions this backend calls.
pub(super) struct Api {
    pub(super) properties_new: unsafe extern "C" fn(*const Dict) -> *mut Properties,
    pub(super) loop_new: unsafe extern "C" fn(*const c_char, *const Dict) -> *mut ThreadLoop,
    pub(super) loop_destroy: unsafe extern "C" fn(*mut ThreadLoop),
    pub(super) loop_get: unsafe extern "C" fn(*mut ThreadLoop) -> *mut Loop,
    pub(super) loop_start: unsafe extern "C" fn(*mut ThreadLoop) -> c_int,
    pub(super) loop_stop: unsafe extern "C" fn(*mut ThreadLoop),
    pub(super) loop_lock: unsafe extern "C" fn(*mut ThreadLoop),
    pub(super) loop_unlock: unsafe extern "C" fn(*mut ThreadLoop),
    pub(super) loop_timed_wait: unsafe extern "C" fn(*mut ThreadLoop, c_int) -> c_int,
    pub(super) loop_signal: unsafe extern "C" fn(*mut ThreadLoop, bool),
    pub(super) context_new: unsafe extern "C" fn(*mut Loop, *mut Properties, usize) -> *mut Context,
    pub(super) context_destroy: unsafe extern "C" fn(*mut Context),
    pub(super) context_connect:
        unsafe extern "C" fn(*mut Context, *mut Properties, usize) -> *mut Proxy,
    pub(super) core_disconnect: unsafe extern "C" fn(*mut Proxy) -> c_int,
    pub(super) proxy_destroy: unsafe extern "C" fn(*mut Proxy),
    pub(super) filter_new:
        unsafe extern "C" fn(*mut Proxy, *const c_char, *mut Properties) -> *mut Filter,
    pub(super) filter_destroy: unsafe extern "C" fn(*mut Filter),
    pub(super) filter_add_listener:
        unsafe extern "C" fn(*mut Filter, *mut Hook, *const FilterEvents, *mut c_void),
    pub(super) filter_add_port: unsafe extern "C" fn(
        *mut Filter,
        c_int,
        c_int,
        usize,
        *mut Properties,
        *const *const c_void,
        u32,
    ) -> *mut c_void,
    pub(super) filter_connect:
        unsafe extern "C" fn(*mut Filter, c_int, *const *const c_void, u32) -> c_int,
    pub(super) filter_node_id: unsafe extern "C" fn(*mut Filter) -> u32,
    pub(super) filter_dsp_buffer: unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void,
}

impl Api {
    /// The library, loaded and initialised once and never unloaded. `None` if it is missing or
    /// incomplete.
    pub(super) fn get() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| Self::load().ok()).as_ref()
    }

    fn load() -> Result<Api, libloading::Error> {
        // SAFETY: loading libpipewire runs its initialisers, which have no preconditions.
        let lib = unsafe { libloading::Library::new("libpipewire-0.3.so.0") }?;
        // SAFETY: every type above matches the documented C declaration of its symbol, and the
        // library is leaked after a successful load, so the pointers stay valid. `pw_init`
        // accepts null arguments.
        let api = unsafe {
            let api = Api {
                properties_new: *lib.get(c"pw_properties_new_dict")?,
                loop_new: *lib.get(c"pw_thread_loop_new")?,
                loop_destroy: *lib.get(c"pw_thread_loop_destroy")?,
                loop_get: *lib.get(c"pw_thread_loop_get_loop")?,
                loop_start: *lib.get(c"pw_thread_loop_start")?,
                loop_stop: *lib.get(c"pw_thread_loop_stop")?,
                loop_lock: *lib.get(c"pw_thread_loop_lock")?,
                loop_unlock: *lib.get(c"pw_thread_loop_unlock")?,
                loop_timed_wait: *lib.get(c"pw_thread_loop_timed_wait")?,
                loop_signal: *lib.get(c"pw_thread_loop_signal")?,
                context_new: *lib.get(c"pw_context_new")?,
                context_destroy: *lib.get(c"pw_context_destroy")?,
                context_connect: *lib.get(c"pw_context_connect")?,
                core_disconnect: *lib.get(c"pw_core_disconnect")?,
                proxy_destroy: *lib.get(c"pw_proxy_destroy")?,
                filter_new: *lib.get(c"pw_filter_new")?,
                filter_destroy: *lib.get(c"pw_filter_destroy")?,
                filter_add_listener: *lib.get(c"pw_filter_add_listener")?,
                filter_add_port: *lib.get(c"pw_filter_add_port")?,
                filter_connect: *lib.get(c"pw_filter_connect")?,
                filter_node_id: *lib.get(c"pw_filter_get_node_id")?,
                filter_dsp_buffer: *lib.get(c"pw_filter_get_dsp_buffer")?,
            };
            let init =
                lib.get::<unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char)>(c"pw_init")?;
            init(null_mut(), null_mut());
            api
        };
        std::mem::forget(lib);
        Ok(api)
    }

    /// New properties, which the function they are passed to takes over.
    pub(super) fn properties(&self, entries: &[(&str, &str)]) -> *mut Properties {
        let dict = OwnedDict::new(entries);
        // SAFETY: the dictionary is valid during the call, which copies it.
        unsafe { (self.properties_new)(dict.as_ptr()) }
    }
}

/// The value of `key`-like C text, or `None` for a null pointer or text that is not UTF-8.
///
/// # Safety
/// `text` is null or a C string that stays valid and unchanged for `'a`.
pub(super) unsafe fn text<'a>(text: *const c_char) -> Option<&'a str> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { std::ffi::CStr::from_ptr(text) }.to_str().ok()
}
