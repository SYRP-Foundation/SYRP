# syrp-a11y

## Purpose
Layer L3 accessibility (master plan §4.18 and §5.6), on both sides of the `accesskit` seam in
`syrp-peer-api`: elements described the way JUCE's `AccessibilityHandler` does, for
`syrp-ui`; the bridges a peer hands its trees to; and a headless reader for tests.

| Path | What |
|---|---|
| `src/role.rs`, `actions.rs`, `state.rs`; `tests/tables.rs` | `Role`, `Actions`, `State` and their AccessKit tables (B1) |
| `src/interfaces.rs`; `tests/interfaces.rs` | Value, text, table and cell traits (B2) |
| `src/element.rs` | `Element`, `ElementId` (B3) |

## Ledger rows
All are juce_gui_basics classes.

| JUCE | Syrp |
|---|---|
| AccessibilityHandler | `Element` |
| AccessibilityActions | `Actions`, `ActionKind` |
| AccessibleState | `State` |
| AccessibilityValueInterface | `ValueInterface` |
| AccessibilityTextValueInterface | `TextValue` |
| AccessibilityNumericValueInterface | `NumericValue` |
| AccessibilityRangedNumericValueInterface | `RangedValue`, `ValueRange` |
| AccessibilityTextInterface | `TextInterface` |
| AccessibilityTableInterface | `TableInterface` |
| AccessibilityCellInterface | `CellInterface` |

## Invariants
- The role, action and state tables are total.
- An `ElementId` is its `NodeId`. Ids from 2^63 are kept for the tree builder's own nodes.
- Text offsets are `char` counts. Bounds are logical and relative to the peer.

## Open questions
JUCE's documentation leaves these open. Each is Syrp's choice, pinned by a `_syrp_choice` test.
- Roles: ToggleButton is a check box, PopupMenu a menu, List a list box, ListItem its option,
  Column a column header, TableHeader a row group, SplashScreen a window, Ignored a generic
  container, Unspecified unknown.
- Two pairs share an AccessKit role, so they read back as the first: StaticText and Label,
  Window and SplashScreen.
- `Raise` (not in JUCE's documentation) is AccessKit's ScrollIntoView.

## Thread affinity
Everything is `!Send` where it holds callbacks or interfaces, and belongs to the message thread. Nothing is RT-safe.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-a11y`

## Known gaps
- Trees, action routing, the headless reader and the platform bridges (B3 to B7)
  follow in the next increments of WP-3.1-13.
- No disabled state: JUCE's documented `AccessibleState` has none.
