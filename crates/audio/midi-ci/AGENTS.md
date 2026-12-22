# syrp-midi-ci

## Purpose
Layer L3 MIDI Capability Inquiry (master plan §4.2), in the role of JUCE's `juce_midi_ci`.
Wire formats follow the public specifications: MIDI-CI 1.2 (M2-101-UM, message format version
2) and the Common Rules for Property Exchange 1.2 (M2-103-UM). JUCE's public documentation
gives the roles of the types. The crate works on whole SysEx payloads and owns no port.

| Path | What |
|---|---|
| `src/encoding.rs`; `tests/encoding.rs` | Number fields, message text, `Encoding` (B2) |
| `src/message/address.rs` | `Muid`, `ChannelInGroup`, `ChannelAddress`, `Header` (B1) |
| `src/message/mod.rs`, `src/message/codec.rs`; `tests/message.rs` | `Message` and its field types; `parse` and `write` (B1) |
| `src/device/`; `tests/device.rs`, `tests/common/` | `Device`, `DeviceOptions`, `DeviceListener`, `Output`: discovery (B3) and NAK answers (B4) |
| `src/profile.rs`, `src/device/profiles.rs`; `tests/profile.rs` | `ProfileHost`, `ProfileStates`, `ProfileDelegate` and the profile calls of `Device` (B5) |
| `src/property/header.rs`; `tests/property_header.rs` | The JSON headers of property exchange (B6) |
| `src/property/`, `src/device/properties.rs`; `tests/property.rs`, `tests/property_request.rs` | Chunks, requests, `PropertyDelegate` and the answers to requests (B6) |
| `src/subscription.rs`, `src/device/subscriptions.rs`; `tests/subscription.rs` | Subscriptions, for the subscriber and for the owner of a resource (B7) |
| `tests/loopback.rs` | Everything together, over plain payloads and over UMP, and with random damage (B8) |
| `src/error.rs`, `errors/midici.toml` | `MidiCiError`, `SYRP-MIDICI-0001` onwards |

## Ledger rows
| JUCE | Syrp |
|---|---|
| `midi_ci::MUID` | `Muid` |
| `midi_ci::ChannelAddress` | `ChannelAddress`, with `ChannelInGroup` |
| `midi_ci::Encodings`, `midi_ci::EncodingUtils` | `Encoding` and the functions in `encoding` |
| `midi_ci::Message::Header` | `Header` |
| `midi_ci::Message::Parsed`, `midi_ci::Message::Generic` | `Parsed`, `Message::Generic` |
| `midi_ci::Parser` | `Message::parse` |
| `midi_ci::DeviceFeatures` | `DeviceFeatures` |
| `midi_ci::RequestID` | `RequestId` |
| `midi_ci::Device` | `Device`; time comes in through `tick(now)` |
| `midi_ci::DeviceOptions`, `midi_ci::DeviceListener` | `DeviceOptions`, `DeviceListener` |
| `midi_ci::Profile`, `midi_ci::ProfileAtAddress`, `midi_ci::SupportedAndActive` | `Profile`, `ProfileAtAddress`, `SupportedAndActive` |
| `midi_ci::ProfileHost` | `ProfileHost` for reading; `Device::add_profile`, `remove_profile` and `set_profile_enablement` for changes |
| `midi_ci::ProfileDelegate` | `ProfileDelegate`; it returns the decision, and the device sends the report |
| `midi_ci::BlockProfileStates`, `midi_ci::GroupProfileStates` | `ProfileStates`, one map by address |
| `midi_ci::ChannelProfileStates` | `ChannelProfileStates` |
| `midi_ci::PropertyRequestHeader`, `midi_ci::PropertyReplyHeader`, `midi_ci::PropertySubscriptionHeader` | the same names in `property`; unknown properties go to `extended` |
| `midi_ci::Pagination`, `midi_ci::PropertySubscriptionCommand` | `Pagination`, `SubscriptionCommand` |
| `midi_ci::PropertyHost`, `midi_ci::PropertyDelegate`, `midi_ci::PropertyReplyData` | `PropertyDelegate`, `PropertyReply`; the `Device` is the host |
| `midi_ci::PropertyRequestData` | the arguments of `PropertyDelegate::set` |
| `midi_ci::PropertyExchangeResult`, `midi_ci::RequestKey` | the same names in `property`; the result is a `Result` |
| `midi_ci::InitiatorPropertyExchangeCache`, `midi_ci::CacheProvider` | inside `Device` |
| `midi_ci::ResponderPropertyExchangeCache` | inside `Device`; `incoming_property_requests` counts them |
| `midi_ci::SubscriptionManager`, `midi_ci::SubscriptionManagerDelegate` | inside `Device`: `begin_subscription`, `end_subscription`, `subscriptions` |
| `midi_ci::SubscriptionKey`, `midi_ci::Subscription` | `SubscriptionKey`, `Subscriber` |
| `midi_ci::PropertySubscriptionData` | the arguments of `DeviceListener::subscription_data_received` |
| `midi_ci::DeviceMessageHandler` | `Output` for sending, `Device::process_message` for receiving |

## Invariants
- A `Muid` is below 2^28. `generate` never returns a reserved value or the broadcast one.
- `parse(write(m)) == m` for every message of version 2 and later. `write` checks every field
  and leaves its output unchanged on an error.
- Messages of version 1 parse with defaults for the fields version 2 added. Bytes after the
  last known field are ignored. An unknown sub-id is `Message::Generic`, never an error.
- Everything an encoder returns is 7-bit. `Encoding::decode` refuses every input that `encode`
  cannot produce, and never returns more than the caller's limit.
- A device never answers a NAK, an ACK, a MUID invalidation, or a message for another device.
- No message is larger than what its receiver accepts or than `max_send_size`, counting the
  `0xF0` and `0xF7`.
- A device knows at most 1024 others.
- Every property request that arrives whole gets a reply or a NAK. One that stops arriving is
  forgotten 3 s after its last chunk.
- Every property request that this device sends ends with one call of its `done`, unless it is
  aborted. A request id is not used again while its request waits.
- Every granted or denied request to turn a profile on or off is answered with a report to
  everyone that gives the state afterwards.
- A subscriber gets every update once it is accepted, in the order of the calls, or its
  subscription ends.

## Thread affinity
Any thread. Nothing here is meant for the audio thread: parsing and encoding allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-ci
cargo test -p syrp-midi-ci --no-default-features   # without zlib
cargo syrp wp check WP-2.3-01
```

## Open questions
Syrp's choices, where the specifications and JUCE's documentation say nothing:
- Text from an ACK or NAK is read leniently: unknown escapes stay as written.
- A message of format version 0 is refused as an unsupported version.
- After four MUID collisions with less than 3 s between them, a device still takes a new MUID
  but sends no new discovery, so a connection that returns its own messages cannot loop.
- A discovery forgets every known device and reports each as removed.
- A reply counts even if it comes more than 3 s after the discovery: the specification asks to
  wait at least that long.
- A device whose discovery arrives is known from then on, before it answers one itself.
- A second identity under one MUID, or more replies than discoveries sent in the last 3 s, is a
  collision of two other devices: their MUID is invalidated.
- A receiver that gives a maximum size below 128 is treated as if it gave 128. An unknown one is
  sent at most 512 bytes.
- A reply that is too large for its receiver, and an endpoint inquiry that the device cannot
  answer, become a NAK with status 0x00.
- At most 1024 profiles are remembered for each other device.
- A profile is added or removed silently until another device has asked for the profiles
  (M2-101-UM §7.4 only says "should" from then on). Turning one on or off is always reported.
- A reply to a profile inquiry has no channel counts, so an active profile counts as 1 channel
  unless an earlier report said more.
- Without a delegate, every request to turn a profile on or off is granted, and one for details
  is refused with a NAK of status 0x00.
- Profile specific data always goes to the listeners, whether or not the profile is known.
- A header with a known property of the wrong type is refused, not read with a default.
- A device receives at most 8 property requests at once from one device by default, 128 from all
  together, and bodies of up to 16 MiB. More requests get status 343, larger bodies 413.
- The bodies of all requests that are arriving, from every device, are at most 16 MiB together. A
  chunk that goes over it ends its request with status 343, so the sender can try again.
- A chunk that belongs to no known request is ignored, because it may be the rest of a refused one.
- A request that names an unknown encoding gets status 415, a bad header 400, a body that does
  not decode 342.
- The first property request to a device sends the capabilities inquiry before it. Until the
  answer, one request at a time is allowed.
- A NAK of format version 1 does not say what it refuses, so the request times out instead.
- A reply with status 343 is an error (`TooManyRequests`). Every other status is a reply.
- A start that times out, or that gets a 3xx status or a NAK that asks for another try, is sent
  again after 1 s (or the time the NAK gives) until it is accepted, refused or ended here.
- An update or an end is sent at most 3 times. Then the subscription counts as broken and ends
  without a message.
- A subscriber gets its next update when it has confirmed the last one, so that a repeated one
  cannot arrive out of order. At most 1024 updates wait for one subscriber.
- At most 1024 subscriptions of other devices exist at once, 128 of each device. More get
  status 343.
- A device refuses subscriptions with status 405 unless its delegate accepts them. A
  subscription message with an unknown id gets status 404.
- Subscriptions survive a new discovery, but end 3 s after it if the other device did not answer.
  A device that this one does not know cannot subscribe: it gets status 403, or 341 in those 3 s.
- `end_subscription` and `end_subscriber` do not call the listener or the delegate.

## Known gaps
A device that sees discoveries from 1024 invented MUIDs has no room for real devices until its
next `send_discovery`.

Profiles that use the same channels at the same time are not detected.

Flow control is not supported: a request that asks for it gets status 406.

All chunks of a message are handed to the `Output` at once, and the 3 s for the reply start then.
On a slow connection, such as a MIDI cable, a large `set` can time out before it has arrived.

An end of a subscription that does not say who ended it is ambiguous when both devices subscribe
to each other under the same id. The subscription of the sender then ends.

Process inquiry is only messages: a device refuses it with a NAK.

No behaviour has been compared with JUCE by a parity scenario.
