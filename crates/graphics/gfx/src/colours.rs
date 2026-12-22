// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The named colours of JUCE's `Colours` namespace, as `pub const`s, plus lookup by name.
//!
//! Values for names in the W3C CSS Color Level 4 named-colour list are transcribed from that
//! specification. The two transparent names are not in it: [`TRANSPARENT_BLACK`] is
//! `0x00000000` and [`TRANSPARENT_WHITE`] is `0x00ffffff`, the values their documented names
//! imply (Syrp's choice, pinned by `b3_transparent_names_syrp_choice`).
//!
//! ```
//! use syrp_gfx::colours;
//! assert_eq!(colours::find_by_name("CornflowerBlue"), Some(colours::CORNFLOWERBLUE));
//! assert_eq!(colours::RED.argb(), 0xffff_0000);
//! ```

use syrp_gfx_api::Colour;

/// The named colour `transparentBlack` (`0x00000000`).
pub const TRANSPARENT_BLACK: Colour = Colour::from_argb(0x0000_0000);
/// The named colour `transparentWhite` (`0x00ffffff`).
pub const TRANSPARENT_WHITE: Colour = Colour::from_argb(0x00ff_ffff);
/// The named colour `aliceblue` (`0xfff0f8ff`).
pub const ALICEBLUE: Colour = Colour::from_argb(0xfff0_f8ff);
/// The named colour `antiquewhite` (`0xfffaebd7`).
pub const ANTIQUEWHITE: Colour = Colour::from_argb(0xfffa_ebd7);
/// The named colour `aqua` (`0xff00ffff`).
pub const AQUA: Colour = Colour::from_argb(0xff00_ffff);
/// The named colour `aquamarine` (`0xff7fffd4`).
pub const AQUAMARINE: Colour = Colour::from_argb(0xff7f_ffd4);
/// The named colour `azure` (`0xfff0ffff`).
pub const AZURE: Colour = Colour::from_argb(0xfff0_ffff);
/// The named colour `beige` (`0xfff5f5dc`).
pub const BEIGE: Colour = Colour::from_argb(0xfff5_f5dc);
/// The named colour `bisque` (`0xffffe4c4`).
pub const BISQUE: Colour = Colour::from_argb(0xffff_e4c4);
/// The named colour `black` (`0xff000000`).
pub const BLACK: Colour = Colour::from_argb(0xff00_0000);
/// The named colour `blanchedalmond` (`0xffffebcd`).
pub const BLANCHEDALMOND: Colour = Colour::from_argb(0xffff_ebcd);
/// The named colour `blue` (`0xff0000ff`).
pub const BLUE: Colour = Colour::from_argb(0xff00_00ff);
/// The named colour `blueviolet` (`0xff8a2be2`).
pub const BLUEVIOLET: Colour = Colour::from_argb(0xff8a_2be2);
/// The named colour `brown` (`0xffa52a2a`).
pub const BROWN: Colour = Colour::from_argb(0xffa5_2a2a);
/// The named colour `burlywood` (`0xffdeb887`).
pub const BURLYWOOD: Colour = Colour::from_argb(0xffde_b887);
/// The named colour `cadetblue` (`0xff5f9ea0`).
pub const CADETBLUE: Colour = Colour::from_argb(0xff5f_9ea0);
/// The named colour `chartreuse` (`0xff7fff00`).
pub const CHARTREUSE: Colour = Colour::from_argb(0xff7f_ff00);
/// The named colour `chocolate` (`0xffd2691e`).
pub const CHOCOLATE: Colour = Colour::from_argb(0xffd2_691e);
/// The named colour `coral` (`0xffff7f50`).
pub const CORAL: Colour = Colour::from_argb(0xffff_7f50);
/// The named colour `cornflowerblue` (`0xff6495ed`).
pub const CORNFLOWERBLUE: Colour = Colour::from_argb(0xff64_95ed);
/// The named colour `cornsilk` (`0xfffff8dc`).
pub const CORNSILK: Colour = Colour::from_argb(0xffff_f8dc);
/// The named colour `crimson` (`0xffdc143c`).
pub const CRIMSON: Colour = Colour::from_argb(0xffdc_143c);
/// The named colour `cyan` (`0xff00ffff`).
pub const CYAN: Colour = Colour::from_argb(0xff00_ffff);
/// The named colour `darkblue` (`0xff00008b`).
pub const DARKBLUE: Colour = Colour::from_argb(0xff00_008b);
/// The named colour `darkcyan` (`0xff008b8b`).
pub const DARKCYAN: Colour = Colour::from_argb(0xff00_8b8b);
/// The named colour `darkgoldenrod` (`0xffb8860b`).
pub const DARKGOLDENROD: Colour = Colour::from_argb(0xffb8_860b);
/// The named colour `darkgrey` (`0xffa9a9a9`).
pub const DARKGREY: Colour = Colour::from_argb(0xffa9_a9a9);
/// The named colour `darkgreen` (`0xff006400`).
pub const DARKGREEN: Colour = Colour::from_argb(0xff00_6400);
/// The named colour `darkkhaki` (`0xffbdb76b`).
pub const DARKKHAKI: Colour = Colour::from_argb(0xffbd_b76b);
/// The named colour `darkmagenta` (`0xff8b008b`).
pub const DARKMAGENTA: Colour = Colour::from_argb(0xff8b_008b);
/// The named colour `darkolivegreen` (`0xff556b2f`).
pub const DARKOLIVEGREEN: Colour = Colour::from_argb(0xff55_6b2f);
/// The named colour `darkorange` (`0xffff8c00`).
pub const DARKORANGE: Colour = Colour::from_argb(0xffff_8c00);
/// The named colour `darkorchid` (`0xff9932cc`).
pub const DARKORCHID: Colour = Colour::from_argb(0xff99_32cc);
/// The named colour `darkred` (`0xff8b0000`).
pub const DARKRED: Colour = Colour::from_argb(0xff8b_0000);
/// The named colour `darksalmon` (`0xffe9967a`).
pub const DARKSALMON: Colour = Colour::from_argb(0xffe9_967a);
/// The named colour `darkseagreen` (`0xff8fbc8f`).
pub const DARKSEAGREEN: Colour = Colour::from_argb(0xff8f_bc8f);
/// The named colour `darkslateblue` (`0xff483d8b`).
pub const DARKSLATEBLUE: Colour = Colour::from_argb(0xff48_3d8b);
/// The named colour `darkslategrey` (`0xff2f4f4f`).
pub const DARKSLATEGREY: Colour = Colour::from_argb(0xff2f_4f4f);
/// The named colour `darkturquoise` (`0xff00ced1`).
pub const DARKTURQUOISE: Colour = Colour::from_argb(0xff00_ced1);
/// The named colour `darkviolet` (`0xff9400d3`).
pub const DARKVIOLET: Colour = Colour::from_argb(0xff94_00d3);
/// The named colour `deeppink` (`0xffff1493`).
pub const DEEPPINK: Colour = Colour::from_argb(0xffff_1493);
/// The named colour `deepskyblue` (`0xff00bfff`).
pub const DEEPSKYBLUE: Colour = Colour::from_argb(0xff00_bfff);
/// The named colour `dimgrey` (`0xff696969`).
pub const DIMGREY: Colour = Colour::from_argb(0xff69_6969);
/// The named colour `dodgerblue` (`0xff1e90ff`).
pub const DODGERBLUE: Colour = Colour::from_argb(0xff1e_90ff);
/// The named colour `firebrick` (`0xffb22222`).
pub const FIREBRICK: Colour = Colour::from_argb(0xffb2_2222);
/// The named colour `floralwhite` (`0xfffffaf0`).
pub const FLORALWHITE: Colour = Colour::from_argb(0xffff_faf0);
/// The named colour `forestgreen` (`0xff228b22`).
pub const FORESTGREEN: Colour = Colour::from_argb(0xff22_8b22);
/// The named colour `fuchsia` (`0xffff00ff`).
pub const FUCHSIA: Colour = Colour::from_argb(0xffff_00ff);
/// The named colour `gainsboro` (`0xffdcdcdc`).
pub const GAINSBORO: Colour = Colour::from_argb(0xffdc_dcdc);
/// The named colour `ghostwhite` (`0xfff8f8ff`).
pub const GHOSTWHITE: Colour = Colour::from_argb(0xfff8_f8ff);
/// The named colour `gold` (`0xffffd700`).
pub const GOLD: Colour = Colour::from_argb(0xffff_d700);
/// The named colour `goldenrod` (`0xffdaa520`).
pub const GOLDENROD: Colour = Colour::from_argb(0xffda_a520);
/// The named colour `grey` (`0xff808080`).
pub const GREY: Colour = Colour::from_argb(0xff80_8080);
/// The named colour `green` (`0xff008000`).
pub const GREEN: Colour = Colour::from_argb(0xff00_8000);
/// The named colour `greenyellow` (`0xffadff2f`).
pub const GREENYELLOW: Colour = Colour::from_argb(0xffad_ff2f);
/// The named colour `honeydew` (`0xfff0fff0`).
pub const HONEYDEW: Colour = Colour::from_argb(0xfff0_fff0);
/// The named colour `hotpink` (`0xffff69b4`).
pub const HOTPINK: Colour = Colour::from_argb(0xffff_69b4);
/// The named colour `indianred` (`0xffcd5c5c`).
pub const INDIANRED: Colour = Colour::from_argb(0xffcd_5c5c);
/// The named colour `indigo` (`0xff4b0082`).
pub const INDIGO: Colour = Colour::from_argb(0xff4b_0082);
/// The named colour `ivory` (`0xfffffff0`).
pub const IVORY: Colour = Colour::from_argb(0xffff_fff0);
/// The named colour `khaki` (`0xfff0e68c`).
pub const KHAKI: Colour = Colour::from_argb(0xfff0_e68c);
/// The named colour `lavender` (`0xffe6e6fa`).
pub const LAVENDER: Colour = Colour::from_argb(0xffe6_e6fa);
/// The named colour `lavenderblush` (`0xfffff0f5`).
pub const LAVENDERBLUSH: Colour = Colour::from_argb(0xffff_f0f5);
/// The named colour `lawngreen` (`0xff7cfc00`).
pub const LAWNGREEN: Colour = Colour::from_argb(0xff7c_fc00);
/// The named colour `lemonchiffon` (`0xfffffacd`).
pub const LEMONCHIFFON: Colour = Colour::from_argb(0xffff_facd);
/// The named colour `lightblue` (`0xffadd8e6`).
pub const LIGHTBLUE: Colour = Colour::from_argb(0xffad_d8e6);
/// The named colour `lightcoral` (`0xfff08080`).
pub const LIGHTCORAL: Colour = Colour::from_argb(0xfff0_8080);
/// The named colour `lightcyan` (`0xffe0ffff`).
pub const LIGHTCYAN: Colour = Colour::from_argb(0xffe0_ffff);
/// The named colour `lightgoldenrodyellow` (`0xfffafad2`).
pub const LIGHTGOLDENRODYELLOW: Colour = Colour::from_argb(0xfffa_fad2);
/// The named colour `lightgreen` (`0xff90ee90`).
pub const LIGHTGREEN: Colour = Colour::from_argb(0xff90_ee90);
/// The named colour `lightgrey` (`0xffd3d3d3`).
pub const LIGHTGREY: Colour = Colour::from_argb(0xffd3_d3d3);
/// The named colour `lightpink` (`0xffffb6c1`).
pub const LIGHTPINK: Colour = Colour::from_argb(0xffff_b6c1);
/// The named colour `lightsalmon` (`0xffffa07a`).
pub const LIGHTSALMON: Colour = Colour::from_argb(0xffff_a07a);
/// The named colour `lightseagreen` (`0xff20b2aa`).
pub const LIGHTSEAGREEN: Colour = Colour::from_argb(0xff20_b2aa);
/// The named colour `lightskyblue` (`0xff87cefa`).
pub const LIGHTSKYBLUE: Colour = Colour::from_argb(0xff87_cefa);
/// The named colour `lightslategrey` (`0xff778899`).
pub const LIGHTSLATEGREY: Colour = Colour::from_argb(0xff77_8899);
/// The named colour `lightsteelblue` (`0xffb0c4de`).
pub const LIGHTSTEELBLUE: Colour = Colour::from_argb(0xffb0_c4de);
/// The named colour `lightyellow` (`0xffffffe0`).
pub const LIGHTYELLOW: Colour = Colour::from_argb(0xffff_ffe0);
/// The named colour `lime` (`0xff00ff00`).
pub const LIME: Colour = Colour::from_argb(0xff00_ff00);
/// The named colour `limegreen` (`0xff32cd32`).
pub const LIMEGREEN: Colour = Colour::from_argb(0xff32_cd32);
/// The named colour `linen` (`0xfffaf0e6`).
pub const LINEN: Colour = Colour::from_argb(0xfffa_f0e6);
/// The named colour `magenta` (`0xffff00ff`).
pub const MAGENTA: Colour = Colour::from_argb(0xffff_00ff);
/// The named colour `maroon` (`0xff800000`).
pub const MAROON: Colour = Colour::from_argb(0xff80_0000);
/// The named colour `mediumaquamarine` (`0xff66cdaa`).
pub const MEDIUMAQUAMARINE: Colour = Colour::from_argb(0xff66_cdaa);
/// The named colour `mediumblue` (`0xff0000cd`).
pub const MEDIUMBLUE: Colour = Colour::from_argb(0xff00_00cd);
/// The named colour `mediumorchid` (`0xffba55d3`).
pub const MEDIUMORCHID: Colour = Colour::from_argb(0xffba_55d3);
/// The named colour `mediumpurple` (`0xff9370db`).
pub const MEDIUMPURPLE: Colour = Colour::from_argb(0xff93_70db);
/// The named colour `mediumseagreen` (`0xff3cb371`).
pub const MEDIUMSEAGREEN: Colour = Colour::from_argb(0xff3c_b371);
/// The named colour `mediumslateblue` (`0xff7b68ee`).
pub const MEDIUMSLATEBLUE: Colour = Colour::from_argb(0xff7b_68ee);
/// The named colour `mediumspringgreen` (`0xff00fa9a`).
pub const MEDIUMSPRINGGREEN: Colour = Colour::from_argb(0xff00_fa9a);
/// The named colour `mediumturquoise` (`0xff48d1cc`).
pub const MEDIUMTURQUOISE: Colour = Colour::from_argb(0xff48_d1cc);
/// The named colour `mediumvioletred` (`0xffc71585`).
pub const MEDIUMVIOLETRED: Colour = Colour::from_argb(0xffc7_1585);
/// The named colour `midnightblue` (`0xff191970`).
pub const MIDNIGHTBLUE: Colour = Colour::from_argb(0xff19_1970);
/// The named colour `mintcream` (`0xfff5fffa`).
pub const MINTCREAM: Colour = Colour::from_argb(0xfff5_fffa);
/// The named colour `mistyrose` (`0xffffe4e1`).
pub const MISTYROSE: Colour = Colour::from_argb(0xffff_e4e1);
/// The named colour `moccasin` (`0xffffe4b5`).
pub const MOCCASIN: Colour = Colour::from_argb(0xffff_e4b5);
/// The named colour `navajowhite` (`0xffffdead`).
pub const NAVAJOWHITE: Colour = Colour::from_argb(0xffff_dead);
/// The named colour `navy` (`0xff000080`).
pub const NAVY: Colour = Colour::from_argb(0xff00_0080);
/// The named colour `oldlace` (`0xfffdf5e6`).
pub const OLDLACE: Colour = Colour::from_argb(0xfffd_f5e6);
/// The named colour `olive` (`0xff808000`).
pub const OLIVE: Colour = Colour::from_argb(0xff80_8000);
/// The named colour `olivedrab` (`0xff6b8e23`).
pub const OLIVEDRAB: Colour = Colour::from_argb(0xff6b_8e23);
/// The named colour `orange` (`0xffffa500`).
pub const ORANGE: Colour = Colour::from_argb(0xffff_a500);
/// The named colour `orangered` (`0xffff4500`).
pub const ORANGERED: Colour = Colour::from_argb(0xffff_4500);
/// The named colour `orchid` (`0xffda70d6`).
pub const ORCHID: Colour = Colour::from_argb(0xffda_70d6);
/// The named colour `palegoldenrod` (`0xffeee8aa`).
pub const PALEGOLDENROD: Colour = Colour::from_argb(0xffee_e8aa);
/// The named colour `palegreen` (`0xff98fb98`).
pub const PALEGREEN: Colour = Colour::from_argb(0xff98_fb98);
/// The named colour `paleturquoise` (`0xffafeeee`).
pub const PALETURQUOISE: Colour = Colour::from_argb(0xffaf_eeee);
/// The named colour `palevioletred` (`0xffdb7093`).
pub const PALEVIOLETRED: Colour = Colour::from_argb(0xffdb_7093);
/// The named colour `papayawhip` (`0xffffefd5`).
pub const PAPAYAWHIP: Colour = Colour::from_argb(0xffff_efd5);
/// The named colour `peachpuff` (`0xffffdab9`).
pub const PEACHPUFF: Colour = Colour::from_argb(0xffff_dab9);
/// The named colour `peru` (`0xffcd853f`).
pub const PERU: Colour = Colour::from_argb(0xffcd_853f);
/// The named colour `pink` (`0xffffc0cb`).
pub const PINK: Colour = Colour::from_argb(0xffff_c0cb);
/// The named colour `plum` (`0xffdda0dd`).
pub const PLUM: Colour = Colour::from_argb(0xffdd_a0dd);
/// The named colour `powderblue` (`0xffb0e0e6`).
pub const POWDERBLUE: Colour = Colour::from_argb(0xffb0_e0e6);
/// The named colour `purple` (`0xff800080`).
pub const PURPLE: Colour = Colour::from_argb(0xff80_0080);
/// The named colour `rebeccapurple` (`0xff663399`).
pub const REBECCAPURPLE: Colour = Colour::from_argb(0xff66_3399);
/// The named colour `red` (`0xffff0000`).
pub const RED: Colour = Colour::from_argb(0xffff_0000);
/// The named colour `rosybrown` (`0xffbc8f8f`).
pub const ROSYBROWN: Colour = Colour::from_argb(0xffbc_8f8f);
/// The named colour `royalblue` (`0xff4169e1`).
pub const ROYALBLUE: Colour = Colour::from_argb(0xff41_69e1);
/// The named colour `saddlebrown` (`0xff8b4513`).
pub const SADDLEBROWN: Colour = Colour::from_argb(0xff8b_4513);
/// The named colour `salmon` (`0xfffa8072`).
pub const SALMON: Colour = Colour::from_argb(0xfffa_8072);
/// The named colour `sandybrown` (`0xfff4a460`).
pub const SANDYBROWN: Colour = Colour::from_argb(0xfff4_a460);
/// The named colour `seagreen` (`0xff2e8b57`).
pub const SEAGREEN: Colour = Colour::from_argb(0xff2e_8b57);
/// The named colour `seashell` (`0xfffff5ee`).
pub const SEASHELL: Colour = Colour::from_argb(0xffff_f5ee);
/// The named colour `sienna` (`0xffa0522d`).
pub const SIENNA: Colour = Colour::from_argb(0xffa0_522d);
/// The named colour `silver` (`0xffc0c0c0`).
pub const SILVER: Colour = Colour::from_argb(0xffc0_c0c0);
/// The named colour `skyblue` (`0xff87ceeb`).
pub const SKYBLUE: Colour = Colour::from_argb(0xff87_ceeb);
/// The named colour `slateblue` (`0xff6a5acd`).
pub const SLATEBLUE: Colour = Colour::from_argb(0xff6a_5acd);
/// The named colour `slategrey` (`0xff708090`).
pub const SLATEGREY: Colour = Colour::from_argb(0xff70_8090);
/// The named colour `snow` (`0xfffffafa`).
pub const SNOW: Colour = Colour::from_argb(0xffff_fafa);
/// The named colour `springgreen` (`0xff00ff7f`).
pub const SPRINGGREEN: Colour = Colour::from_argb(0xff00_ff7f);
/// The named colour `steelblue` (`0xff4682b4`).
pub const STEELBLUE: Colour = Colour::from_argb(0xff46_82b4);
/// The named colour `tan` (`0xffd2b48c`).
pub const TAN: Colour = Colour::from_argb(0xffd2_b48c);
/// The named colour `teal` (`0xff008080`).
pub const TEAL: Colour = Colour::from_argb(0xff00_8080);
/// The named colour `thistle` (`0xffd8bfd8`).
pub const THISTLE: Colour = Colour::from_argb(0xffd8_bfd8);
/// The named colour `tomato` (`0xffff6347`).
pub const TOMATO: Colour = Colour::from_argb(0xffff_6347);
/// The named colour `turquoise` (`0xff40e0d0`).
pub const TURQUOISE: Colour = Colour::from_argb(0xff40_e0d0);
/// The named colour `violet` (`0xffee82ee`).
pub const VIOLET: Colour = Colour::from_argb(0xffee_82ee);
/// The named colour `wheat` (`0xfff5deb3`).
pub const WHEAT: Colour = Colour::from_argb(0xfff5_deb3);
/// The named colour `white` (`0xffffffff`).
pub const WHITE: Colour = Colour::from_argb(0xffff_ffff);
/// The named colour `whitesmoke` (`0xfff5f5f5`).
pub const WHITESMOKE: Colour = Colour::from_argb(0xfff5_f5f5);
/// The named colour `yellow` (`0xffffff00`).
pub const YELLOW: Colour = Colour::from_argb(0xffff_ff00);
/// The named colour `yellowgreen` (`0xff9acd32`).
pub const YELLOWGREEN: Colour = Colour::from_argb(0xff9a_cd32);
/// Every named colour, in the order the `Colours` documentation lists them, as
/// `(name, colour)` pairs. Names use JUCE's lower-camel spelling (`transparentBlack`) or
/// all lower case.
/// ```
/// assert_eq!(syrp_gfx::colours::ALL.len(), 143);
/// ```
pub const ALL: [(&str, Colour); 143] = [
    ("transparentBlack", TRANSPARENT_BLACK),
    ("transparentWhite", TRANSPARENT_WHITE),
    ("aliceblue", ALICEBLUE),
    ("antiquewhite", ANTIQUEWHITE),
    ("aqua", AQUA),
    ("aquamarine", AQUAMARINE),
    ("azure", AZURE),
    ("beige", BEIGE),
    ("bisque", BISQUE),
    ("black", BLACK),
    ("blanchedalmond", BLANCHEDALMOND),
    ("blue", BLUE),
    ("blueviolet", BLUEVIOLET),
    ("brown", BROWN),
    ("burlywood", BURLYWOOD),
    ("cadetblue", CADETBLUE),
    ("chartreuse", CHARTREUSE),
    ("chocolate", CHOCOLATE),
    ("coral", CORAL),
    ("cornflowerblue", CORNFLOWERBLUE),
    ("cornsilk", CORNSILK),
    ("crimson", CRIMSON),
    ("cyan", CYAN),
    ("darkblue", DARKBLUE),
    ("darkcyan", DARKCYAN),
    ("darkgoldenrod", DARKGOLDENROD),
    ("darkgrey", DARKGREY),
    ("darkgreen", DARKGREEN),
    ("darkkhaki", DARKKHAKI),
    ("darkmagenta", DARKMAGENTA),
    ("darkolivegreen", DARKOLIVEGREEN),
    ("darkorange", DARKORANGE),
    ("darkorchid", DARKORCHID),
    ("darkred", DARKRED),
    ("darksalmon", DARKSALMON),
    ("darkseagreen", DARKSEAGREEN),
    ("darkslateblue", DARKSLATEBLUE),
    ("darkslategrey", DARKSLATEGREY),
    ("darkturquoise", DARKTURQUOISE),
    ("darkviolet", DARKVIOLET),
    ("deeppink", DEEPPINK),
    ("deepskyblue", DEEPSKYBLUE),
    ("dimgrey", DIMGREY),
    ("dodgerblue", DODGERBLUE),
    ("firebrick", FIREBRICK),
    ("floralwhite", FLORALWHITE),
    ("forestgreen", FORESTGREEN),
    ("fuchsia", FUCHSIA),
    ("gainsboro", GAINSBORO),
    ("ghostwhite", GHOSTWHITE),
    ("gold", GOLD),
    ("goldenrod", GOLDENROD),
    ("grey", GREY),
    ("green", GREEN),
    ("greenyellow", GREENYELLOW),
    ("honeydew", HONEYDEW),
    ("hotpink", HOTPINK),
    ("indianred", INDIANRED),
    ("indigo", INDIGO),
    ("ivory", IVORY),
    ("khaki", KHAKI),
    ("lavender", LAVENDER),
    ("lavenderblush", LAVENDERBLUSH),
    ("lawngreen", LAWNGREEN),
    ("lemonchiffon", LEMONCHIFFON),
    ("lightblue", LIGHTBLUE),
    ("lightcoral", LIGHTCORAL),
    ("lightcyan", LIGHTCYAN),
    ("lightgoldenrodyellow", LIGHTGOLDENRODYELLOW),
    ("lightgreen", LIGHTGREEN),
    ("lightgrey", LIGHTGREY),
    ("lightpink", LIGHTPINK),
    ("lightsalmon", LIGHTSALMON),
    ("lightseagreen", LIGHTSEAGREEN),
    ("lightskyblue", LIGHTSKYBLUE),
    ("lightslategrey", LIGHTSLATEGREY),
    ("lightsteelblue", LIGHTSTEELBLUE),
    ("lightyellow", LIGHTYELLOW),
    ("lime", LIME),
    ("limegreen", LIMEGREEN),
    ("linen", LINEN),
    ("magenta", MAGENTA),
    ("maroon", MAROON),
    ("mediumaquamarine", MEDIUMAQUAMARINE),
    ("mediumblue", MEDIUMBLUE),
    ("mediumorchid", MEDIUMORCHID),
    ("mediumpurple", MEDIUMPURPLE),
    ("mediumseagreen", MEDIUMSEAGREEN),
    ("mediumslateblue", MEDIUMSLATEBLUE),
    ("mediumspringgreen", MEDIUMSPRINGGREEN),
    ("mediumturquoise", MEDIUMTURQUOISE),
    ("mediumvioletred", MEDIUMVIOLETRED),
    ("midnightblue", MIDNIGHTBLUE),
    ("mintcream", MINTCREAM),
    ("mistyrose", MISTYROSE),
    ("moccasin", MOCCASIN),
    ("navajowhite", NAVAJOWHITE),
    ("navy", NAVY),
    ("oldlace", OLDLACE),
    ("olive", OLIVE),
    ("olivedrab", OLIVEDRAB),
    ("orange", ORANGE),
    ("orangered", ORANGERED),
    ("orchid", ORCHID),
    ("palegoldenrod", PALEGOLDENROD),
    ("palegreen", PALEGREEN),
    ("paleturquoise", PALETURQUOISE),
    ("palevioletred", PALEVIOLETRED),
    ("papayawhip", PAPAYAWHIP),
    ("peachpuff", PEACHPUFF),
    ("peru", PERU),
    ("pink", PINK),
    ("plum", PLUM),
    ("powderblue", POWDERBLUE),
    ("purple", PURPLE),
    ("rebeccapurple", REBECCAPURPLE),
    ("red", RED),
    ("rosybrown", ROSYBROWN),
    ("royalblue", ROYALBLUE),
    ("saddlebrown", SADDLEBROWN),
    ("salmon", SALMON),
    ("sandybrown", SANDYBROWN),
    ("seagreen", SEAGREEN),
    ("seashell", SEASHELL),
    ("sienna", SIENNA),
    ("silver", SILVER),
    ("skyblue", SKYBLUE),
    ("slateblue", SLATEBLUE),
    ("slategrey", SLATEGREY),
    ("snow", SNOW),
    ("springgreen", SPRINGGREEN),
    ("steelblue", STEELBLUE),
    ("tan", TAN),
    ("teal", TEAL),
    ("thistle", THISTLE),
    ("tomato", TOMATO),
    ("turquoise", TURQUOISE),
    ("violet", VIOLET),
    ("wheat", WHEAT),
    ("white", WHITE),
    ("whitesmoke", WHITESMOKE),
    ("yellow", YELLOW),
    ("yellowgreen", YELLOWGREEN),
];

/// Looks a name up, ignoring case. `None` when it is not a named colour.
/// ```
/// use syrp_gfx::colours;
/// assert_eq!(colours::find_by_name("TRANSPARENTBLACK"), Some(colours::TRANSPARENT_BLACK));
/// assert_eq!(colours::find_by_name("nope"), None);
/// ```
#[doc(alias = "findColourForName")]
pub fn find_by_name(name: &str) -> Option<Colour> {
    ALL.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|&(_, c)| c)
}
