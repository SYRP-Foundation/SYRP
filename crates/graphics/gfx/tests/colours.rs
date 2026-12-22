//! B3: the named colours.

use syrp_gfx::colours;
use syrp_gfx_api::Colour;

#[test]
fn b3_every_name_resolves_and_round_trips() {
    assert_eq!(colours::ALL.len(), 143);
    for (name, c) in colours::ALL {
        assert_eq!(colours::find_by_name(name), Some(c), "{name}");
        assert_eq!(
            colours::find_by_name(&name.to_uppercase()),
            Some(c),
            "{name}"
        );
        assert_eq!(Colour::from_argb(c.argb()), c, "{name}");
    }
    assert_eq!(colours::find_by_name("not a name"), None);
}

#[test]
fn b3_names_are_unique_ignoring_case() {
    let mut names: Vec<String> = colours::ALL
        .iter()
        .map(|(n, _)| n.to_ascii_lowercase())
        .collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), colours::ALL.len());
}

#[test]
fn b3_transparent_names_syrp_choice() {
    assert_eq!(colours::TRANSPARENT_BLACK.argb(), 0x0000_0000);
    assert_eq!(colours::TRANSPARENT_WHITE.argb(), 0x00ff_ffff);
}

#[test]
fn b3_every_other_name_is_opaque_and_spot_values() {
    for (name, c) in colours::ALL {
        if !name.starts_with("transparent") {
            assert_eq!(c.to_rgba()[3], 255, "{name}");
        }
    }
    assert_eq!(colours::GREY.argb(), 0xff80_8080);
    assert_eq!(colours::GREEN.argb(), 0xff00_8000);
    assert_eq!(colours::LIME.argb(), 0xff00_ff00);
    assert_eq!(colours::REBECCAPURPLE.argb(), 0xff66_3399);
}

#[test]
fn b3_golden_named_colours_match() {
    let golden = include_str!("golden/named_colours.json");
    let body = golden.trim().trim_start_matches('{').trim_end_matches('}');
    let mut seen = 0;
    for entry in body.split(", ") {
        let (name, hex) = entry.split_once("\": \"").unwrap();
        let name = name.trim_start_matches('"');
        let want = u32::from_str_radix(hex.trim_end_matches('"'), 16).unwrap();
        assert_eq!(colours::find_by_name(name).unwrap().argb(), want, "{name}");
        seen += 1;
    }
    assert_eq!(seen, colours::ALL.len());
}

#[test]
fn b3_parity_scenario_lists_every_name() {
    let scenario = include_str!("../../../../parity/scenarios/gfx/colours/named_colours.json");
    for (name, _) in colours::ALL {
        assert!(scenario.contains(&format!("\"{name}\"")), "{name}");
    }
}
