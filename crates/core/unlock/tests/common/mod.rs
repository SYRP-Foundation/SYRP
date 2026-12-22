// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Reads the scenario files and the recorded JUCE output.
#![allow(dead_code, reason = "each test file uses a part of this")]

use syrp_crypto::RsaKey;
use syrp_sys::Time;
use syrp_unlock::key_generation::{generate_expiring_key_file_at, generate_key_file_at};
use syrp_var::{Identifier, Var, json};

/// One JSON object: a scenario step or a recorded result.
pub struct Step(Var);

impl Step {
    pub fn parse(text: &str) -> Self {
        Self(json::parse(text).expect("JSON"))
    }

    pub fn has(&self, name: &str) -> bool {
        let object = self.0.as_object().expect("object");
        object.has_property(Identifier::new(name))
    }

    pub fn get(&self, name: &str) -> Var {
        assert!(self.has(name), "no {name}");
        let object = self.0.as_object().expect("object");
        object.get_property(Identifier::new(name))
    }

    pub fn text(&self, name: &str) -> String {
        self.get(name).as_str().expect("text").to_owned()
    }

    pub fn list(&self, name: &str) -> Vec<Step> {
        let list = self.get(name);
        let items = list.as_array().expect("array").iter();
        items.map(|v| Step(v.clone())).collect()
    }

    pub fn texts(&self, name: &str) -> Vec<String> {
        let list = self.get(name);
        let items = list.as_array().expect("array").iter();
        items
            .map(|v| v.as_str().expect("text").to_owned())
            .collect()
    }

    pub fn expiry(&self) -> Option<Time> {
        self.has("expiry_ms")
            .then(|| Time::from_millis(self.get("expiry_ms").as_i64()))
    }

    /// Runs a `generate` step with Syrp's generator.
    pub fn generate(&self, now: Time) -> String {
        let [app, email, user, machines, key] = [
            "app_name",
            "user_email",
            "user_name",
            "machine_numbers",
            "private_key",
        ]
        .map(|name| self.text(name));
        let key = RsaKey::from_string(&key).unwrap_or_default();
        match self.expiry() {
            Some(expiry) => {
                generate_expiring_key_file_at(&app, &email, &user, &machines, expiry, &key, now)
            }
            None => generate_key_file_at(&app, &email, &user, &machines, &key, now),
        }
    }

    /// The public half of a `generate` step's key: every pair here has the exponent 65537.
    pub fn public_key(&self) -> RsaKey {
        let private = self.text("private_key");
        let (_, modulus) = private.split_once(',').expect("a key");
        RsaKey::from_string(&format!("10001,{modulus}")).unwrap_or_default()
    }
}

/// The steps of `generate.json`, each with the text JUCE 9.0.4 generated for it.
pub fn observed() -> Vec<(Step, String)> {
    let steps = Step::parse(include_str!(
        "../../../../../parity/scenarios/unlock/key_file/generate.json"
    ))
    .list("steps");
    let results = include_str!("../data/juce_9_0_4_generated.jsonl");
    let results: Vec<Step> = results.lines().map(Step::parse).collect();
    assert_eq!(steps.len(), results.len());
    let pairs = steps.into_iter().zip(results);
    pairs
        .map(|(step, result)| {
            assert_eq!(step.text("name"), result.text("name"));
            let text = result.text("text");
            (step, text)
        })
        .collect()
}
