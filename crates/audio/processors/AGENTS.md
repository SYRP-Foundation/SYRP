# syrp-processors

## Purpose
Layer L3 processor runtime (master plan §5.4 and §5.8, ADR 0003): the host side of the frozen
`syrp-plugin-api` contract, in the role of JUCE's `AudioProcessor` and its parameter classes.
Plugin wrappers, `ParamTree`, `ProcessorGraph` and hosted plugins drive processors through it.

| Path | What |
|---|---|
| `src/runtime.rs`; `tests/runtime.rs` | `ProcessorRuntime`: ownership, lifecycle, parameter access (B1) |
| `src/layout.rs`; `tests/layout.rs` | Bus layout negotiation, `BusRef` queries (B2) |
| `src/process.rs`; `tests/process.rs` | `process_f32`, `process_f64`, `EventIo` (B3) |
| `src/bypass.rs`; `tests/bypass.rs` | `BypassSwitch`, the bypass delay line (B4) |
| `src/smoothing.rs`; `tests/smoothing.rs` | `ParamSmoothers` (B6) |
| `src/params.rs`; `tests/params.rs` | `FloatParam`, `IntParam`, `BoolParam`, `ChoiceParam`, their handles, `ParamGroups` (B5) |
| `src/state.rs`; `tests/state.rs` | `save_state`, `load_state`, `with_state` (B7) |
| `src/notify.rs`; `tests/notify.rs` | `ProcessorNotifier`, `ProcessorListener`, `DetailsChange` (B8) |
| `src/graph/model.rs`; `tests/graph_model.rs` | `ProcessorGraph`: nodes and connections (WP-2.3-04 B1) |
| `src/graph/io.rs`; `tests/graph_io.rs` | `IoNode`, the graph's layout, `GraphProcessor` (WP-2.3-04 B2) |
| `src/graph/plan.rs`; `tests/graph_plan.rs`, `tests/golden/graph/` | `RenderPlan`: order, slots, delays (WP-2.3-04 B3, B4) |
| `src/graph/compile.rs`; `tests/graph_compile.rs` | The compile worker, `CompileTicket`, plan handover (WP-2.3-04 B3) |
| `src/graph/render.rs`, `work.rs`, `delay.rs`; `tests/graph_render.rs` | Rendering, sleep, delay lines (WP-2.3-04 B4, B5, B6) |
| `src/graph/state.rs`; `tests/graph_state.rs`, `tests/golden/graph/state.hex` | `NodeFactory`, saving and loading (WP-2.3-04 B7) |
| `src/graph/listen.rs`; `tests/graph_random.rs` | `GraphListener` (WP-2.3-04 B7); random edits, and random graphs against a reference (B8), within 1e-6 of the peak where that is above 1 |
| `src/param_tree/mod.rs`; `tests/param_tree.rs` | `ParamTree`, `ParamRef`, gestures (WP-2.3-03 B1 to B3) |
| `src/param_tree/state.rs`; `tests/param_tree_state.rs` | `state`, `replace_state`, `BoundState` (WP-2.3-03 B4) |
| `src/param_tree/layout.rs` | `ParamTreeLayout`, `ParamTreeGroup` (WP-2.3-03 B1) |
| `src/param_tree/mirror.rs` | The exchange of one value between atomic and store, with its loom models (WP-2.3-03 B2) |
| `src/attach.rs`; `tests/param_attach.rs` | `ParamAttachment` (WP-2.3-03 B5); the tree as a `syrp-compat-state` `ValueTree` (B6) |
| `benches/graph.rs` | Compile and block times of a 200-node graph (WP-2.3-04 B8) |
| `src/error.rs`, `errors/processor.toml` | `ProcessorError`, `SYRP-PROCESSOR-0001` onwards; `GraphError` from 0100; `ParamTreeError` from 0200 |

## Ledger rows
All are juce_audio_processors_headless classes, except AudioProcessorValueTreeState and
ParameterAttachment, which are in juce_audio_processors.

| JUCE | Syrp |
|---|---|
| AudioProcessor | `ProcessorRuntime` around a `syrp_plugin_api::Processor` |
| AudioProcessorListener | `ProcessorListener`, `ProcessorNotifier` |
| AudioProcessorParameter, AudioProcessorParameterWithID, RangedAudioParameter | `ParamSpec`, `ParamHandles`; `Param<K>` builds them |
| AudioProcessorParameterWithIDAttributes, RangedAudioParameterAttributes | the `with_*` methods of `Param<K>` |
| AudioParameterFloat, -Int, -Bool, -Choice and their Attributes | `FloatParam`, `IntParam`, `BoolParam`, `ChoiceParam` and `FloatHandle` etc. |
| AudioProcessorParameterGroup | `ParamGroups`, `ParamGroup` |
| AudioProcessorGraph, its Node, Connection and NodeAndChannel | `ProcessorGraph`, `GraphNode`, `Connection`, `NodeChannel` |
| AudioProcessorGraph::AudioGraphIOProcessor | `IoNode`, `IoKind` |
| AudioProcessorValueTreeState and its ParameterLayout | `ParamTree`, `ParamTreeLayout` |
| ParameterAttachment | `ParamAttachment` |

## Invariants
- `register_params` runs once, in the constructor. `ParamLayout` and `Params` never change
  afterwards, so `ParamHandles` stay valid for the life of the runtime.
- States: released, prepared. A failed `prepare` always ends released. `release` calls the
  processor's `reset` once, and does nothing when already released.
- `layout()` is the last accepted layout (proptest) and cannot change while prepared.
- Negotiation asks the processor at most twice per request, so a processor that keeps
  proposing cannot hang the host.
- `process_*` check everything that can fail first, so a refused block is untouched. After
  that, each sub-block stores its changes in `Params`, limited to the range, and then runs the
  processor inside `syrp_rt::no_alloc` with denormals flushed.
- Processors never see a block above the prepared size, nor channels beyond the layout.
- The bypass delay line is fed on every block, bypassed or not, so bypass can start on any
  block without a shift in time. It has no memory when the latency is 0 or the processor has a
  bypass parameter. A latency that grows after `prepare` is limited to the prepared one.
- With a bypass parameter that parameter is the only bypass state, and `process_bypassed` is
  never called.
- `ParamSmoothers` belongs to the processor, not the runtime. A ramp takes its declared time to
  the nearest sample; the first `update` after `prepare` jumps.
- Typed parameters are builders over `ParamSpec`; a `ParamHandle<K>` holds only the index.
  Int, bool and choice values survive normalising exactly (proptests); integer bounds beyond
  2^24 are refused because `Params` stores `f32`.
- `load_state` checks the whole blob and loads the processor's own state before it writes the
  first parameter, so a failure leaves every parameter as it was. The payload layout is
  documented on `save_state` and pinned by a golden test; change it only with a new version.
- Writers only mark changes (`ChangeFlags`); listeners run in `dispatch_changes` alone. All
  changes are collected before the first listener runs. The audio thread never takes the
  gesture lock.
- Contract errors are wrapped in `ProcessorError::Plugin` and keep their own code.
- A refused graph edit changes nothing. Its connections never form a cycle (proptest), and a
  node id is never given out twice.
- A `RenderPlan` depends on the graph alone, not on the order of edits. Slots change hands only
  between levels. A proptest follows every slot and compares what each node gets with the graph's
  connections. After an intended change, `SYRP_BLESS=1` writes the golden plans again.
- Everything that arrives at a node, audio or MIDI, is delayed to its latest path, and everything
  that arrives at any of the graph's outputs to the latest of them all.
- Locks are taken in this order: `Shared::factory`, `Shared::compiler`, `Shared::model`. A `NodeCell` that a plan
  holds may be locked only for moments off the audio thread, and the audio thread only ever tries.
- Processors and plans are dropped on the message thread: removed cells wait in `Garbage` until no
  plan holds them, and old plans come back through the `Collector`. `dispatch_changes` empties both.
- Rendering writes only to the plan's own `Work` and the host's block. It reads neither
  `Shared::model` nor `Shared::compiler`. The host's outputs are written last, because they may
  be the memory of its inputs.
- A delay line belongs to a connection and a length. The next plan goes on with it if it has the
  same one, so an edit does not interrupt the paths it leaves alone.
- `Model` notes each edit as a `GraphEvent`, whoever makes it; only `dispatch_changes` calls
  listeners, and it takes the notifiers of nodes that a load brought in.
- A graph's payload is documented on `ProcessorGraph::save` and pinned by `state.hex`; change it
  only with a new version. Loading reads all of it before it touches the graph.
- `ParamTree` sync rules. The atomic is the truth for audio, the store for the message thread. The
  audio side only stores into the atomic; it leaves no mark and knows nothing of the tree. A tick
  compares each atomic with the bits last seen there, so the last write always gets through.
  `set` writes the atomic, notes it as seen, then writes the store: a value that arrives in between
  is found by the next tick.
- A tree hears edits of its nodes through its own subscriptions, made before anyone can have the
  nodes. They read the store's present value, not the one in the change, because delivery may lag
  behind edits made by listeners. Its own writes are noted before the store is written, so they are
  not taken for edits.
- The timer and the subscriptions hold the tree weakly. `Mirror` is generic over the atomic so that
  the loom models run the shipped code; they are part of `cargo test`, without `--cfg loom`.
- `replace_state` and `BoundState::load` work out a `Plan` that cannot fail before they change
  anything. The payload is documented on `BoundState::save`; change it only with a new version.
- A `ParamAttachment` listens to the parameter's node, so it hears what the store hears. It passes
  on the mirror's value, not the one in the change, and remembers it: an illegal store edit, the
  tick that puts it right and changes the function makes itself lead to one call per new value.
  It ends only a gesture that it started, at the latest when it is dropped.
- The tree has no code for `syrp-compat-state`, which is a dev-dependency only: `ValueTree::from_handle`
  with `ParamTree::store` and `root` is all a port needs.
- Nothing here names `syrp-ui`; `NodeHandle` and `EditorHost` stay in `syrp-plugin-api`.

## Thread affinity
Message thread: construction, `prepare`, `release`, layout changes. `ParamHandles` and
`Params` values: any thread. The runtime is `Send`; `&mut self` keeps `prepare` and
processing apart. Audio thread, RT-safe: `process_f32`, `process_f64`.
`set_bypassed` and `BypassSwitch`: any thread, RT-safe.
`ParamSmoothers`: message thread to build, RT-safe afterwards.
Message thread: `save_state`, `load_state`, `ProcessorNotifier` (it is not `Send`) and listeners,
`ProcessorGraph`, `ParamTree` (not `Send`). The `GraphProcessor` of a graph is `Send` and goes to the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-processors
cargo syrp wp check WP-2.3-02
```
`tests/process.rs`, `tests/bypass.rs`, `tests/smoothing.rs`, `tests/graph_compile.rs` and
`tests/graph_render.rs` install `syrp_rt::GuardedAllocator`: an allocation in a `process` call aborts
the test binary. `cargo bench -p syrp-processors --bench graph` prints times and checks nothing:
on the build machine, 0.4 ms to edit, compile and render once, and 0.13 ms for 512 frames.

## Open questions (Syrp's choice where JUCE's documentation is silent)
- `enable_all_buses` brings a bus back with the set it last had, else the main bus's, else
  stereo (`b2_enable_all_buses_restores_the_last_set_syrp_choice`).
- `f64` blocks for a single-precision processor are converted, not refused
  (`b3_f64_blocks_are_converted_for_single_precision_processors_syrp_choice`).
- Bypass switches between two blocks without a fade (`b4_bypass_switches_at_once_syrp_choice`).
- The runtime delays the matching inputs before `process_bypassed` runs, because it cannot tell
  whether a processor replaced the contract's default. JUCE leaves this to the processor; one
  that does it itself calls for `set_delays_bypass(false)`
  (`b4_processors_can_make_up_for_their_own_latency_syrp_choice`).
- Group paths join the group names with "/"; ids only have to be unique, and an empty or
  repeated one is `SYRP-PROCESSOR-0008` (`b5_groups_nest_in_registration_order_syrp_choice`).
- `BoolParam` reads "on", "true", "yes", "1" and their opposites; `ChoiceParam` prefers an exact
  label, then ignores ASCII case. A choice needs at least two labels.
- `load_state` leaves parameters the blob does not mention as they are
  (`b7_missing_ids_keep_their_value_syrp_choice`) and ignores state it has no use for.
- A graph's I/O nodes have the channels of the layout set on the graph. Its `GraphProcessor` accepts
  any layout with at most as many channels each way, by totals
  (`b2_layouts_with_at_most_the_graphs_channels_are_accepted_syrp_choice`).
- A graph node sleeps once its audio input has been exactly 0 for its latency and tail and its
  last output was exactly 0; any other input sample wakes it
  (`b5_nodes_sleep_once_input_latency_and_tail_are_over_syrp_choice`). Nodes without audio input
  or with MIDI input never sleep
  (`b5_nodes_that_may_sound_by_themselves_never_sleep_syrp_choice`).
- A graph node whose runtime is in use on another thread is silent for that block
  (`b5_a_node_in_use_elsewhere_is_silent_for_the_block_syrp_choice`).
- Loading a graph leaves out nodes whose key the factory does not know or cannot make, loads the
  rest and returns the first error
  (`b7_unknown_keys_are_left_out_and_the_rest_is_loaded_syrp_choice`). A node that refuses its
  saved layout or state stays with its defaults
  (`b7_a_node_that_refuses_its_state_stays_with_its_defaults_syrp_choice`).
- A graph with a processor that has no key cannot be saved, rather than losing it silently.
- MIDI buffers in a graph hold 1024 events and 16 KiB per block; more events are dropped.
- A `ParamTree` looks for new values every 20 ms (`b2_the_tick_is_20_ms_syrp_choice`). Its nodes
  have the types `Param` and `Group`; JUCE's layout is WP-1.2-08's.
- A store edit that gives a parameter an illegal value sets the nearest legal one, and one that is
  no number leaves it alone; the next tick puts the store right
  (`b2_unusable_edits_of_the_store_are_put_right_syrp_choice`).
- A gesture that starts while another is going on joins its undo transaction
  (`b3_overlapping_gestures_are_one_transaction_syrp_choice`).
- `replace_state` sets the state's root properties over the present ones, and its other children
  replace the present ones only if it has any
  (`b4_what_the_caller_added_stays_unless_the_state_has_its_own_syrp_choice`).
- An attachment does not call its function until something changes or `send_initial_update` is
  called (`b5_the_initial_update_is_sent_on_request`). A complete gesture during another gesture on
  the same parameter is a part of that one
  (`b5_gestures_reach_the_host_and_the_undo_manager`).
- UMP does not pass through a graph (known gap); nodes and I/O nodes carry `MidiBuffer`s only.
- If a graph's latency grows after its own runtime was prepared, bypassing the whole graph delays
  by the prepared latency only, until the host prepares it again (known gap).
- `dispatch_changes` is on a `ProcessorNotifier`, not on the runtime, which may be on the audio
  thread at the time. There is one notifier at a time.
- Splitting a long block needs at most `param_change_capacity()` changes, 1024 events and
  16 KiB of MIDI; more is `SYRP-PROCESSOR-0006`. Loop points and bar lines inside a split block
  are not followed in the play head.
- The runtime does not compare bus counts itself: `supports_layout` decides.

## Known gaps
- There are no attachments for sliders, buttons and combo boxes: they belong to
  `syrp-processors-ui`, on top of `ParamAttachment`.
- `ProcessorRuntime::save_state`
  alone saves the parameters but not what the caller added to the tree; `ParamTree::bind_state` saves
  both, on the message thread. What was added inside group and parameter nodes is saved but not
  restored. `ParamTree::new` takes the message loop, for
  its timer, and an `Rc<Store>`, which the spec's signature leaves out; compat types wrap the same
  `Rc`. A group in a `ParamLayout` is one string, so the grouping of the two layouts is not compared.
- JUCE-compatible state blobs belong to `syrp-plugin`. No behaviour has been compared with JUCE yet.
- Contract: `Processor` has no name (the runtime carries one), no programs, no tie to
  `PluginState` (hence `with_state`) and no audio workgroup hook (WP-2.3-11).
- Contract: `prepare` does not see the `ParamLayout`, so a processor builds its
  `ParamSmoothers` in `register_params` and only sets the sample rate in `prepare`.
- Contract: `ParamSpec` has no category, meta-parameter, inverted or version-hint attribute, and
  its group is one string, so group ids are not kept.
- Contract: `PrepareCtx` cannot reserve MIDI capacity, hence the fixed split limits.
- Contract: `Processor` is not told the agreed layout, only the channel counts in `ProcessIo`.
- Contract: `BusLayout` cannot say which channels a bus that is off by default would have.
