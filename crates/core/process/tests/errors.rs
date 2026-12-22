// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: the `SYRP-PROCESS-*` domain.

#[test]
fn b5_catalogue_and_code_list_agree() {
    let codes = |text: &str| {
        let mut found: Vec<String> = text
            .split("SYRP-PROCESS-")
            .skip(1)
            .map(|rest| rest.chars().take_while(char::is_ascii_digit).collect())
            .filter(|digits: &String| digits.len() == 4)
            .collect();
        found.sort();
        found.dedup();
        found
    };
    let catalogue = codes(include_str!("../../../../errors/process.toml"));
    assert!(!catalogue.is_empty());
    assert_eq!(catalogue, codes(include_str!("../src/error.rs")));
}
