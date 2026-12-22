// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: the driver list, buffer sizes and rates.

use crate::caps::{CANDIDATE_RATES, MAX_FRAMES, buffer_sizes};
use crate::catalog::list_drivers;
use crate::driver::BufferLimits;

const CLSID: &str = "{01234567-89AB-CDEF-0123-456789ABCDEF}";

fn sizes(min: i32, max: i32, preferred: i32, granularity: i32) -> Option<(Vec<u32>, u32)> {
    buffer_sizes(BufferLimits {
        min,
        max,
        preferred,
        granularity,
    })
}

#[test]
fn b2_a_device_id_is_the_class_id_and_its_name_the_registry_name() {
    let entry = |name: &str, clsid: &str| (name.to_owned(), clsid.to_owned());
    let list = list_drivers(vec![
        entry("Zed", "{ffffffff-89ab-cdef-0123-456789abcdef}"),
        entry("Box", &CLSID.to_lowercase()),
        entry("Box again", CLSID),
        entry("No braces", "01234567-89AB-CDEF-0123-456789ABCDEF"),
        entry("Short", "{01234567-89AB-CDEF-0123-456789ABCDE}"),
        entry("Not hex", "{0123456G-89AB-CDEF-0123-456789ABCDEF}"),
        entry("Long", "{01234567-89AB-CDEF-0123-456789ABCDEF-01}"),
        entry("Empty", ""),
    ]);
    let list: Vec<_> = list.iter().map(|d| (d.name(), d.id().as_str())).collect();
    assert_eq!(
        list,
        [
            ("Box", CLSID),
            ("Zed", "{FFFFFFFF-89AB-CDEF-0123-456789ABCDEF}")
        ]
    );
}

#[test]
fn b2_a_positive_granularity_steps_from_the_minimum() {
    assert_eq!(sizes(64, 160, 96, 32), Some((vec![64, 96, 128, 160], 96)));
    // The last step stops short of a maximum that is off the grid.
    assert_eq!(sizes(64, 100, 64, 32), Some((vec![64, 96], 64)));
}

#[test]
fn b2_a_granularity_of_minus_one_doubles_the_minimum() {
    let expected = vec![64, 128, 256, 512, 1024];
    assert_eq!(sizes(64, 1024, 256, -1), Some((expected, 256)));
    assert_eq!(sizes(48, 200, 96, -1), Some((vec![48, 96, 192], 96)));
}

#[test]
fn b2_a_granularity_of_zero_lists_the_ends_and_the_preferred_size() {
    assert_eq!(sizes(256, 256, 256, 0), Some((vec![256], 256)));
    assert_eq!(sizes(64, 512, 128, 0), Some((vec![64, 128, 512], 128)));
}

#[test]
fn b2_the_preferred_size_is_listed_when_it_is_off_the_grid() {
    assert_eq!(
        sizes(64, 256, 100, -1),
        Some((vec![64, 100, 128, 256], 100))
    );
    // One outside the range is no size at all; the minimum stands in.
    assert_eq!(sizes(64, 256, 512, -1), Some((vec![64, 128, 256], 64)));
}

#[test]
fn b2_the_largest_buffer_size_is_capped_syrp_choice() {
    let (list, _) = sizes(1, i32::MAX, 512, 1).unwrap();
    assert_eq!(list.last(), Some(&MAX_FRAMES));
    let (list, _) = sizes(1, i32::MAX, 512, -1).unwrap();
    assert_eq!(list.last(), Some(&65_536));
}

#[test]
fn b2_candidate_rates_syrp_choice() {
    let expected = [
        8e3, 11_025.0, 16e3, 22_050.0, 32e3, 44_100.0, 48e3, 88_200.0, 96e3, 176_400.0, 192e3,
        352_800.0, 384e3, 705_600.0, 768e3,
    ];
    assert_eq!(CANDIDATE_RATES, expected);
}

#[test]
fn b2_impossible_buffer_limits_are_an_error() {
    assert_eq!(sizes(0, 256, 64, -1), None);
    assert_eq!(sizes(-64, 256, 64, -1), None);
    assert_eq!(sizes(256, 64, 64, 1), None);
}
