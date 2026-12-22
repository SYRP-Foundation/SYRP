# syrp-a11y

## Purpose
Layer L3 accessibility (master plan §4.18 and §5.6), on both sides of the `accesskit` seam in
`syrp-peer-api`: elements described the way JUCE's `AccessibilityHandler` does, for
`syrp-ui`; the bridges a peer hands its trees to; and a headless reader for tests.

| Path | What |
|---|---|
| `src/role.rs`, `actions.rs`, `state.rs`; `tests/tables.rs` | `Role`, `Actions`, `State` and their AccessKit tables (B1) |

## Ledger rows
juce_gui_basics/AccessibilityActions (`Actions`, `ActionKind`),
juce_gui_basics/AccessibleState (`State`).

## Invariants
- The role, action and state tables are total.

## Open questions
JUCE's documentation leaves these open. Each is Syrp's choice, pinned by a `_syrp_choice` test.
- Roles: ToggleButton is a check box, PopupMenu a menu, List a list box, ListItem its option,
  Column a column header, TableHeader a row group, SplashScreen a window, Ignored a generic
  container, Unspecified unknown.
- `Raise` (not in JUCE's documentation) is AccessKit's ScrollIntoView.

## Thread affinity
`Actions` is `!Send` and belongs to the message thread. Nothing is RT-safe.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-a11y`

## Known gaps
- Elements, trees, action routing, the headless reader and the platform bridges (B2 to B7)
  follow in the next increments of WP-3.1-13.
- No disabled state: JUCE's documented `AccessibleState` has none.
