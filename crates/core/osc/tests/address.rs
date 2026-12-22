// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: addresses and patterns.

use proptest::prelude::*;
use syrp_osc::{OscAddress, OscAddressPattern, OscError};

fn matches(pattern: &str, address: &str) -> bool {
    OscAddressPattern::new(pattern)
        .expect(pattern)
        .matches(&OscAddress::new(address).expect(address))
}

#[test]
fn b1_addresses_follow_the_character_rules() {
    for good in ["/", "/a", "/a/b.c-d_e!", "/1/~", "/a//b", "/a/"] {
        assert!(OscAddress::new(good).is_ok(), "{good}");
        assert!(OscAddressPattern::new(good).is_ok(), "{good}");
    }
    for bad in ["", "a", "/a b", "/a#", "/é", "/a\n"] {
        assert!(matches!(
            OscAddress::new(bad),
            Err(OscError::InvalidAddress { .. })
        ));
        assert!(matches!(
            OscAddressPattern::new(bad),
            Err(OscError::InvalidPattern { .. })
        ));
    }
    for wild in ["/a*", "/a,", "/?", "/[a]", "/{a}", "/a]", "/a}"] {
        assert!(OscAddress::new(wild).is_err(), "{wild}");
    }
}

#[test]
fn b1_patterns_reject_malformed_sets_and_groups() {
    for bad in [
        "/a,b", "/[a", "/a]", "/{a", "/a}", "/[]", "/[!]", "/[z-a]", "/[a/b]", "/{a/b}", "/[a*]",
        "/{a{b}}", "/{[a]}", "/[{]",
    ] {
        assert!(OscAddressPattern::new(bad).is_err(), "{bad}");
    }
}

#[test]
fn b1_wildcards_match_one_part_as_osc_1_0_defines() {
    let table: &[(&str, &str, bool)] = &[
        ("/oscillator/4/frequency", "/oscillator/4/frequency", true),
        ("/oscillator/?/frequency", "/oscillator/4/frequency", true),
        ("/oscillator/?/frequency", "/oscillator/42/frequency", false),
        ("/oscillator/*", "/oscillator/4", true),
        ("/oscillator/*", "/oscillator/4/frequency", false),
        ("/*/*/frequency", "/oscillator/4/frequency", true),
        ("/a*c", "/ac", true),
        ("/a*c", "/abbbc", true),
        ("/a*c", "/abbbd", false),
        ("/*a*b*", "/xaxbx", true),
        ("/[abc]", "/b", true),
        ("/[abc]", "/d", false),
        ("/[abc]", "/ab", false),
        ("/[a-c1-3]", "/2", true),
        ("/[!a-c]", "/d", true),
        ("/[!a-c]", "/b", false),
        ("/[a-]", "/-", true),
        ("/[-a]", "/-", true),
        ("/[a!]", "/!", true),
        ("/{foo,bar}", "/bar", true),
        ("/{foo,bar}", "/baz", false),
        ("/x{,y}z", "/xz", true),
        ("/x{,y}z", "/xyz", true),
        ("/{a,ab}c", "/abc", true),
        ("/a/b", "/a", false),
        ("/a", "/a/b", false),
        ("/", "/", true),
        ("/a/", "/a", true),
    ];
    for &(pattern, address, expected) in table {
        assert_eq!(
            matches(pattern, address),
            expected,
            "{pattern} vs {address}"
        );
    }
}

#[test]
fn b1_many_stars_do_not_backtrack_exponentially() {
    let address = format!("/{}", "a".repeat(2_000));
    assert!(!matches(&format!("/{}b", "*a".repeat(200)), &address));
}

#[test]
fn b1_display_equality_and_wildcard_query() {
    let pattern: OscAddressPattern = "/a/{b,c}/".parse().unwrap();
    assert_eq!(pattern.to_string(), "/a/{b,c}");
    assert!(pattern.contains_wildcards());
    let address: OscAddress = "/a/b".parse().unwrap();
    let plain = OscAddressPattern::from(address.clone());
    assert!(!plain.contains_wildcards());
    assert_eq!(plain.to_string(), address.to_string());
    assert_ne!(plain, pattern);
}

proptest! {
    #[test]
    fn b1_a_pattern_without_wildcards_matches_exactly_the_equal_address(
        a in "/[a-c.!-]{0,4}(/[a-c]{0,3}){0,2}",
        b in "/[a-c.!-]{0,4}(/[a-c]{0,3}){0,2}",
    ) {
        let (a, b) = (OscAddress::new(&a).unwrap(), OscAddress::new(&b).unwrap());
        let pattern = OscAddressPattern::from(a.clone());
        prop_assert!(pattern.matches(&a));
        prop_assert_eq!(pattern.matches(&b), a == b);
    }

    #[test]
    fn b1_arbitrary_text_never_panics(p in "/[\\[\\]{},!a-c*?/-]{0,12}", a in "/[a-c/]{0,8}") {
        if let (Ok(p), Ok(a)) = (OscAddressPattern::new(&p), OscAddress::new(&a)) {
            let _ = p.matches(&a);
        }
    }
}
