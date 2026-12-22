// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FallbackResolver`]: which typeface draws which part of a text.

use std::collections::HashMap;
use std::ops::Range;

use icu_properties::props::{DefaultIgnorableCodePoint, EmojiPresentation, Script};
use icu_properties::{CodePointMapData, CodePointSetData, PropertyNamesShort};
use icu_segmenter::GraphemeClusterSegmenter;

use crate::{Font, FontMatch, FontTag, Typeface};

/// Asks for the text form of the character before it.
const TEXT_SELECTOR: char = '\u{FE0E}';
/// Asks for the emoji form of the character before it.
const EMOJI_SELECTOR: char = '\u{FE0F}';

/// Chooses the typefaces for a text whose characters are not all in one font.
///
/// ```no_run
/// use syrp_text::{FallbackResolver, Font, FontOptions};
/// let font = Font::new(FontOptions::new().with_fallbacks(["Noto Sans JP"]));
/// for (range, found) in FallbackResolver::resolve(&font, "Tempo テンポ", Some("ja")) {
///     println!("bytes {range:?} use {}", found.typeface().family());
/// }
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct FallbackResolver;

impl FallbackResolver {
    /// Splits `text` into runs of bytes, in order and without gaps, each with the typeface to
    /// draw it with.
    ///
    /// Each grapheme cluster (what a reader sees as one character) stays whole, and goes to the
    /// first typeface that has all of its characters:
    ///
    /// 1. the font's own typeface;
    /// 2. the families of [`FontOptions::with_fallbacks`](crate::FontOptions::with_fallbacks),
    ///    in order;
    /// 3. the families for the cluster's script and `locale`: those of
    ///    [`FontCollection::set_script_fallback`](crate::FontCollection::set_script_fallback),
    ///    then the system's. The [emoji family](crate::DefaultFamily::Emoji) comes before them
    ///    for a cluster to be shown as emoji, and after them for any other;
    /// 4. the font's own typeface again, which draws its missing-glyph box.
    ///
    /// Line breaks, joiners and other invisible characters need no glyph, and stay with the text
    /// before them. Punctuation and other characters shared between scripts count as the script of the text
    /// before them, or after them at the start. Neighbouring clusters with the same typeface
    /// are one run.
    ///
    /// Each typeface comes with the settings to draw it with, when it is variable: those that
    /// give the font's style, and those of
    /// [`FontOptions::with_variation`](crate::FontOptions::with_variation) for the axes it has.
    ///
    /// With fallback turned off in the font's options, everything is one run of the font's own
    /// typeface. `locale` is a language tag such as `ja` or `zh-TW`, and tells apart languages
    /// that share a script.
    ///
    /// The result is empty for an empty text, and for a font without a
    /// [`typeface`](Font::typeface).
    /// ```
    /// use syrp_text::{FallbackResolver, Font, FontOptions};
    /// let font = Font::new(FontOptions::new());
    /// assert_eq!(FallbackResolver::resolve(&font, "", None).count(), 0);
    /// ```
    #[doc(alias = "findSuitableFontForText")]
    pub fn resolve(
        font: &Font,
        text: &str,
        locale: Option<&str>,
    ) -> impl Iterator<Item = (Range<usize>, FontMatch)> + use<> {
        runs(font, text, locale).into_iter()
    }
}

fn runs(font: &Font, text: &str, locale: Option<&str>) -> Vec<(Range<usize>, FontMatch)> {
    if text.is_empty() {
        return Vec::new();
    }
    let Some(primary) = font.found() else {
        return Vec::new();
    };
    // The usual case needs no segmentation.
    if !font.options().fallback_enabled() || covers(primary.typeface(), text) {
        return vec![(0..text.len(), primary.clone())];
    }

    let mut candidates = Candidates::new(font, locale);
    let mut runs: Vec<(Range<usize>, FontMatch)> = Vec::new();
    let mut script = first_script(text);
    let mut start = 0;
    for end in GraphemeClusterSegmenter::new().segment_str(text).skip(1) {
        let cluster = &text[start..end];
        script = first_script(cluster).or(script);
        let invisible = !cluster.chars().any(is_visible);
        let current = runs.last().map(|(_, face)| face.clone());
        let face = match current {
            Some(face) if invisible => face,
            _ if covers(primary.typeface(), cluster) => primary.clone(),
            _ => (candidates.find(cluster, script).unwrap_or(primary)).clone(),
        };
        match runs.last_mut() {
            Some((range, last)) if *last == face => range.end = end,
            _ => runs.push((start..end, face)),
        }
        start = end;
    }
    runs
}

/// The faces of steps 2 and 3, looked up when first needed and kept for the rest of the text.
struct Candidates<'a> {
    font: &'a Font,
    locale: Option<&'a str>,
    preferred: Option<Vec<FontMatch>>,
    scripts: HashMap<Script, Vec<FontMatch>>,
    emoji: Option<Option<FontMatch>>,
}

impl<'a> Candidates<'a> {
    fn new(font: &'a Font, locale: Option<&'a str>) -> Self {
        Candidates {
            font,
            locale,
            preferred: None,
            scripts: HashMap::new(),
            emoji: None,
        }
    }

    fn find(&mut self, cluster: &str, script: Option<Script>) -> Option<&FontMatch> {
        let (font, locale) = (self.font, self.locale);
        let (fonts, style) = (font.collection(), font.fallback_style());
        let preferred = self.preferred.get_or_insert_with(|| {
            let names = font.options().fallbacks().iter();
            let found = names.filter_map(|name| fonts.find(name, style));
            found.map(|found| font.varied(found)).collect()
        });
        let script = script.unwrap_or(Script::Common);
        let scripted = self.scripts.entry(script).or_insert_with(|| {
            let found = fonts.script_faces(script_tag(script), locale, style);
            found.into_iter().map(|found| font.varied(found)).collect()
        });
        let emoji = (self.emoji)
            .get_or_insert_with(|| fonts.emoji_face(style).map(|found| font.varied(found)));

        let (before, after) = if is_emoji(cluster) {
            (emoji.as_ref(), None)
        } else {
            (None, emoji.as_ref())
        };
        (preferred.iter().chain(before).chain(scripted.iter()))
            .chain(after)
            .find(|found| covers(found.typeface(), cluster))
    }
}

/// Whether `face` has a glyph for every character of `text` that needs one.
fn covers(face: &Typeface, text: &str) -> bool {
    let mut visible = text.chars().filter(|c| is_visible(*c));
    visible.all(|c| face.glyph_for_char(c).is_some())
}

/// Whether a font must have the character: not for line breaks and other controls, nor for
/// joiners, selectors and other characters that Unicode says to ignore when drawing.
pub(crate) fn is_visible(c: char) -> bool {
    !c.is_control() && !CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}

/// The script of the first character that belongs to one.
pub(crate) fn first_script(text: &str) -> Option<Script> {
    let scripts = CodePointMapData::<Script>::new();
    (text.chars().map(|c| scripts.get(c))).find(|script| {
        !matches!(
            *script,
            Script::Common | Script::Inherited | Script::Unknown
        )
    })
}

/// The ISO 15924 code of a script.
pub(crate) fn script_tag(script: Script) -> FontTag {
    let name = PropertyNamesShort::<Script>::new().get(script);
    let tag = name.and_then(|name| name.as_bytes().try_into().ok());
    FontTag::new(tag.unwrap_or(b"Zyyy"))
}

/// Whether a cluster is shown as an emoji rather than as text.
fn is_emoji(cluster: &str) -> bool {
    let shown_as_emoji = CodePointSetData::new::<EmojiPresentation>();
    !cluster.contains(TEXT_SELECTOR)
        && (cluster.contains(EMOJI_SELECTOR) || cluster.chars().any(|c| shown_as_emoji.contains(c)))
}
