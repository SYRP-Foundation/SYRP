# syrp-a11y

## Purpose
Layer L3 accessibility (master plan §4.18 and §5.6), on both sides of the `accesskit` seam in
`syrp-peer-api`: elements described the way JUCE's `AccessibilityHandler` does, turned into
`TreeUpdate`s by `syrp-ui`; the bridges a peer hands those to; and a headless reader for tests.

| Path | What |
|---|---|
| `src/role.rs`, `actions.rs`, `state.rs`; `tests/tables.rs` | `Role`, `Actions`, `State` and their AccessKit tables (B1) |
| `src/interfaces.rs`, `text.rs`; `tests/interfaces.rs` | Value, text, table and cell traits; text runs (B2) |
| `src/element.rs`, `tree.rs`; `tests/tree.rs` | `Element`, `TreeBuilder`, announcements (B3) |
| `src/routing.rs`; `tests/routing.rs` | `TreeBuilder::handle` (B4) |
| `src/consumer.rs`; `tests/reader.rs` | `A11yTree`, `A11yNode` (B6) |
| `tests/random.rs` | Random trees: updates add up to a full rebuild (B7) |
| `src/error.rs`, `errors/access.toml` | `A11yError`: `SYRP-ACCESS-0050` onwards for the model |

## Ledger rows
All are juce_gui_basics classes.

| JUCE | Syrp |
|---|---|
| AccessibilityHandler | `Element`, `TreeBuilder` |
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
- An `ElementId` is its `NodeId`. Ids from 2^63 are the builder's own, for text runs and
  announcements, and are never used twice while one of them is in the tree.
- Applying every update in order gives the same tree as one full rebuild (proptest).
- The root is the last node of an update: accesskit_consumer 0.39 panics if a new root was
  below a node that comes after it.
- Bounds are logical; only the root's transform scales them to AccessKit's physical pixels.
- Text offsets are `char` counts. Protected text leaves the crate only as bullets.

## Open questions
JUCE's documentation leaves these open. Each is Syrp's choice, pinned by a `_syrp_choice` test
where it is visible in a tree.
- Roles: ToggleButton is a check box, PopupMenu a menu, List a list box, ListItem its option,
  Column a column header, TableHeader a row group, SplashScreen a window, Ignored a generic
  container, Unspecified unknown.
- Two pairs share an AccessKit role, so they read back as the first: StaticText and Label,
  Window and SplashScreen.
- `Raise` (not in JUCE's documentation) is AccessKit's ScrollIntoView.
- An ignored root stays, without a name. An ignored element's focus goes to its nearest
  ancestor in the tree. The deepest focused element wins.
- Label: title, else name, else description. Help follows the description.
- Text on a role that is not a text role is a value. A smooth value steps by 1/100 of its range.
- Medium announcements are polite; the last 4 stay in the tree.
- Click prefers Toggle on checkable elements. Expand and Collapse run ShowMenu.

## Thread affinity
The model is `!Send` and belongs to the message thread.
Nothing is RT-safe.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-a11y`. `PROPTEST_CASES=3000` with `--release` for more random trees.

## Known gaps
- No disabled state: JUCE's documented `AccessibleState` has none.
- The platform bridges (B5) follow in the last increment of WP-3.1-13. Elements come from
  components in Wave 3.2.
