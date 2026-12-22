// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Behaviour tests for syrp-audio-alsa (WP-2.2-10), run on every OS against [`mock`]. The
//! allocator guard is on, so the engine tests can prove the loop never allocates.

#[cfg(target_os = "linux")]
mod alsa;
mod device;
mod engine;
mod list;
mod mock;
mod negotiate;
mod watch;

use crate::AlsaError;
use crate::pcm::Errno;
use syrp_device_api::DeviceError;
use syrp_error::Diagnostic as _;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

#[test]
fn b1_errors_carry_the_errno_and_map_to_the_nearest_device_error() {
    let cases = [
        (
            AlsaError::opening(Errno::NOENT),
            "0400",
            DeviceError::NotFound,
        ),
        (
            AlsaError::opening(Errno::INVAL),
            "0400",
            DeviceError::UnsupportedSetup,
        ),
        (
            AlsaError::opening(Errno::BUSY),
            "0401",
            DeviceError::UnsupportedSetup,
        ),
        (
            AlsaError::configuring(Errno::INVAL),
            "0402",
            DeviceError::UnsupportedSetup,
        ),
        (
            AlsaError::streaming(Errno::INVAL),
            "0403",
            DeviceError::Disconnected,
        ),
        (
            AlsaError::opening(Errno::NODEV),
            "0404",
            DeviceError::Disconnected,
        ),
        (
            AlsaError::configuring(Errno::NXIO),
            "0404",
            DeviceError::Disconnected,
        ),
        (
            AlsaError::streaming(Errno::SHUTDOWN),
            "0404",
            DeviceError::Disconnected,
        ),
        (
            AlsaError::ListFailed { errno: -5 },
            "0405",
            DeviceError::UnsupportedSetup,
        ),
    ];
    for (error, code, nearest) in cases {
        assert_eq!(error.code().as_str(), format!("SYRP-DEVICE-{code}"));
        assert_eq!(DeviceError::from(error), nearest);
        let errno = error.errno().unwrap();
        assert!(errno < 0);
        assert!(error.to_string().ends_with(&format!("(errno {errno})")));
    }
    assert_eq!(AlsaError::ThreadFailed.code().as_str(), "SYRP-DEVICE-0406");
    let contract = AlsaError::from(DeviceError::NotOpen);
    assert_eq!(contract.code(), DeviceError::NotOpen.code());
    assert_eq!(contract.to_string(), DeviceError::NotOpen.to_string());
}

#[test]
fn b1_every_error_code_is_catalogued_in_this_crates_block() {
    let catalogue = include_str!("../../../../../errors/device.toml");
    let codes = |line: &str| line.strip_prefix("code = \"SYRP-DEVICE-04").is_some();
    assert_eq!(catalogue.lines().filter(|l| codes(l)).count(), 7);
}
