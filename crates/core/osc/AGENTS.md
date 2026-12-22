# syrp-osc

## Purpose
Open Sound Control 1.0 (master plan §4.12): addresses and patterns, arguments, messages,
bundles and the wire format. Covers JUCE's OSCAddress, OSCAddressPattern, OSCArgument,
OSCBundle, OSCColour, OSCMessage, OSCTimeTag, OSCTypes and OSCFormatError. Behaviour comes
from the WP spec, the OSC 1.0 specification and the public JUCE class documentation only.

## Ledger rows
juce_osc/OSCAddress, juce_osc/OSCAddressPattern, juce_osc/OSCArgument, juce_osc/OSCBundle,
juce_osc/OSCColour, juce_osc/OSCMessage, juce_osc/OSCTimeTag, juce_osc/OSCTypes,
juce_osc/OSCException, juce_osc/OSCFormatError

## Invariants
- `OscAddress` and `OscAddressPattern` are always valid and have no trailing slash.
- Pattern matching (`src/address.rs`) is per part and never backtracks exponentially.
- `src/codec.rs` is Syrp's own codec (the spec allows, but does not require, `rosc`). It
  accepts only what it can produce, apart from trailing slashes on an address pattern.
  Packets come from the network: sizes are checked before use and bundle nesting is capped.
- A colour packs as `0xRRGGBBAA`; time tag 1 means "immediately".
- Errors are `OscError` (`SYRP-OSC-*`, `errors/osc.toml`).

## Thread affinity
Any thread. Nothing here is RT-safe: parsing, matching and the codec allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-osc
```

## Known gaps
`OscSender` and `OscReceiver` (B4-B6) are the next increment of WP-1.2-10. OSC over TCP and
OSC 1.1 types are out of scope.
