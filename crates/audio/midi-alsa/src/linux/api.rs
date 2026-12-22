// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! alsa-lib's UMP functions, looked up at run time.
//!
//! Calling them directly would keep the whole program from starting where alsa-lib is older.

use std::ffi::{CStr, c_char, c_int, c_uchar, c_uint, c_void};
use std::sync::LazyLock;

use alsa_sys::{
    self as alsa, snd_ctl_t as Ctl, snd_seq_t as SeqHandle, snd_seq_ump_event_t as UmpEvent,
    snd_ump_block_info_t as Block, snd_ump_endpoint_info_t as Endpoint, snd_ump_t as Ump,
};

/// Declares a table of functions that are looked up together. For each name the macro writes the
/// field, the lookup and a compile-time check of the type against `alsa-sys`, which would
/// otherwise be three lists to keep equal by hand.
macro_rules! functions {
    ($(#[$doc:meta])* $table:ident { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        $(#[$doc])*
        pub(super) struct $table {
            $(pub(super) $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl $table {
            fn load() -> Option<Self> {
                // Never called, and generic so that no code (and no link to alsa-lib) comes of it.
                #[allow(dead_code)]
                fn types_match<T>(_: T) {
                    $(let _: unsafe extern "C" fn($($arg),*) $(-> $ret)? = alsa::$name;)*
                }
                Some($table {
                    $($name: {
                        let name = concat!(stringify!($name), "\0");
                        let name = CStr::from_bytes_with_nul(name.as_bytes()).ok()?;
                        // SAFETY: `types_match` checks the type against alsa-sys's declaration.
                        unsafe { function(name)? }
                    },)*
                })
            }
        }
    };
}

/// Looks up a function in the libraries of this program.
///
/// # Safety
/// `F` is a function pointer type, and the right one for the function called `name`.
unsafe fn function<F: Copy>(name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: the name is a C string.
    let address = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    if address.is_null() {
        return None;
    }
    // SAFETY: the sizes are equal, and the caller guarantees that a pointer to this function
    // has the type `F`.
    Some(unsafe { std::mem::transmute_copy(&address) })
}

functions! {
    /// Endpoints of the kernel, and sequencer clients that speak UMP (alsa-lib 1.2.10).
    UmpApi {
        snd_ctl_ump_next_device: fn(*mut Ctl, *mut c_int) -> c_int;
        snd_ctl_ump_endpoint_info: fn(*mut Ctl, *mut Endpoint) -> c_int;
        snd_ctl_ump_block_info: fn(*mut Ctl, *mut Block) -> c_int;
        snd_ump_open: fn(*mut *mut Ump, *mut *mut Ump, *const c_char, c_int) -> c_int;
        snd_ump_close: fn(*mut Ump) -> c_int;
        snd_ump_rawmidi: fn(*mut Ump) -> *mut alsa::snd_rawmidi_t;
        snd_ump_rawmidi_params: fn(*mut Ump, *mut alsa::snd_rawmidi_params_t) -> c_int;
        snd_ump_rawmidi_params_current: fn(*mut Ump, *mut alsa::snd_rawmidi_params_t) -> c_int;
        snd_ump_poll_descriptors_count: fn(*mut Ump) -> c_int;
        snd_ump_poll_descriptors: fn(*mut Ump, *mut libc::pollfd, c_uint) -> c_int;
        snd_ump_read: fn(*mut Ump, *mut c_void, usize) -> isize;
        snd_ump_write: fn(*mut Ump, *const c_void, usize) -> isize;
        snd_ump_endpoint_info_malloc: fn(*mut *mut Endpoint) -> c_int;
        snd_ump_endpoint_info_free: fn(*mut Endpoint);
        snd_ump_endpoint_info_get_device: fn(*const Endpoint) -> c_int;
        snd_ump_endpoint_info_get_flags: fn(*const Endpoint) -> c_uint;
        snd_ump_endpoint_info_get_protocol: fn(*const Endpoint) -> c_uint;
        snd_ump_endpoint_info_get_num_blocks: fn(*const Endpoint) -> c_uint;
        snd_ump_endpoint_info_get_manufacturer_id: fn(*const Endpoint) -> c_uint;
        snd_ump_endpoint_info_get_family_id: fn(*const Endpoint) -> c_uint;
        snd_ump_endpoint_info_get_model_id: fn(*const Endpoint) -> c_uint;
        snd_ump_endpoint_info_get_sw_revision: fn(*const Endpoint) -> *const c_uchar;
        snd_ump_endpoint_info_get_name: fn(*const Endpoint) -> *const c_char;
        snd_ump_endpoint_info_get_product_id: fn(*const Endpoint) -> *const c_char;
        snd_ump_block_info_malloc: fn(*mut *mut Block) -> c_int;
        snd_ump_block_info_free: fn(*mut Block);
        snd_ump_block_info_set_block_id: fn(*mut Block, c_uint);
        snd_ump_block_info_get_active: fn(*const Block) -> c_uint;
        snd_ump_block_info_get_direction: fn(*const Block) -> c_uint;
        snd_ump_block_info_get_first_group: fn(*const Block) -> c_uint;
        snd_ump_block_info_get_num_groups: fn(*const Block) -> c_uint;
        snd_ump_block_info_get_name: fn(*const Block) -> *const c_char;
        snd_seq_set_client_ump_conversion: fn(*mut SeqHandle, c_int) -> c_int;
        snd_seq_ump_event_input: fn(*mut SeqHandle, *mut *mut UmpEvent) -> c_int;
        snd_seq_ump_event_output_direct: fn(*mut SeqHandle, *mut UmpEvent) -> c_int;
    }
}

functions! {
    /// Setters, and the creation of virtual endpoints (alsa-lib 1.2.13).
    VirtualApi {
        snd_seq_create_ump_endpoint: fn(*mut SeqHandle, *const Endpoint, c_uint) -> c_int;
        snd_seq_create_ump_block: fn(*mut SeqHandle, c_int, *const Block) -> c_int;
        snd_ump_endpoint_info_set_device: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_flags: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_protocol_caps: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_protocol: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_num_blocks: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_manufacturer_id: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_family_id: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_model_id: fn(*mut Endpoint, c_uint);
        snd_ump_endpoint_info_set_sw_revision: fn(*mut Endpoint, *const c_uchar);
        snd_ump_endpoint_info_set_name: fn(*mut Endpoint, *const c_char);
        snd_ump_endpoint_info_set_product_id: fn(*mut Endpoint, *const c_char);
        snd_ump_block_info_set_device: fn(*mut Block, c_uint);
        snd_ump_block_info_set_active: fn(*mut Block, c_uint);
        snd_ump_block_info_set_direction: fn(*mut Block, c_uint);
        snd_ump_block_info_set_first_group: fn(*mut Block, c_uint);
        snd_ump_block_info_set_num_groups: fn(*mut Block, c_uint);
        snd_ump_block_info_set_name: fn(*mut Block, *const c_char);
    }
}

/// `None` if alsa-lib is older than 1.2.10.
pub(super) static UMP: LazyLock<Option<UmpApi>> = LazyLock::new(UmpApi::load);
/// `None` if alsa-lib is older than 1.2.13.
pub(super) static VIRTUAL: LazyLock<Option<VirtualApi>> = LazyLock::new(VirtualApi::load);
