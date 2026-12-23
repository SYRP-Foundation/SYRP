# syrp-state

## Purpose
The native state store (master plan §5.9, ADR 0003 D2), built on the design validated by the
WP-0.2-15 spike (`docs/design/0005-state-arena-spike.md`). A `Store` is one document: a slotmap
arena of nodes, each with a type `Identifier`, properties as a `Vec<(Identifier, Var)>` sorted by
identifier, and an ordered `Vec` of children. It is the data core behind JUCE's `ValueTree`
semantics; the JUCE-shaped `ValueTree` lives in `syrp-compat-state` (WP-1.9-01), never here.
`UndoManager` (WP-1.2-04) groups the store's reversible log records into undo transactions;
`syrp-compat-state` passes JUCE's `UndoManager*` arguments straight through to it.

## Ledger rows
juce_data_structures/UndoManager, juce_data_structures/UndoableAction (WP-1.2-04),
juce_data_structures/ValueTreeSynchroniser (WP-1.2-07), juce_core/PropertySet,
juce_data_structures/PropertiesFile and juce_data_structures/ApplicationProperties (WP-1.2-06).
`syrp-compat-state` owns the `juce_data_structures/ValueTree` rows; the bytes and XML text behind
their stream methods are `juce_compat` here (WP-1.2-08).

## Invariants
- `persist` (WP-1.2-13) walks trees iteratively and sorts properties by name on write.
  XML attributes read as strings. JSON uses breadth-first rows with consecutive child indices
  so tree depth does not consume the JSON nesting budget. Reads validate before installing
  detached nodes and append no log records. No JUCE ledger rows apply to native persistence.
- The binary layout (`binary.rs`) is documented in the `persist` rustdoc and pinned by
  `b3_layout_is_pinned`; any change to it needs a new format version. The reader accepts only
  bytes the writer can produce, so an accepted input always re-encodes to itself. Declared
  counts are checked against the remaining bytes and charged to `ReadLimits` before anything
  is reserved. Values nest at most `MAX_VALUE_DEPTH` (dropping a `Var` recurses).
- Stream errors are `StreamError`, which keeps `StateError` `Copy` and the `IoError` whole.
- A node's count = live `NodeRef`s + `Subscription`s + 1 if it has a parent + 1 per
  undelivered log record naming it (a child change names parent and child). At zero the slot is freed and each child loses its parent link and that count.
  Freeing is iterative (`Inner::free_stack`), never recursive.
- A parent freed while a child is held leaves the child parentless (Syrp choice, spike open
  question 6, pinned by `b3_freed_parent_leaves_held_child_parentless_syrp_choice`).
- Properties stay sorted by `Identifier` (interning order) with no duplicates; children keep
  insertion order; parent and child links agree; no cycles.
- Every fallible call returns a coded `StateError` (`errors/state.toml`, `SYRP-STATE-*`) and
  leaves the store unchanged. Setting a property to an `eq_same_type` value is a no-op.
- No `RefCell` borrow of the store is held while a `NodeRef` or listener is dropped, or while
  a listener runs. Every mutation logs under the borrow, releases it, then calls `flush`.
- A store with no subscriptions skips event building (`drain_unobserved`); with listeners the
  per-record snapshot reuses `Inner::scratch`. `set_property` with `i32`/`f64` values does not
  allocate after warm-up, with or without listeners (`tests/no_alloc.rs`).
- `deep_copy` logs nothing and copies iteratively; `is_equivalent` compares values with
  `Var`'s `==`.
- Delivery (`delivery.rs`): non-reentrant; listener mutations queue behind the current record.
  Targets are the node then ancestors at delivery time (`ParentChanged`: own listeners only),
  snapshotted per record. A drop guard unpins the current record and clears the flag on panic;
  later records keep their pins until the next mutation's `flush` delivers them. Records a
  `LogCursor` reads after delivery hold no pins, so their keys may be dead.
  Listener order is the spike's and is not yet parity-checked.
- The log keeps records until delivered and passed by every `LogCursor`. No-op sets and
  removing an absent property log nothing (Syrp choice, spike open questions 7 and 9).
- `NodeRef` equality is identity (same store `Rc`, same key). `NodeKey` holds no count and no
  store identity.
- No public fields (ADR 0003 D3). No compat layer here (ADR 0003 D1).
- No `as_view()` (ADR 0003 exception): nodes sit behind a `RefCell`, so a view would keep the
  store borrowed and block mutations and handle drops. Reads return owned values instead.
- `NodeKey` has no store identity; every API that takes one (`Store::upgrade`) says so.
- Undo (`undo.rs`): every logged mutation has a `*_with_undo` sibling taking `&mut
  UndoManager`; the plain method records nothing. The sibling sets `Inner::capture_from`, and
  `flush` copies that call's own records (never a listener's) into `Inner::captured`, counting
  their nodes, before any delivery. The manager holds those counts until a transaction is
  discarded (redo cleared, history dropped, manager dropped). A manager binds to one store
  (`SYRP-STATE-0007`). Undo and redo replay records through the plain mutations, so they are
  logged and notified but not recorded; `ParentChanged` is not replayed (the child records
  log their own). An undo whose records no longer apply stops at the error, part-done.
- Coalescing (Syrp rule): a `PropertyChanged` for the node and property of the record just
  before it in the same transaction merges into it (first old value, last new value). A
  transaction that cancels out is kept until the next one starts, then dropped.
- `UndoableAction`s (`action.rs`) interleave with records in a transaction; an action may
  absorb the next one (`coalesce_with`). Units: a record is 1 + payload bytes / 64, an action
  its `size_in_units`. History is trimmed, oldest first, when a transaction starts and on
  `set_max_number_of_stored_units`; at least `min_transactions` and the current one stay.
  Transaction items are dropped outside the store borrow (actions may own handles).
- `Store::is_performing_undo_redo` is set by a guard for the length of a replay, so listeners
  can tell replayed changes; a panicking listener cannot leave it set.
- Synchronisers (`sync.rs`): `Inner::push` encodes each message as the record is logged, while
  the tree is exactly as that change left it, and `flush` sends it when the record is delivered,
  after the listeners. So every mutation must finish its change to the tree before it calls
  `push`. Messages never depend on what listeners do later. The layout is documented in the
  `sync` rustdoc and pinned by `b2_every_kind_has_the_documented_layout`; any change to it needs
  a new version.
- A change that cannot be encoded stops its synchroniser until the next full sync, because the
  copy would no longer match later paths. A full sync drops the messages still pending.
- `apply_change` decodes and checks a whole message, then makes one mutation. It sets
  `Inner::mute` just before that mutation and `flush` clears it before any listener runs, so
  only the applied change itself is kept from the synchronisers of the same root (or, through
  `Synchroniser::apply_change`, from that one). A full sync is one `replace_contents` step.

- `PropertySet` (`property_set.rs`) stores strings only, in insertion order, behind one `RwLock`.
  Every change goes through `change`, which runs the callback after the lock is released. No
  method holds the locks of two sets at once, and no `Arc` or closure is dropped under a lock.
  Lookups ask each set of a fallback chain once, so a cycle ends. A write that changes nothing
  (the same text, an empty key) runs no callback (Syrp's choice).
- The XML layout of a property set is Syrp's, pinned by `b1_xml_layout_is_pinned`. The reader
  accepts only what `create_xml` writes; JUCE's settings files are in `juce_properties.rs`.
- `PropertiesFileOptions::default_file` never leaves the base folder, whatever the names are.
- `PropertiesFile` learns of changes through `PropertySet`'s crate-private hook, which runs before
  the user's callback, on any thread. The message-thread half (the subscription and the delay
  timer) sits in `AutoSave`; the rest is `Shared`, which the hook holds weakly.
- `Shared::file_access` is held for every load and save, and no user code runs under it. `reload`
  replaces the values with `replace_quietly`, because the hook could save and so lock it again.
- `needs_saving` is cleared before the values are copied for a save (or replaced by a reload) and
  set again on failure, so a change made meanwhile by another thread is never lost.
- The file layouts are documented on `PropertiesFile` and pinned by `b3_layouts_are_pinned`; the
  binary one shares `Reader` with `persist`. `decode` accepts only what `encode` writes, and tells
  the formats apart by their first bytes, not by the options.
- `juce_compat` (feature `juce-compat`, on in this crate's own tests through a dev-dependency on
  itself) holds JUCE's layouts. Every rule in it comes from output of JUCE 9.0.4 for the inputs in
  `parity/scenarios/state/formats/`, condensed in `tests/fixtures/`. Never edit a fixture to make a
  test pass, and never add a rule without a scenario step that shows it. It names no compat type,
  and `syrp-compat-state` may call it.
- `Node::added` numbers a node's properties in the order they were added, because JUCE writes them
  in that order. It is parallel to `props` and only `juce_compat` reads it: equality, native files,
  the log and sync messages must not depend on it.

## Thread affinity
`PropertySet` and `PropertiesFileOptions` are `Send + Sync` and need no token. `PropertiesFile` and
`ApplicationProperties` are `!Send` (they own loop timers), but the `Arc<PropertySet>` in a file may be used on any thread.
`Store`, `NodeRef` and `Properties` are `!Send` and `!Sync` (they hold `Rc<RefCell<_>>`).
Every mutation takes `&MessageThread`; reads do not need the token. `NodeKey` is `Copy + Send`
but only meaningful to its store. Nothing here is for the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-state
PROPTEST_CASES=3000 cargo test -p syrp-state --test invariants   # deeper invariant run
cargo bench -p syrp-state   # Callgrind instruction counts; skips without valgrind
```
`tests/no_alloc.rs` installs `syrp_rt::GuardedAllocator`, so it is its own test binary.

## Benchmarks
Instructions per operation from `cargo bench -p syrp-state` (Callgrind, release, x86-64 Linux,
2026-10-26), by property count. CI does not gate on these yet.

| Case | 4 | 16 | 64 |
|---|---:|---:|---:|
| `property` | 112 | 132 | 152 |
| `set_property` (`f64`), no listeners | 434 | 454 | 474 |
| `set_property` (`f64`), listener on node and parent | 902 | 922 | 942 |

## Known gaps
WP-1.2-08 (B1-B6) is complete. `juce_text.rs` writes XML because `syrp_var`'s writer lays text out
differently. No scenario shows where JUCE wraps a long tag that directly follows text. The settings readers accept XML names that start with a digit, as JUCE writes them
(`XmlDocument::allow_juce_names`, WP-1.1-18), but `to_xml` still refuses to write such a name, so
saving such a tree for JUCE needs the binary form. The next free
error code is `SYRP-STATE-0031`. CI's rustdoc run does not turn the feature on, so check its pages with
`RUSTDOCFLAGS="-D warnings" cargo doc -p syrp-state --no-deps --features juce-compat`.
WP-1.2-06 (B1-B6) is complete.
`PropertiesFile::new` takes the message loop as well as the options, because delayed saves and
change messages need one. The process lock does not merge changes: the last save wins.
Which defaults JUCE gives the options, and how it treats equal or empty keys, is not documented,
so those are Syrp's choices and not parity-checked.
WP-1.2-07 (B1-B5) is complete. Messages are read with the default `ReadLimits`, so a larger
subtree cannot be synchronised. Two sides that change the same tree at once can diverge; nothing
detects it until a path does not fit. The message format is Syrp's own: the JUCE documentation does not describe `ValueTreeSynchroniser`'s bytes, so Syrp
cannot exchange messages with a JUCE program. Finding a node's path costs a scan of the
children at each level.
WP-1.2-13 (B1-B6) is complete. Reading an object with n
properties takes O(n^2) time, because `DynamicObject` looks names up linearly (syrp-var).
WP-1.2-03 (B1-B8) and WP-1.2-04 (B1-B6) are complete. The CLI catalogue entry for the new
`errors/state.toml` domain needs a change request (the CLI crate is not owned here).
