# syrp-osc

## Purpose
Open Sound Control 1.0 (master plan §4.12): addresses and patterns, arguments, messages,
bundles, the wire format, sender and receiver. Covers JUCE's OSCAddress, OSCAddressPattern, OSCArgument,
OSCBundle, OSCColour, OSCMessage, OSCTimeTag, OSCTypes and OSCFormatError. Behaviour comes
from the WP spec, the OSC 1.0 specification and the public JUCE class documentation only.

## Ledger rows
juce_osc/OSCAddress, juce_osc/OSCAddressPattern, juce_osc/OSCArgument, juce_osc/OSCBundle,
juce_osc/OSCColour, juce_osc/OSCMessage, juce_osc/OSCTimeTag, juce_osc/OSCTypes,
juce_osc/OSCException, juce_osc/OSCFormatError, juce_osc/OSCSender, juce_osc/OSCReceiver

## Invariants
- `OscAddress` and `OscAddressPattern` are always valid and have no trailing slash.
- Pattern matching (`src/address.rs`) is per part and never backtracks exponentially.
- `src/codec.rs` is Syrp's own codec (the spec allows, but does not require, `rosc`). It
  accepts only what it can produce, apart from trailing slashes on an address pattern.
  Packets come from the network: sizes are checked before use and bundle nesting is capped.
- A colour packs as `0xRRGGBBAA`; time tag 1 means "immediately".
- The receiver thread polls every 20 ms; `disconnect` and drop join it. It never closes a
  socket it was given. Callbacks run with no list lock held, so they may add and remove
  listeners. Message-thread deliveries are one task per listener per packet.
- A packet over `MAX_PACKET_SIZE` (65507) is refused, never truncated.
- Errors are `OscError` (`SYRP-OSC-*`, `errors/osc.toml`).

## Thread affinity
Any thread. Nothing here is RT-safe: parsing, matching, the codec and the sockets allocate
or block. "Realtime" listeners means the receiver thread, not the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-osc
```

## Known gaps
OSC over TCP (SLIP framing) and OSC 1.1 types beyond the listed five are out of scope.
