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
| `src/bridge/`; `tests/bridge_*.rs` | `Bridge` for Windows, macOS, and Linux with the BSDs (B5) |
| `src/consumer.rs`; `tests/reader.rs` | `A11yTree`, `A11yNode` (B6) |
| `tests/random.rs` | Random trees: updates add up to a full rebuild (B7) |
| `src/error.rs`, `errors/access.toml` | `A11yError`: `SYRP-ACCESS-0001` for bridges, 0050 for the model |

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

## What a peer does with a bridge
1. Make it with the window: `new(handle, focused, sink)`; on Linux `new(sink)`. The sink only
   queues the `Event`: it may run on another thread, with the bridge locked.
2. Pass `Peer::update_accessibility` to `update` and focus changes to `set_focused`. Let go of
   the bridge, then `raise()` what they return: the system may query the window meanwhile.
3. Windows: answer `WM_GETOBJECT` with `get_object`, calling `into_lresult` once the bridge is
   let go; `None` goes to `DefWindowProcW`. macOS: answer the view's `accessibilityChildren`,
   `accessibilityFocusedUIElement` and `accessibilityHitTest:` with `children`, `focused` and
   `hit_test`. X11: `set_window_bounds` on moves.

## Invariants
- An `ElementId` is its `NodeId`. Ids from 2^63 are the builder's own, for text runs and
  announcements, and are never used twice while one of them is in the tree.
- Applying every update in order gives the same tree as one full rebuild (proptest).
- The root is the last node of an update: accesskit_consumer 0.39 panics if a new root was
  below a node that comes after it.
- Bounds are logical; only the root's transform scales them to AccessKit's physical pixels.
- Text offsets are `char` counts. Protected text leaves the crate only as bullets.
- A bridge drops updates until it is active and then until a full one: the adapters panic on
  a partial first tree.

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
The model is `!Send` and belongs to the message thread. So do the Windows and macOS bridges.
Nothing is RT-safe.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-a11y`. The Linux bridge test starts its own D-Bus session and
skips without `dbus-run-session` and `at-spi2-core`. `PROPTEST_CASES=3000` with `--release` for
more random trees. Lint the other platforms with `--target x86_64-pc-windows-msvc` and
`--target aarch64-apple-darwin`.

## Known gaps
- No disabled state: JUCE's documented `AccessibleState` has none.
- Real windows call the bridges from WP-3.1-10 to 3.1-12; elements come from components in
  Wave 3.2. Android, iOS and the web have no bridge yet.
- accesskit_windows panics if UI Automation refuses an event it raises.
