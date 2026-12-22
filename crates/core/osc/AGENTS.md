# syrp-osc

## Purpose
Open Sound Control 1.0 (master plan §4.12): addresses and patterns, and argument values.
Covers JUCE's OSCAddress, OSCAddressPattern, OSCArgument, OSCColour, OSCTimeTag and OSCTypes.
Behaviour comes
from the WP spec, the OSC 1.0 specification and the public JUCE class documentation only.

## Ledger rows
juce_osc/OSCAddress, juce_osc/OSCAddressPattern, juce_osc/OSCArgument, juce_osc/OSCColour,
juce_osc/OSCTimeTag, juce_osc/OSCTypes, juce_osc/OSCException

## Invariants
- `OscAddress` and `OscAddressPattern` are always valid and have no trailing slash.
- Pattern matching (`src/address.rs`) is per part and never backtracks exponentially.
- A colour packs as `0xRRGGBBAA`; time tag 1 means "immediately".
- Errors are `OscError` (`SYRP-OSC-*`, `errors/osc.toml`).

## Thread affinity
Any thread. Nothing here is RT-safe: parsing and matching allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-osc
```

## Known gaps
Messages, bundles and the wire format (B3), then `OscSender` and `OscReceiver` (B4-B6), are
the next increments of WP-1.2-10. OSC over TCP and
OSC 1.1 types are out of scope. `errors/osc.toml` is not yet in the CLI's embedded catalogue.
