// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: what goes into a key file comes out of it, and an edited block never passes for it.

use std::sync::LazyLock;

use proptest::prelude::*;
use syrp_crypto::RsaKey;
use syrp_sys::Time;
use syrp_unlock::key_generation::{generate_expiring_key_file_at, generate_key_file_at};
use syrp_unlock::{KeyFileDetails, UnlockError, decode_key_file};

/// Pairs shorter than, about as long as and longer than the details.
static KEYS: LazyLock<Vec<(RsaKey, RsaKey)>> = LazyLock::new(|| {
    [64, 129, 512, 1024]
        .map(|bits| RsaKey::create_key_pair(bits, &[12, 2, 26]))
        .into()
});

#[derive(Debug, Clone)]
struct Inputs {
    texts: [String; 4],
    created: Time,
    expiry: Option<Time>,
}

impl Inputs {
    fn key_file(&self, key: &RsaKey) -> String {
        let [app, email, user, machines] = &self.texts;
        match self.expiry {
            Some(expiry) => {
                generate_expiring_key_file_at(app, email, user, machines, expiry, key, self.created)
            }
            None => generate_key_file_at(app, email, user, machines, key, self.created),
        }
    }

    fn matches(&self, details: &KeyFileDetails) -> bool {
        let [app, email, user, machines] = &self.texts;
        (app, email, user, machines)
            == (
                &details.app_name().to_owned(),
                &details.user_email().to_owned(),
                &details.user_name().to_owned(),
                &details.machine_numbers().to_owned(),
            )
            && (self.created, self.expiry) == (details.created(), details.expiry())
    }
}

fn inputs() -> impl Strategy<Value = Inputs> {
    let text = || prop_oneof!["[ -~]{0,20}", "\\PC{0,20}", "[^\0]{0,20}"];
    let machines = prop::collection::vec("[0-9a-zA-Z]{1,12}", 0..5).prop_map(|m| m.join(","));
    let time = || any::<i64>().prop_map(Time::from_millis);
    let email = prop_oneof!["[a-z.]{1,12}@[a-z]{1,8}\\.com", "\\PC{1,8}@\\PC{1,8}"];
    (
        text(),
        email,
        text(),
        machines,
        time(),
        prop::option::of(time()),
    )
        .prop_map(|(app, email, user, machines, created, expiry)| Inputs {
            texts: [app, email, user, machines],
            created,
            expiry,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn b3_decoding_returns_the_inputs(inputs in inputs(), key in 0..4usize) {
        let (public, private) = &KEYS[key];
        let text = inputs.key_file(private);
        let details = decode_key_file(&text, public);
        prop_assert!(details.as_ref().is_ok_and(|d| inputs.matches(d)), "{details:?}");
    }

    #[test]
    fn b3_changing_a_character_of_the_block_is_noticed(
        inputs in inputs(),
        key in 0..4usize,
        at in any::<prop::sample::Index>(),
        new in prop_oneof!["[0-9a-f]", "\\PC"],
    ) {
        let (public, private) = &KEYS[key];
        let text = inputs.key_file(private);
        let block = text.rfind('#').unwrap() + 1;
        let digits: Vec<usize> = (block..text.len())
            .filter(|&i| text.as_bytes()[i].is_ascii_hexdigit())
            .collect();
        let i = digits[at.index(digits.len())];
        prop_assume!(!text[i..=i].eq_ignore_ascii_case(&new));
        let edited = format!("{}{new}{}", &text[..i], &text[i + 1..]);
        if let Ok(details) = decode_key_file(&edited, public) {
            prop_assert!(!inputs.matches(&details));
        }
    }

    #[test]
    fn b3_any_text_decodes_without_a_panic(text in "\\PC{0,60}", block in "[0-9a-f \r\n]{0,300}") {
        let (public, _) = &KEYS[1];
        prop_assert!(decode_key_file(&text, public).is_err());
        let with_block = format!("{text}#{block}");
        prop_assert!(decode_key_file(&with_block, public).is_err());
    }
}

#[test]
fn b3_a_cut_block_is_noticed() {
    let (public, private) = &KEYS[2];
    let text = generate_key_file_at("A", "e", "u", "1", private, Time::from_millis(1));
    let block = text.rfind('#').unwrap();
    for end in block + 1..text.trim_end().len() {
        let err = decode_key_file(&text[..end], public).unwrap_err();
        assert!(matches!(
            err,
            UnlockError::NoKeyBlock | UnlockError::WrongKeyOrEdited
        ));
    }
}
