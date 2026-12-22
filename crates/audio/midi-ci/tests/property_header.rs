// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: the JSON headers of property exchange.

use proptest::prelude::*;
use syrp_midi_ci::property::{
    Extended, Pagination, PropertyReplyHeader, PropertyRequestHeader, PropertySubscriptionHeader,
    SubscriptionCommand,
};
use syrp_midi_ci::{Encoding, MidiCiError};

/// Examples from M2-103-UM §7.4, §8.6.2 and §11.
#[test]
fn b6_headers_match_the_specification_examples() {
    for json in [
        r#"{"resource":"ExampleList","offset":10,"limit":5}"#,
        r#"{"resource":"X-ProgramEdit","resId":"abcd"}"#,
        r#"{"resource":"X-ProgramEdit","resId":"abcd","setPartial":true}"#,
    ] {
        let header = PropertyRequestHeader::parse(json.as_bytes()).unwrap();
        assert_eq!(header.to_json(), json);
        assert!(header.extended.is_empty());
    }
    for json in [
        r#"{"status":200}"#,
        r#"{"status":400,"message":"Inquiry Header does not specify the Resource."}"#,
        r#"{"status":200,"totalCount":128}"#,
    ] {
        let header = PropertyReplyHeader::parse(json.as_bytes()).unwrap();
        assert_eq!(header.to_json(), json);
    }
    for json in [
        r#"{"command":"start","resource":"CurrentMode"}"#,
        r#"{"command":"partial","subscribeId":"sub138047"}"#,
        r#"{"command":"end","subscribeId":"sub138047"}"#,
    ] {
        let header = PropertySubscriptionHeader::parse(json.as_bytes()).unwrap();
        assert_eq!(header.to_json(), json);
    }
}

#[test]
fn b6_absent_header_properties_get_defaults() {
    let request = PropertyRequestHeader::parse(br#"{ "resource" : "A" }"#).unwrap();
    assert_eq!(request, PropertyRequestHeader::new("A"));
    assert_eq!(request.mutual_encoding, Encoding::Ascii);
    assert_eq!(request.media_type, "application/json");
    let reply = PropertyReplyHeader::parse(br#"{"status":200}"#).unwrap();
    assert_eq!(reply, PropertyReplyHeader::default());
    assert_eq!(reply.cache_time, 0);
}

#[test]
fn b6_bad_headers_are_coded_errors() {
    for json in [
        "",
        "[]",
        "{",
        "{}",
        r#"{"resource":7}"#,
        r#"{"resource":"A","offset":1}"#,
        r#"{"resource":"A","offset":1,"limit":0}"#,
        r#"{"resource":"A","offset":-1,"limit":1}"#,
        r#"{"resource":"A","setPartial":"yes"}"#,
        r#"{"resource":"\ud800"}"#,
    ] {
        let result = PropertyRequestHeader::parse(json.as_bytes());
        assert_eq!(result, Err(MidiCiError::InvalidHeader), "{json}");
    }
    let result = PropertyReplyHeader::parse(br#"{"status":70000}"#);
    assert_eq!(result, Err(MidiCiError::InvalidHeader));
    let result = PropertyRequestHeader::parse(br#"{"resource":"A","mutualEncoding":"rot13"}"#);
    assert_eq!(result, Err(MidiCiError::UnsupportedEncoding));
}

#[test]
fn b6_extended_properties_never_repeat_a_field() {
    let keys = [
        "status",
        "message",
        "mutualEncoding",
        "mediaType",
        "cacheTime",
        "x",
    ];
    let extended = Extended::from_iter(keys.map(|key| (key.to_owned(), 7.into())));
    let reply = PropertyReplyHeader {
        extended,
        ..Default::default()
    };
    assert_eq!(reply.to_json(), r#"{"status":200,"x":7}"#);

    let mut request = PropertyRequestHeader::new("A");
    let keys = [
        "resource",
        "resId",
        "setPartial",
        "offset",
        "limit",
        "status",
    ];
    request.extended = Extended::from_iter(keys.map(|key| (key.to_owned(), 7.into())));
    assert_eq!(request.to_json(), r#"{"resource":"A","status":7}"#);

    let mut start = PropertySubscriptionHeader::new(SubscriptionCommand::Start);
    let keys = ["command", "subscribeId", "resource", "resId", "offset"];
    start.extended = Extended::from_iter(keys.map(|key| (key.to_owned(), 7.into())));
    assert_eq!(start.to_json(), r#"{"command":"start","offset":7}"#);
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..12).prop_map(String::from_iter)
}

fn encoding() -> impl Strategy<Value = Encoding> {
    use Encoding::{Ascii, Mcoded7, ZlibMcoded7};
    prop::sample::select(vec![Ascii, Mcoded7, ZlibMcoded7])
}

proptest! {
    #[test]
    fn b6_headers_round_trip_as_7bit(
        texts in prop::collection::vec(text(), 4),
        mutual_encoding in encoding(),
        numbers in any::<(u16, u32, u32, bool, bool)>(),
        command in 0usize..5,
    ) {
        let [a, b, media_type, extra] = <[String; 4]>::try_from(texts).unwrap();
        let (status, x, y, set_partial, paged) = numbers;
        // No known property starts like this.
        let extended = Extended::from_iter([
            (format!("x-{extra}"), extra.clone().into()),
            ("x".to_owned(), x.into()),
        ]);
        let request = PropertyRequestHeader {
            resource: a.clone(),
            res_id: b.clone(),
            mutual_encoding,
            media_type: media_type.clone(),
            set_partial,
            pagination: paged.then_some(Pagination { offset: x, limit: y.max(1) }),
            extended: extended.clone(),
        };
        let json = request.to_json();
        prop_assert!(json.is_ascii());
        prop_assert_eq!(PropertyRequestHeader::parse(json.as_bytes()), Ok(request));

        let reply = PropertyReplyHeader {
            status,
            message: a.clone(),
            mutual_encoding,
            cache_time: y,
            media_type: media_type.clone(),
            extended: extended.clone(),
        };
        let json = reply.to_json();
        prop_assert!(json.is_ascii());
        prop_assert_eq!(PropertyReplyHeader::parse(json.as_bytes()), Ok(reply));

        use SubscriptionCommand::{End, Full, Notify, Partial, Start};
        let subscription = PropertySubscriptionHeader {
            command: [Start, Partial, Full, Notify, End][command],
            subscribe_id: b,
            resource: a,
            res_id: extra,
            mutual_encoding,
            media_type,
            extended,
        };
        let json = subscription.to_json();
        prop_assert!(json.is_ascii());
        prop_assert_eq!(PropertySubscriptionHeader::parse(json.as_bytes()), Ok(subscription));
    }

    #[test]
    fn b6_random_headers_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = PropertyRequestHeader::parse(&bytes);
        let _ = PropertyReplyHeader::parse(&bytes);
        let _ = PropertySubscriptionHeader::parse(&bytes);
    }
}
