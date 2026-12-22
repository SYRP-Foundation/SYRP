// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Sound cards and PCM name hints from alsa-lib.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{self, NonNull};

use alsa_sys as ffi;

use super::pcm::check;
use crate::AlsaError;
use crate::pcm::{CardPcm, Errno, Hint};

fn listing(e: Errno) -> AlsaError {
    AlsaError::ListFailed { errno: e.0 }
}

/// Copies a string alsa-lib still owns; null reads as empty.
///
/// # Safety
/// `text` is null, or points to a NUL-terminated string that stays valid during the call.
unsafe fn copy(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: not null, and valid and terminated by this function's contract.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

/// An open control handle, closed on drop.
struct Ctl(NonNull<ffi::snd_ctl_t>);

impl Drop for Ctl {
    fn drop(&mut self) {
        // SAFETY: the handle is open and closed only here.
        unsafe { ffi::snd_ctl_close(self.0.as_ptr()) };
    }
}

struct CardInfo(NonNull<ffi::snd_ctl_card_info_t>);

impl Drop for CardInfo {
    fn drop(&mut self) {
        // SAFETY: allocated by `snd_ctl_card_info_malloc` and freed only here.
        unsafe { ffi::snd_ctl_card_info_free(self.0.as_ptr()) };
    }
}

struct PcmInfo(NonNull<ffi::snd_pcm_info_t>);

impl Drop for PcmInfo {
    fn drop(&mut self) {
        // SAFETY: allocated by `snd_pcm_info_malloc` and freed only here.
        unsafe { ffi::snd_pcm_info_free(self.0.as_ptr()) };
    }
}

/// Every PCM device of every card, in card order. A card that vanishes meanwhile is skipped.
pub(super) fn cards() -> Result<Vec<CardPcm>, AlsaError> {
    let mut found = Vec::new();
    let mut index: c_int = -1;
    loop {
        // SAFETY: `index` is a local the call reads and writes; -1 asks for the first card.
        check(unsafe { ffi::snd_card_next(&mut index) }).map_err(listing)?;
        if index < 0 {
            return Ok(found);
        }
        let _ = card_pcms(index, &mut found);
    }
}

fn card_pcms(index: c_int, found: &mut Vec<CardPcm>) -> Result<(), Errno> {
    let name = CString::new(format!("hw:{index}")).map_err(|_| Errno::INVAL)?;
    let (mut ctl, mut card, mut info) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    // SAFETY: `name` is NUL-terminated; each out-pointer receives a new object that the
    // wrapper built right after it owns.
    let ctl = unsafe {
        check(ffi::snd_ctl_open(
            &mut ctl,
            name.as_ptr(),
            ffi::SND_CTL_NONBLOCK as c_int,
        ))?;
        Ctl(NonNull::new(ctl).ok_or(Errno::INVAL)?)
    };
    // SAFETY: as above.
    let card = unsafe {
        check(ffi::snd_ctl_card_info_malloc(&mut card))?;
        CardInfo(NonNull::new(card).ok_or(Errno::INVAL)?)
    };
    // SAFETY: as above.
    let info = unsafe {
        check(ffi::snd_pcm_info_malloc(&mut info))?;
        PcmInfo(NonNull::new(info).ok_or(Errno::INVAL)?)
    };
    let (ctl, card, info) = (ctl.0.as_ptr(), card.0.as_ptr(), info.0.as_ptr());
    // SAFETY: the handle is open and `card` is live; the strings are copied while it is.
    let (card_id, card_name) = unsafe {
        check(ffi::snd_ctl_card_info(ctl, card))?;
        (
            copy(ffi::snd_ctl_card_info_get_id(card)),
            copy(ffi::snd_ctl_card_info_get_name(card)),
        )
    };
    let mut device: c_int = -1;
    loop {
        // SAFETY: the handle is open; `device` is a local, and -1 asks for the first device.
        check(unsafe { ffi::snd_ctl_pcm_next_device(ctl, &mut device) })?;
        let Ok(number) = u32::try_from(device) else {
            return Ok(());
        };
        let has = |stream| {
            // SAFETY: the handle is open and `info` is live.
            unsafe {
                ffi::snd_pcm_info_set_device(info, number);
                ffi::snd_pcm_info_set_subdevice(info, 0);
                ffi::snd_pcm_info_set_stream(info, stream);
                ffi::snd_ctl_pcm_info(ctl, info) >= 0
            }
        };
        let capture = has(ffi::SND_PCM_STREAM_CAPTURE);
        // Asked last, so that `info` holds the playback name when there is one.
        let playback = has(ffi::SND_PCM_STREAM_PLAYBACK);
        if !playback && !(capture && has(ffi::SND_PCM_STREAM_CAPTURE)) {
            continue;
        }
        found.push(CardPcm {
            card_id: card_id.clone(),
            card_name: card_name.clone(),
            device: number,
            // SAFETY: `info` is live and was filled by the last successful query.
            pcm_name: unsafe { copy(ffi::snd_pcm_info_get_name(info)) },
            playback,
        });
    }
}

/// The hint array, freed on drop.
struct Hints(NonNull<*mut c_void>);

impl Drop for Hints {
    fn drop(&mut self) {
        // SAFETY: the array came from `snd_device_name_hint` and is freed only here.
        unsafe { ffi::snd_device_name_free_hint(self.0.as_ptr()) };
    }
}

/// One field of a hint, or empty when the hint lacks it.
///
/// # Safety
/// `hint` is an entry of a live hint array.
unsafe fn field(hint: *const c_void, key: &CStr) -> String {
    // SAFETY: `hint` is live by contract and `key` is NUL-terminated. The result is null or a
    // string from `malloc` that the caller frees.
    unsafe {
        let text = ffi::snd_device_name_get_hint(hint, key.as_ptr());
        let copied = copy(text);
        libc::free(text.cast());
        copied
    }
}

/// The PCM names the alsa-lib configuration advertises.
pub(super) fn hints() -> Result<Vec<Hint>, AlsaError> {
    let mut array = ptr::null_mut();
    // SAFETY: the interface name is NUL-terminated; -1 means all cards, and `array` receives a
    // new array that the `Hints` built next owns.
    check(unsafe { ffi::snd_device_name_hint(-1, c"pcm".as_ptr(), &mut array) })
        .map_err(listing)?;
    let Some(array) = NonNull::new(array).map(Hints) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    let mut entry = array.0.as_ptr();
    // SAFETY: the array is live and ends with a null entry, which stops the walk.
    unsafe {
        while !(*entry).is_null() {
            found.push(Hint {
                name: field(*entry, c"NAME"),
                description: field(*entry, c"DESC"),
            });
            entry = entry.add(1);
        }
    }
    Ok(found)
}
