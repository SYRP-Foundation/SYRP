// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2 and B4: decoding and unlocking agree with what JUCE 9.0.4 was observed to do with the
//! same texts (SYRP issue 275), apart from the listed divergences.

mod common;

use common::Step;
use syrp_crypto::RsaKey;
use syrp_sys::Time;
use syrp_unlock::{KeyFileDetails, UnlockError, decode_key_file};

const APPLY: &str = include_str!("../../../../parity/scenarios/unlock/key_file/apply.json");
const CRAFTED: &str = include_str!("../../../../parity/scenarios/unlock/key_file/crafted.json");
const SYRP: &str = include_str!("../../../../parity/scenarios/unlock/key_file/syrp_files.json");

/// The steps of each file for which JUCE's `applyKeyFile` failed.
const REFUSED: [&str; 57] = [
    // apply.json
    "id_partial",
    "id_no_match",
    "ids_none",
    "id_empty",
    "wrong_product",
    "product_case",
    "wrong_key",
    "invalid_key",
    "future_expiry_no_match",
    "zero_expiry",
    "separator_cc",
    "separator_dd",
    "empty_file_numbers",
    "empty_file_numbers_empty_id",
    "text_wrapped",
    "text_wrapped_hex",
    "text_hash_after",
    "text_hash_removed",
    "text_one_digit_changed",
    "text_empty",
    "text_not_a_key",
    "text_hex_only",
    // crafted.json
    "no_user",
    "empty_user",
    "no_email",
    "empty_email",
    "no_mach",
    "empty_mach",
    "expiring_mach_without_expiry",
    "expiry_not_hex",
    "expiry_negative",
    "numbers_space_2",
    "numbers_space_3",
    "numbers_dash_0",
    "numbers_dash_1",
    "numbers_dash_3",
    "numbers_punctuation_first_0",
    "numbers_punctuation_first_2",
    "numbers_underscore_0",
    "numbers_underscore_2",
    "numbers_dot_0",
    "numbers_dot_2",
    "numbers_tab_0",
    "numbers_tab_1",
    "numbers_line_break_0",
    "numbers_line_break_1",
    "numbers_pipe_0",
    "numbers_pipe_1",
    "numbers_pipe_2",
    "numbers_accent_0",
    "numbers_accent_2",
    "numbers_quoted_0",
    "numbers_quoted_1",
    "local_id_0",
    "local_id_1",
    "local_id_2",
    "local_id_3",
];

/// Steps where Syrp differs on purpose, with what it does.
const DIVERGES: [(&str, &str); 14] = [
    // JUCE leaves the check of the expiry to the application.
    ("past_expiry", "no"),
    ("syrp_expired_2001", "no"),
    // JUCE needs a user name and an e-mail address.
    ("empty_user", "yes"),
    ("empty_email", "yes"),
    // Blocks that neither generator writes.
    ("other_tag", "SYRP-UNLOCK-0003"),
    ("no_app", "SYRP-UNLOCK-0004 app"),
    ("no_date", "SYRP-UNLOCK-0004 date"),
    ("empty_date", "SYRP-UNLOCK-0004 date"),
    ("date_not_hex", "SYRP-UNLOCK-0004 date"),
    ("expiry_without_expiring_mach", "SYRP-UNLOCK-0004 mach"),
    ("both_mach", "SYRP-UNLOCK-0004 mach"),
    ("letter_in_block", "SYRP-UNLOCK-0001"),
    ("dash_in_block", "SYRP-UNLOCK-0001"),
    ("letter_after_block", "SYRP-UNLOCK-0001"),
];

/// The text a step applies: its own, or an edited one of JUCE's.
fn text_of(step: &Step, generated: &[(Step, String)]) -> String {
    if step.has("text") {
        return step.text("text");
    }
    let from = step.text("from");
    let source = generated.iter().find(|(s, _)| s.text("name") == from);
    let mut text = source.expect("the generate step").1.clone();
    if step.has("edits") {
        for edit in step.list("edits") {
            text = if edit.has("wrap") {
                let wrap = edit.texts("wrap");
                format!("{}{text}{}", wrap[0], wrap[1])
            } else {
                let replace = edit.texts("replace");
                text.replace(&replace[0], &replace[1])
            };
        }
    }
    text
}

fn decode(step: &Step, generated: &[(Step, String)]) -> Result<KeyFileDetails, UnlockError> {
    let key = RsaKey::from_string(&step.text("public_key")).unwrap_or_default();
    decode_key_file(&text_of(step, generated), &key)
}

/// What Syrp does with a step: `yes`, `no`, or the error's code and detail.
fn outcome(step: &Step, generated: &[(Step, String)]) -> String {
    use syrp_error::Diagnostic;
    let now = Time::from_millis(1_797_941_408_102); // when the JUCE runs were recorded
    match decode(step, generated) {
        Ok(details) => {
            let product = details.app_name() == step.text("product_id");
            let unlocks = product && details.unlocks(&step.texts("machine_ids"), now);
            if unlocks { "yes" } else { "no" }.to_owned()
        }
        Err(err @ UnlockError::BadDetail { name, .. }) => format!("{} {name}", err.code()),
        Err(err) => err.code().to_string(),
    }
}

#[test]
fn b4_unlocking_agrees_with_juce_apart_from_the_listed_divergences() {
    let generated = common::observed();
    let mut seen = 0;
    for file in [APPLY, CRAFTED, SYRP] {
        for step in Step::parse(file).list("steps") {
            if step.text("op") != "apply" {
                continue;
            }
            seen += 1;
            let name = step.text("name");
            let refused = REFUSED.contains(&name.as_str())
                || ["syrp_no_match", "syrp_wrong_product"].contains(&name.as_str());
            let ours = outcome(&step, &generated);
            match DIVERGES.iter().find(|(n, _)| *n == name) {
                Some((_, expected)) => assert_eq!(ours, *expected, "{name}"),
                None => assert_eq!(ours == "yes", !refused, "{name}: {ours}"),
            }
        }
    }
    assert_eq!(seen, 45 + 66 + 10);
}

#[test]
fn b2_wrong_key_edited_text_and_malformed_blocks_have_their_own_codes() {
    let generated = common::observed();
    let steps: Vec<Step> = [APPLY, CRAFTED]
        .iter()
        .flat_map(|f| Step::parse(f).list("steps"))
        .collect();
    for (name, expected) in [
        ("wrong_key", UnlockError::WrongKeyOrEdited),
        ("invalid_key", UnlockError::InvalidKey),
        ("text_one_digit_changed", UnlockError::WrongKeyOrEdited),
        ("text_hash_removed", UnlockError::NoKeyBlock),
        ("text_empty", UnlockError::NoKeyBlock),
        ("text_not_a_key", UnlockError::NoKeyBlock),
        ("text_hex_only", UnlockError::WrongKeyOrEdited),
    ] {
        let step = steps.iter().find(|s| s.text("name") == name).unwrap();
        assert_eq!(decode(step, &generated), Err(expected), "{name}");
    }
    for (name, detail) in [
        ("no_user", "user"),
        ("no_email", "email"),
        ("no_mach", "mach"),
        ("expiring_mach_without_expiry", "expiryTime"),
        ("expiry_not_hex", "expiryTime"),
    ] {
        let step = steps.iter().find(|s| s.text("name") == name).unwrap();
        let err = decode(step, &generated).unwrap_err();
        assert!(
            matches!(err, UnlockError::BadDetail { name, .. } if name == detail),
            "{name}: {err}"
        );
    }
}

#[test]
fn b4_scenarios_hold_inputs_only_and_name_the_ledger_row() {
    let generate = include_str!("../../../../parity/scenarios/unlock/key_file/generate.json");
    for file in [generate, APPLY, CRAFTED, SYRP] {
        assert!(!file.contains("\"expect"));
        let scenario = Step::parse(file);
        assert_eq!(scenario.text("juce_tag"), "9.0.4");
        assert_eq!(
            scenario.texts("ledger_rows"),
            ["juce_product_unlocking/KeyGeneration"]
        );
    }
}
