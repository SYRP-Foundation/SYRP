---
juce: juce::AudioProcessorValueTreeState, juce::ParameterAttachment
syrp: syrp_processors::ParamTree
notes: "The layout is declared once and registered by the processor. The tree lives in a syrp_state::Store on the message thread; audio code reads Params. Undo managers are passed per call. Slider, button and combo box attachments are not here yet."
status: done
---

# AudioProcessorValueTreeState to ParamTree

`ParamTree` keeps a processor's parameters in a `syrp_state::Store`, for saving, undo, listeners
and editors, and keeps them the same as the values the audio thread reads. Unlike in JUCE the
tree is not a member of the processor: the processor may be on the audio thread, and the tree
stays on the message thread.

| JUCE | Syrp | Notes |
|---|---|---|
| `AudioProcessorValueTreeState (processor, undo, type, layout)` | `ParamTree::new(mt, &lp, &runtime, &store, type, layout)?` | The loop runs the timer behind the exchange. A layout that does not match the processor is an error. |
| `ParameterLayout`, `layout.add (...)` | `ParamTreeLayout`, `.with_param(...)`, `.with_group(...)` | Call `layout.register(params)` in `register_params`, so that every parameter is declared once. |
| `createAndAddParameter` | Not provided | JUCE discourages it too. Put all parameters into the layout. |
| `getParameter (id)` | `tree.param(id)` | A `ParamRef`: value, text, range, node. `None` for an unknown id. |
| `getRawParameterValue (id)` | `params.get(index)` in `process`; `tree.index_of(id)` | Look the index up when you start, not in the audio callback. |
| `getParameterRange (id)` | `tree.param(id)?.spec().range()` | |
| `getParameterAsValue (id)` | A property of the node `tree.param(id)?.node()` | Named `value`. Setting it sets the parameter. |
| `addParameterListener`, `removeParameterListener` | `ParamAttachment::new`, or `ProcessorNotifier` for all parameters | Always on the message thread. Dropping it removes the listener. |
| `state` | `tree.root()` in `tree.store()` | Add your own properties and children there. |
| `copyState()` | `tree.state(mt)` | Up to date with the audio thread. |
| `replaceState (tree)` | `tree.replace_state(mt, &state)?` | Unknown ids are ignored, missing ones keep their value. |
| `undoManager` | An `Option<&mut UndoManager>` in each call | The tree does not keep one. |
| `ParameterAttachment` | `ParamAttachment` | See below. |
| `SliderAttachment`, `ButtonAttachment`, `ComboBoxAttachment` and the `Slider...` etc. of `ParameterAttachment` | Not provided yet | They come with the widgets. |

## Saving

JUCE plugins usually write `copyState()` as XML in `getStateInformation`. In Syrp,
`tree.bind_state(&mut runtime)?` gives a `BoundState`, whose `save(mt)` and `load(mt, blob)` hold
the parameters, what you added to the tree and the processor's own state. A blob that cannot be
loaded changes nothing. Such a blob is Syrp's own format, not one a JUCE plugin wrote.

## Attachments

```rust,ignore
let gain = ParamAttachment::new(mt, &tree, "gain", move |value| slider.set_value(value))?;
gain.send_initial_update(mt);

// When the mouse goes down, moves and goes up:
gain.begin_gesture(mt, Some(&mut undo));
gain.set_value_as_part_of_gesture(mt, 0.5, Some(&mut undo))?;
gain.end_gesture(mt, Some(&mut undo));
```

The function gets the plain value, on the message thread, once per new value. A change made by the
host or the audio thread arrives within 20 ms. If the attachment is dropped during a gesture, it
ends the gesture.

## Ported code that works on `state`

`syrp-compat-state` offers JUCE's `ValueTree` methods over a Syrp store. It can wrap the tree's
root as it is:

```rust,ignore
let state = ValueTree::from_handle(tree.store(), tree.root());
state.set_property(mt, "skin", "dark", None)?;
```

Both see the same nodes, so setting `value` on a parameter's node sets the parameter. The nodes
have the types `Param` and `Group`; code that looks for JUCE's parameter nodes by type has to be
changed.
