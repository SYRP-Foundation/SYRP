# syrp-gfx

## Purpose
Layer L3 colour and fill layer over the frozen `syrp-gfx-api` contract (master plan §4.6, §5.7).
`ColourExt` adds JUCE's `Colour` behaviour to the contract's `Colour` (straight-alpha ARGB8);
`colours` holds the named colours of JUCE's `Colours` namespace. Increment 2 (B4–B6) adds
`ColourGradient` and `FillType`. WP-3.1-01 later takes over the whole crate for `Graphics`.

## Ledger rows
juce_graphics/Colour, juce_graphics/ColourGradient, juce_graphics/FillType (WP-3.1-02).

## Invariants
- The contract owns `Colour` storage; this crate never wraps it, it extends it with a trait.
- Floats are clamped to their documented range, NaN is 0. Hue is clamped except in
  `with_rotated_hue`, which wraps. 8-bit results round to nearest.
- Colour names are JUCE's spelling (`grey`, not `gray`) and match case-insensitively.
- Named values come from the W3C CSS Color Level 4 list, never from JUCE.

## Thread affinity
Pure value code: any thread, no allocation except the string forms.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-gfx`; `cargo syrp wp check WP-3.1-02`. The golden is
`tests/golden/named_colours.json`; the parity scenario is `parity/scenarios/gfx/colours/`.

## Colour method map (JUCE name -> Syrp name, on `ColourExt`)
fromRGB `from_rgb`; fromFloatRGBA `from_float_rgba`; fromHSV `from_hsb`; fromHSL `from_hsl`;
greyLevel `grey_level`; getRed/Green/Blue/Alpha `red`/`green`/`blue`/`alpha` (+ `float_*`);
getHue/Saturation/Brightness/Lightness `hue`/`saturation`/`brightness`/`lightness`;
getSaturationHSL `saturation_hsl`; getPerceivedBrightness `perceived_brightness`;
getHSB/getHSL `hsb`/`hsl`; withAlpha `with_alpha` (float) / `with_alpha_u8`; withMultipliedAlpha
`with_multiplied_alpha`; withHue, withSaturation, withBrightness, withLightness, withRotatedHue,
withMultipliedSaturation/Brightness `with_*`; brighter/darker; contrasting `contrasting`,
`contrasting_with`, `contrasting_both`; interpolatedWith `interpolated_with`; overlaidWith
`overlaid_with`; toString `to_string_hex`; toDisplayString `to_display_string`; fromString
`from_string` (strict, coded error) and `from_string_lenient`; findColourForName
`colours::find_by_name` and `colour_from_name`.

## Open questions (Syrp's choices; the public documentation is silent)
Pinned by `*_syrp_choice` tests: perceived brightness weights (0.299/0.587/0.114); `brighter`
= `1-(1-b)/(1+a)` and `darker` = `b/(1+a)` on HSB brightness; `contrasting(amount)` blends
towards black or white; `contrasting_with` nudges linearly in perceived brightness;
`contrasting_both` picks from black, grey, white; interpolation and overlay are per-channel
straight alpha; `to_string_hex` lower case, `to_display_string` upper case; the lenient parser;
`transparentBlack` 0x00000000 and `transparentWhite` 0x00ffffff.

## Gradient and fill notes
`ColourGradient` keeps stops sorted by proportion, equal proportions in insertion order (a hard
edge; the later stop wins at exactly that proportion). Syrp's choices, pinned by tests: an empty
gradient is transparent black; `vertical`/`horizontal` put the line at `x = 0`/`y = 0`;
`FillType::with_opacity` replaces rather than multiplies; `as_brush` bakes the opacity into alpha.

## Known gaps
A tiled-image `FillType` has no `Brush` form in the frozen contract; its `as_brush()` returns
`None` and WP-3.1-01's `Graphics` draws it as a clip plus `draw_image`. Radial gradients are
circular only (the contract's `Brush` has no elliptical form).
