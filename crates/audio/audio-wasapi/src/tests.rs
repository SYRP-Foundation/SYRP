// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Error, rate and buffer-size tests against the mock endpoint, named after the behaviours of
//! WP-2.2-08.

use syrp_device_api::{DeviceError, DeviceId};
use syrp_error::Diagnostic;

use crate::caps::{Capabilities, Offer, SHARED_RATES, exclusive_format};
use crate::endpoint::{Backend, Endpoint, EnginePeriods, Flow};
use crate::format::{Encoding, hns_to_frames};
use crate::mock::{MockBackend, MockEndpoint};
use crate::{WasapiError, WasapiErrorKind, WasapiMode};

const IN_USE: u32 = 0x8889_000A;
const NOT_ALLOWED: u32 = 0x8889_000E;

fn query(mode: WasapiMode, endpoint: &MockEndpoint) -> Offer {
    Capabilities::query(endpoint, mode).unwrap().offer
}

#[test]
fn b1_every_error_kind_has_its_own_catalogued_code() {
    let catalogue = include_str!("../../../../errors/device.toml");
    let kinds = [
        (WasapiErrorKind::CallFailed, "SYRP-DEVICE-0200"),
        (WasapiErrorKind::DeviceInUse, "SYRP-DEVICE-0201"),
        (WasapiErrorKind::ExclusiveModeNotAllowed, "SYRP-DEVICE-0202"),
        (WasapiErrorKind::UnsupportedFormat, "SYRP-DEVICE-0203"),
        (WasapiErrorKind::Invalidated, "SYRP-DEVICE-0204"),
        (WasapiErrorKind::ServiceNotRunning, "SYRP-DEVICE-0205"),
        (WasapiErrorKind::ThreadFailed, "SYRP-DEVICE-0206"),
        (
            WasapiErrorKind::Contract(DeviceError::NotFound),
            "SYRP-DEVICE-0001",
        ),
    ];
    for (kind, code) in kinds {
        assert_eq!(WasapiError::new(kind, "t").code().as_str(), code);
        assert!(catalogue.contains(&format!("code = \"{code}\"")), "{code}");
    }
}

#[test]
fn b1_errors_keep_the_hresult_and_map_to_the_nearest_device_error() {
    let cases = [
        (
            IN_USE,
            WasapiErrorKind::DeviceInUse,
            DeviceError::UnsupportedSetup,
        ),
        (
            NOT_ALLOWED,
            WasapiErrorKind::ExclusiveModeNotAllowed,
            DeviceError::UnsupportedSetup,
        ),
        (
            0x8889_0008,
            WasapiErrorKind::UnsupportedFormat,
            DeviceError::UnsupportedSetup,
        ),
        (
            0x8889_0004,
            WasapiErrorKind::Invalidated,
            DeviceError::Disconnected,
        ),
        (
            0x8889_0026,
            WasapiErrorKind::Invalidated,
            DeviceError::Disconnected,
        ),
        (
            0x8889_0010,
            WasapiErrorKind::ServiceNotRunning,
            DeviceError::Disconnected,
        ),
        (
            0x8007_0490,
            WasapiErrorKind::Contract(DeviceError::NotFound),
            DeviceError::NotFound,
        ),
        (
            0x8000_4005,
            WasapiErrorKind::CallFailed,
            DeviceError::UnsupportedSetup,
        ),
    ];
    for (hresult, kind, mapped) in cases {
        let e = WasapiError::from_hresult("IAudioClient::Start", hresult as i32);
        assert_eq!((e.kind(), DeviceError::from(e)), (kind, mapped));
        assert_eq!(e.hresult(), Some(hresult as i32));
    }
    let text = WasapiError::from_hresult("IAudioClient::Start", IN_USE as i32).to_string();
    assert_eq!(
        text,
        "IAudioClient::Start: the endpoint is in use (HRESULT 0x8889000A)"
    );
}

#[test]
fn b1_the_mock_scripts_a_whole_system() {
    let backend = MockBackend {
        endpoints: vec![MockEndpoint::new("mic", Flow::Capture)],
        default_render: None,
        ..MockBackend::default()
    };
    let (found, flow, default) = backend
        .run(|b| {
            let endpoint = b.endpoint(b.list(Flow::Capture)?[0].id())?;
            Ok((endpoint.info()?, endpoint.flow()?, b.default_render()?))
        })
        .unwrap();
    assert_eq!(
        (found.name(), flow, default),
        ("mic name", Flow::Capture, None)
    );
    let missing = backend.run(|b| b.endpoint(&DeviceId::new("gone")).map(|_| ()));
    assert_eq!(
        missing.map_err(DeviceError::from),
        Err(DeviceError::NotFound)
    );
}

#[test]
fn b2_type_names_syrp_choice() {
    assert_eq!(WasapiMode::Shared.type_name(), "WASAPI shared");
    assert_eq!(WasapiMode::Exclusive.type_name(), "WASAPI exclusive");
    let low = WasapiMode::SharedLowLatency.type_name();
    assert_eq!(low, "WASAPI shared low-latency");
}

#[test]
fn b2_shared_rates_syrp_choice() {
    let listed = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
    assert_eq!(SHARED_RATES, listed);
    for mode in [WasapiMode::Shared, WasapiMode::SharedLowLatency] {
        let mut endpoint = MockEndpoint::new("e", Flow::Render);
        assert_eq!(query(mode, &endpoint).rates, listed);
        endpoint.mix.rate = 16_000;
        let rates = query(mode, &endpoint).rates;
        assert_eq!(rates[0], 16_000, "the mix rate is always offered");
        assert_eq!(rates[1..], listed);
    }
}

#[test]
fn b2_shared_sizes_are_the_default_and_minimum_periods() {
    let caps = query(WasapiMode::Shared, &MockEndpoint::new("e", Flow::Render));
    assert_eq!(caps.sizes, [144, 480]);
}

#[test]
fn b2_low_latency_sizes_are_the_engine_range() {
    let mut endpoint = MockEndpoint::new("e", Flow::Render);
    let sizes = |e: &MockEndpoint| query(WasapiMode::SharedLowLatency, e).sizes;
    assert_eq!(sizes(&endpoint), [144, 192, 240, 288, 336, 384, 432, 480]);
    // A driver without low-latency support reports one period for everything.
    endpoint.engine = EnginePeriods {
        default: 480,
        fundamental: 480,
        minimum: 480,
        maximum: 480,
    };
    assert_eq!(sizes(&endpoint), [480]);
    // Nonsense from a driver neither hangs nor offers a period of nothing.
    endpoint.engine = EnginePeriods {
        default: 0,
        fundamental: 0,
        minimum: 0,
        maximum: u32::MAX,
    };
    let odd = sizes(&endpoint);
    assert_eq!((odd[0], odd.len()), (1, 1_023));
}

#[test]
fn b2_exclusive_rates_are_the_accepted_ones() {
    let mut endpoint = MockEndpoint::new("e", Flow::Render);
    endpoint.exclusive = Ok(vec![
        (Encoding::I24, 96_000),
        (Encoding::I16, 44_100),
        (Encoding::I24In32, 96_000),
        (Encoding::F32, 11_025), // never asked about
    ]);
    let caps = query(WasapiMode::Exclusive, &endpoint);
    assert_eq!(caps.rates, [44_100, 96_000]);
    let chosen = |rate| exclusive_format(&endpoint, &endpoint.mix, rate).unwrap();
    assert_eq!(chosen(96_000).unwrap().encoding, Encoding::I24In32);
    assert_eq!(chosen(48_000), None);
}

#[test]
fn b2_exclusive_sizes_span_the_device_periods_syrp_choice() {
    // 3 ms and 10 ms at 44.1 and 48 kHz are 132, 144, 441 and 480 frames.
    let caps = query(WasapiMode::Exclusive, &MockEndpoint::new("e", Flow::Render));
    assert_eq!(
        caps.sizes,
        [
            132, 144, 160, 192, 224, 256, 288, 320, 352, 384, 416, 441, 448, 480
        ]
    );
}

#[test]
fn b2_an_endpoint_closed_to_exclusive_mode_offers_no_rates() {
    for hresult in [IN_USE, NOT_ALLOWED] {
        let mut endpoint = MockEndpoint::new("e", Flow::Render);
        endpoint.exclusive = Err(hresult);
        let caps = query(WasapiMode::Exclusive, &endpoint);
        assert!(caps.rates.is_empty());
        assert!(caps.sizes.is_empty());
    }
    let mut endpoint = MockEndpoint::new("e", Flow::Render);
    endpoint.exclusive = Err(0x8889_0004);
    let e = Capabilities::query(&endpoint, WasapiMode::Exclusive).unwrap_err();
    assert_eq!(e.kind(), WasapiErrorKind::Invalidated);
}

#[test]
fn b2_periods_round_to_the_nearest_frame() {
    assert_eq!(hns_to_frames(100_000, 44_100), 441);
    assert_eq!(hns_to_frames(101_587, 44_100), 448);
    assert_eq!(hns_to_frames(26_667, 48_000), 128);
    assert_eq!(hns_to_frames(-1, 48_000), 0);
    assert_eq!(hns_to_frames(i64::MAX, u32::MAX), u32::MAX);
}
