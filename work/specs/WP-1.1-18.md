# WP-1.1-18: syrp-var: XML names that start with a digit

## Purpose
A follow-up found by WP-1.2-08: JUCE writes and reads XML whose element or attribute names start with a digit (for example a `ValueTree` property named `1stTrack` saved as XML), but `syrp-var`'s `XmlDocument` rejects such names because they are not valid XML names, so JUCE sessions and settings files saved as XML with such names do not open in Syrp. The binary forms are not affected. This WP adds a lenient mode, scoped so strict parsing stays the default. Model: mechanical (Sonnet). Delivery: 1 PR, at most 1,200 changed lines.

## Behaviour
- B1. Lenient names: `XmlDocument` gets an option (for example `XmlParseOptions::allow_juce_names`, default off) under which element and attribute names may start with an ASCII digit or contain characters JUCE's documentation allows that XML does not; other rules (well-formedness, matching tags, entity handling) are unchanged. A name that is invalid even under the lenient rule is still `SYRP-VAR-0004`. Tests: a document with `<1stTrack 2nd="x"/>` fails by default and parses with the option.
- B2. Writing: `XmlElement` can be built with such a name only through a constructor that says so (for example `XmlElement::new_lenient`), and writes it unchanged, so a file read leniently round-trips byte for byte. `is_valid_xml_name` keeps its strict meaning; add `is_valid_juce_xml_name` for the lenient rule.
- B3. JUCE state: the `syrp-state` `juce-compat` readers from WP-1.2-08 that parse JUCE XML (sessions and settings files) use the lenient option, and a test opens a settings file and a `ValueTree` XML with a digit-first property name. The package owns `crates/core/state/src/` for this; touch only the call sites that create the parser.
- B4. Docs: update `crates/core/var/AGENTS.md` and the migration page for XML with the lenient rule and when to use it.

## Not in this WP
Other JUCE XML leniencies (unless the same tests show them), and changing the strict default.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b1_digit_first_name_parses_when_lenient`.
- Run `cargo syrp wp show WP-1.1-18` first and `cargo syrp wp check WP-1.1-18` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`.
