// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a UMP endpoint has told the service about itself.

use std::ffi::c_void;

use windows_core::{HRESULT, HSTRING};
use windows_sys::Win32::System::Com::CoTaskMemFree;

use super::{function_block, items, object, ok, out};
use crate::driver::Result;
use crate::midi2::*;
use crate::{UmpDeviceIdentity, UmpEndpointDetails, UmpProtocol};

/// The protocol in use, and the description if the endpoint has given one.
pub(super) fn details(
    info: &IMidiEndpointDeviceInformation,
) -> Result<(UmpProtocol, Option<UmpEndpointDetails>)> {
    // SAFETY: every out parameter is writable, here and in `identity`.
    unsafe {
        let blocks = object("GetDeclaredFunctionBlocks", |b| {
            info.GetDeclaredFunctionBlocks(b)
        })?;
        let blocks = items(&blocks)?;
        let declared: Option<IMidiDeclaredEndpointInfo> = out("GetDeclaredEndpointInfo", |i| {
            info.GetDeclaredEndpointInfo(i)
        })?;
        let stream: Option<IMidiDeclaredStreamConfiguration> =
            out("GetDeclaredStreamConfiguration", |c| {
                info.GetDeclaredStreamConfiguration(c)
            })?;
        let in_use = match stream {
            Some(stream) => match out("Protocol", |p| stream.get_Protocol(p))? {
                1 => Some(UmpProtocol::Midi1),
                2 => Some(UmpProtocol::Midi2),
                _ => None,
            },
            None => None,
        };
        let Some(declared) = declared else {
            return Ok((in_use.unwrap_or(UmpProtocol::Midi1), None));
        };
        // Without a word from the device about the protocol, the better one it offers.
        let midi2 = out("SupportsMidi20Protocol", |b| {
            declared.get_SupportsMidi20Protocol(b)
        })?;
        let protocol = in_use.unwrap_or(if midi2 {
            UmpProtocol::Midi2
        } else {
            UmpProtocol::Midi1
        });
        // The service always has an object. It is blank unless the device answered discovery,
        // which includes a version of the specification from 1 up.
        let version: u8 = out("SpecificationVersionMajor", |v| {
            declared.get_SpecificationVersionMajor(v)
        })?;
        if version == 0 && blocks.is_empty() {
            return Ok((protocol, None));
        }
        let instance: HSTRING = out("ProductInstanceId", |s| declared.get_ProductInstanceId(s))?;
        let is_static = out("HasStaticFunctionBlocks", |b| {
            declared.get_HasStaticFunctionBlocks(b)
        })?;
        let mut details = UmpEndpointDetails::new()
            .with_protocol(protocol)
            .with_identity(identity(info)?)
            .with_product_instance_id(instance.to_string_lossy())
            .with_static_blocks(is_static);
        for block in &blocks {
            details = details.with_function_block(function_block(block)?);
        }
        Ok((protocol, Some(details)))
    }
}

/// The device identity: all zeros if the endpoint gave none.
fn identity(info: &IMidiEndpointDeviceInformation) -> Result<UmpDeviceIdentity> {
    // SAFETY: as in `details`.
    unsafe {
        let declared: Option<IMidiDeclaredDeviceIdentity> =
            out("GetDeclaredDeviceIdentity", |i| {
                info.GetDeclaredDeviceIdentity(i)
            })?;
        let Some(declared) = declared else {
            return Ok(UmpDeviceIdentity::new([0; 3], 0, 0, [0; 4]));
        };
        let byte = |call, f: &dyn Fn(*mut u8) -> HRESULT| out(call, f);
        let family = from_septets(
            byte("DeviceFamilyLsb", &|b| declared.get_DeviceFamilyLsb(b))?,
            byte("DeviceFamilyMsb", &|b| declared.get_DeviceFamilyMsb(b))?,
        );
        let model = from_septets(
            byte("DeviceFamilyModelNumberLsb", &|b| {
                declared.get_DeviceFamilyModelNumberLsb(b)
            })?,
            byte("DeviceFamilyModelNumberMsb", &|b| {
                declared.get_DeviceFamilyModelNumberMsb(b)
            })?,
        );
        Ok(UmpDeviceIdentity::new(
            bytes("SystemExclusiveId", |n, b| {
                declared.get_SystemExclusiveId(n, b)
            })?,
            family,
            model,
            bytes("SoftwareRevisionLevel", |n, b| {
                declared.get_SoftwareRevisionLevel(n, b)
            })?,
        ))
    }
}

/// A 14-bit number from its two halves.
pub(super) fn from_septets(lsb: u8, msb: u8) -> u16 {
    u16::from(lsb & 0x7F) | u16::from(msb & 0x7F) << 7
}

/// The two halves of a 14-bit number, low half first.
pub(super) fn septets(value: u16) -> [u8; 2] {
    #[allow(clippy::cast_possible_truncation)] // seven bits each
    [(value & 0x7F) as u8, (value >> 7 & 0x7F) as u8]
}

/// The first `N` bytes of an array that a call returns, and zeros if it is shorter.
pub(super) fn bytes<const N: usize>(
    call: &'static str,
    f: impl FnOnce(*mut u32, *mut *mut u8) -> HRESULT,
) -> Result<[u8; N]> {
    let (mut len, mut data) = (0, std::ptr::null_mut());
    ok(call, f(&raw mut len, &raw mut data))?;
    let mut bytes = [0; N];
    if !data.is_null() {
        // SAFETY: the call returned `len` bytes at `data`, and this function now owns them,
        // to be freed with `CoTaskMemFree`.
        unsafe {
            let all = std::slice::from_raw_parts(data, len as usize);
            bytes.iter_mut().zip(all).for_each(|(to, from)| *to = *from);
            CoTaskMemFree(data.cast::<c_void>());
        }
    }
    Ok(bytes)
}
