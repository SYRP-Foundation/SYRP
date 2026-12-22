//! The libjack function table, loaded at run time. The declarations follow the public JACK API
//! documentation.

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::sync::OnceLock;

#[repr(C)]
pub(super) struct RawClient {
    _opaque: [u8; 0],
}

#[repr(C)]
pub(super) struct RawPort {
    _opaque: [u8; 0],
}

#[repr(C)]
#[derive(Default)]
pub(super) struct LatencyRange {
    pub(super) min: u32,
    pub(super) max: u32,
}

pub(super) type Client = *mut RawClient;
pub(super) type FramesFn = unsafe extern "C" fn(u32, *mut c_void) -> c_int;
pub(super) type PortFn = unsafe extern "C" fn(u32, c_int, *mut c_void);
pub(super) type ClientFn = unsafe extern "C" fn(*const c_char, c_int, *mut c_void);
pub(super) type EventFn = unsafe extern "C" fn(*mut c_void) -> c_int;
pub(super) type MessageFn = unsafe extern "C" fn(*const c_char);

/// The functions this backend calls.
pub(super) struct Api {
    pub(super) client_open: unsafe extern "C" fn(*const c_char, c_uint, *mut c_uint, ...) -> Client,
    pub(super) client_close: unsafe extern "C" fn(Client) -> c_int,
    pub(super) client_name: unsafe extern "C" fn(Client) -> *const c_char,
    /// Asks the server, unlike the other queries; missing from some JACK 1 versions.
    pub(super) uuid_for_name: Option<unsafe extern "C" fn(Client, *const c_char) -> *mut c_char>,
    pub(super) activate: unsafe extern "C" fn(Client) -> c_int,
    pub(super) sample_rate: unsafe extern "C" fn(Client) -> u32,
    pub(super) buffer_size: unsafe extern "C" fn(Client) -> u32,
    pub(super) get_ports:
        unsafe extern "C" fn(Client, *const c_char, *const c_char, c_ulong) -> *mut *const c_char,
    pub(super) free: unsafe extern "C" fn(*mut c_void),
    pub(super) port_by_name: unsafe extern "C" fn(Client, *const c_char) -> *mut RawPort,
    pub(super) port_flags: unsafe extern "C" fn(*const RawPort) -> c_int,
    pub(super) port_register: unsafe extern "C" fn(
        Client,
        *const c_char,
        *const c_char,
        c_ulong,
        c_ulong,
    ) -> *mut RawPort,
    pub(super) port_buffer: unsafe extern "C" fn(*mut RawPort, u32) -> *mut c_void,
    pub(super) port_latency: unsafe extern "C" fn(*mut RawPort, c_uint, *mut LatencyRange),
    pub(super) disconnect: unsafe extern "C" fn(Client, *const c_char, *const c_char) -> c_int,
    pub(super) connect: unsafe extern "C" fn(Client, *const c_char, *const c_char) -> c_int,
    pub(super) set_process: unsafe extern "C" fn(Client, FramesFn, *mut c_void) -> c_int,
    pub(super) set_xrun: unsafe extern "C" fn(Client, EventFn, *mut c_void) -> c_int,
    pub(super) set_port_change: unsafe extern "C" fn(Client, PortFn, *mut c_void) -> c_int,
    pub(super) set_client_change: unsafe extern "C" fn(Client, ClientFn, *mut c_void) -> c_int,
    pub(super) on_shutdown:
        unsafe extern "C" fn(Client, unsafe extern "C" fn(*mut c_void), *mut c_void),
}

unsafe extern "C" fn quiet(_message: *const c_char) {}

impl Api {
    /// The library, loaded once and never unloaded. `None` if it is missing or incomplete.
    pub(super) fn get() -> Option<&'static Api> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        API.get_or_init(|| Self::load().ok()).as_ref()
    }

    fn load() -> Result<Api, libloading::Error> {
        // SAFETY: loading libjack runs its initialisers, which have no preconditions.
        let lib = unsafe { libloading::Library::new("libjack.so.0") }?;
        // SAFETY: every type below matches the documented C declaration of its symbol, and the
        // library is leaked after a successful load, so the pointers stay valid.
        let api = unsafe {
            let error: MessageFn = quiet;
            // Probing for a server is normal here, so libjack must not write to stderr.
            for name in [c"jack_set_error_function", c"jack_set_info_function"] {
                let set = lib.get::<unsafe extern "C" fn(MessageFn)>(name)?;
                set(error);
            }
            Api {
                client_open: *lib.get(c"jack_client_open")?,
                client_close: *lib.get(c"jack_client_close")?,
                client_name: *lib.get(c"jack_get_client_name")?,
                uuid_for_name: lib.get(c"jack_get_uuid_for_client_name").ok().map(|f| *f),
                activate: *lib.get(c"jack_activate")?,
                sample_rate: *lib.get(c"jack_get_sample_rate")?,
                buffer_size: *lib.get(c"jack_get_buffer_size")?,
                get_ports: *lib.get(c"jack_get_ports")?,
                free: *lib.get(c"jack_free")?,
                port_by_name: *lib.get(c"jack_port_by_name")?,
                port_flags: *lib.get(c"jack_port_flags")?,
                port_register: *lib.get(c"jack_port_register")?,
                port_buffer: *lib.get(c"jack_port_get_buffer")?,
                port_latency: *lib.get(c"jack_port_get_latency_range")?,
                disconnect: *lib.get(c"jack_disconnect")?,
                connect: *lib.get(c"jack_connect")?,
                set_process: *lib.get(c"jack_set_process_callback")?,
                set_xrun: *lib.get(c"jack_set_xrun_callback")?,
                set_port_change: *lib.get(c"jack_set_port_registration_callback")?,
                set_client_change: *lib.get(c"jack_set_client_registration_callback")?,
                on_shutdown: *lib.get(c"jack_on_shutdown")?,
            }
        };
        std::mem::forget(lib);
        Ok(api)
    }
}
