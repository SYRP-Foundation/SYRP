// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: argument values, colours and time tags.

use proptest::prelude::*;
use syrp_osc::{OscArgument, OscColour, OscTimeTag, OscType};
use syrp_sys::Time;

#[test]
fn b2_arguments_report_their_type_and_value() {
    let colour = OscColour::from_u32(0x1122_3344);
    let args = [
        OscArgument::int32(-1),
        OscArgument::float32(0.25),
        OscArgument::string("s".into()),
        OscArgument::blob(vec![7]),
        OscArgument::colour(colour),
    ];
    let types = [
        (OscType::Int32, 'i'),
        (OscType::Float32, 'f'),
        (OscType::String, 's'),
        (OscType::Blob, 'b'),
        (OscType::Colour, 'r'),
    ];
    for (i, (arg, (kind, tag))) in args.iter().zip(types).enumerate() {
        assert_eq!((arg.osc_type(), kind.tag()), (kind, tag));
        let is = [
            arg.is_int32(),
            arg.is_float32(),
            arg.is_string(),
            arg.is_blob(),
            arg.is_colour(),
        ];
        let has = [
            arg.as_int32().is_some(),
            arg.as_float32().is_some(),
            arg.as_str().is_some(),
            arg.as_blob().is_some(),
            arg.as_colour().is_some(),
        ];
        let only: Vec<bool> = (0..5).map(|j| i == j).collect();
        assert_eq!(is.to_vec(), only);
        assert_eq!(has.to_vec(), only);
    }
    assert_eq!(
        (colour.r, colour.g, colour.b, colour.a),
        (0x11, 0x22, 0x33, 0x44)
    );
    assert_eq!(colour.to_u32(), 0x1122_3344);
}

#[test]
fn b2_time_tags_convert_to_and_from_time() {
    assert!(OscTimeTag::immediately().is_immediately());
    assert_eq!(OscTimeTag::default(), OscTimeTag::from_raw(1));
    assert!(OscTimeTag::immediately().to_time() < Time::from_millis(0));
    // 1970-01-01 is 2 208 988 800 s after the NTP epoch; half a second is 2^31.
    let half = OscTimeTag::from_time(Time::from_millis(500));
    assert_eq!(half.to_raw(), (2_208_988_800 << 32) + (1 << 31));
    assert_eq!(
        OscTimeTag::from_time(Time::from_millis(i64::MIN)).to_raw(),
        0
    );
    let late = OscTimeTag::from_time(Time::from_millis(i64::MAX));
    assert_eq!(late.to_raw(), u64::MAX);
}

proptest! {
    #[test]
    fn b2_every_millisecond_survives_a_time_tag(
        millis in -2_208_988_800_000_i64..2_085_978_495_000,
    ) {
        let time = Time::from_millis(millis);
        prop_assert_eq!(OscTimeTag::from_time(time).to_time(), time);
    }
}
