// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Layout and variation tables for test fonts.

use write_fonts::dump_table;
use write_fonts::tables::gpos::builders::{
    AnchorBuilder, MarkToBaseBuilder, PairPosBuilder, ValueRecordBuilder,
};
use write_fonts::tables::gpos::{Gpos, PositionLookup};
use write_fonts::tables::gsub::{
    Gsub, Ligature, LigatureSet, LigatureSubstFormat1, MultipleSubstFormat1, Sequence, SingleSubst,
    SubstitutionLookup,
};
use write_fonts::tables::hvar::Hvar;
use write_fonts::tables::layout::builders::Builder;
use write_fonts::tables::layout::{
    Feature, FeatureList, FeatureRecord, LangSys, Lookup, LookupFlag, LookupList, Script,
    ScriptList, ScriptRecord,
};
use write_fonts::tables::mvar::{Mvar, ValueRecord};
use write_fonts::tables::variations::ivs_builder::VariationStoreBuilder;
use write_fonts::tables::variations::{RegionAxisCoordinates, VariationRegion};
use write_fonts::types::{F2Dot14, GlyphId16, MajorMinor, Tag};

use super::TestFont;

pub fn gid(glyph: u16) -> GlyphId16 {
    GlyphId16::new(glyph)
}

/// Glyph `from` becomes glyph `to`.
pub fn single(from: u16, to: u16) -> SubstitutionLookup {
    let subst = SingleSubst::format_2([gid(from)].into_iter().collect(), vec![gid(to)]);
    SubstitutionLookup::Single(Lookup::new(LookupFlag::empty(), vec![subst]))
}

/// Glyphs `from` become the one glyph `to`.
pub fn ligature(from: &[u16], to: u16) -> SubstitutionLookup {
    let rest = from[1..].iter().map(|glyph| gid(*glyph)).collect();
    let set = LigatureSet::new(vec![Ligature::new(gid(to), rest)]);
    let subst = LigatureSubstFormat1::new([gid(from[0])].into_iter().collect(), vec![set]);
    SubstitutionLookup::Ligature(Lookup::new(LookupFlag::empty(), vec![subst.into()]))
}

/// Every glyph `glyph` becomes two of itself.
pub fn doubled(glyph: u16) -> SubstitutionLookup {
    let sequence = Sequence::new(vec![gid(glyph), gid(glyph)]);
    let subst = MultipleSubstFormat1::new([gid(glyph)].into_iter().collect(), vec![sequence]);
    SubstitutionLookup::Multiple(Lookup::new(LookupFlag::empty(), vec![subst.into()]))
}

/// Glyph `first` before glyph `second` is `by` units wider.
pub fn kerning(first: u16, second: u16, by: i16) -> PositionLookup {
    let mut pairs = PairPosBuilder::default();
    let by = ValueRecordBuilder::new().with_x_advance(by);
    pairs.insert_pair(gid(first), by, gid(second), ValueRecordBuilder::new());
    let pairs = pairs.build(&mut VariationStoreBuilder::new(0));
    PositionLookup::Pair(Lookup::new(LookupFlag::empty(), pairs))
}

/// Point `mark_at` of glyph `mark` goes on point `base_at` of glyph `base`.
pub fn attached(mark: u16, mark_at: (i16, i16), base: u16, base_at: (i16, i16)) -> PositionLookup {
    let mut marks = MarkToBaseBuilder::default();
    let anchor = |(x, y)| AnchorBuilder::new(x, y);
    marks
        .insert_mark(gid(mark), "top", anchor(mark_at))
        .unwrap();
    marks.insert_base(gid(base), "top", anchor(base_at));
    let marks = marks.build(&mut VariationStoreBuilder::new(0));
    let marks = marks.into_iter().map(Into::into).collect();
    PositionLookup::MarkToBase(Lookup::new(LookupFlag::empty(), marks))
}

/// The features of a table for the default script, given the feature of each lookup.
fn features(tags: &[&[u8; 4]]) -> (ScriptList, FeatureList) {
    let mut start = 0;
    let records: Vec<_> = (tags.chunk_by(|a, b| a == b))
        .map(|same| {
            let lookups = (start..start + same.len() as u16).collect();
            start += same.len() as u16;
            FeatureRecord::new(Tag::new(same[0]), Feature::new(None, lookups))
        })
        .collect();
    let indices = (0..records.len() as u16).collect();
    let script = Script::new(Some(LangSys::new(indices)), vec![]);
    (
        ScriptList::new(vec![ScriptRecord::new(Tag::new(b"DFLT"), script)]),
        FeatureList::new(records),
    )
}

/// A region of the test font's `wght` axis with its peak at the maximum.
fn bold() -> VariationRegion {
    let axis = |peak: f32| {
        let [zero, peak] = [0.0, peak].map(F2Dot14::from_f32);
        RegionAxisCoordinates::new(zero, peak, peak)
    };
    VariationRegion::new(vec![axis(1.0), axis(0.0)])
}

impl TestFont {
    /// Adds glyph substitutions, each under its feature. Sorted by tag.
    pub fn substitutions(mut self, lookups: Vec<(&[u8; 4], SubstitutionLookup)>) -> Self {
        let (tags, lookups): (Vec<_>, Vec<_>) = lookups.into_iter().unzip();
        let (scripts, features) = features(&tags);
        let gsub = Gsub::new(scripts, features, LookupList::new(lookups));
        self.tables.push((*b"GSUB", dump_table(&gsub).unwrap()));
        self
    }

    /// Adds glyph positioning, each under its feature. Sorted by tag.
    pub fn positions(mut self, lookups: Vec<(&[u8; 4], PositionLookup)>) -> Self {
        let (tags, lookups): (Vec<_>, Vec<_>) = lookups.into_iter().unzip();
        let (scripts, features) = features(&tags);
        let gpos = Gpos::new(scripts, features, LookupList::new(lookups));
        self.tables.push((*b"GPOS", dump_table(&gpos).unwrap()));
        self
    }

    /// Makes the font variable, with every advance `by` units wider at `wght` 900.
    pub fn wider_when_bold(mut self, by: i16) -> Self {
        self.variable = true;
        let mut store = VariationStoreBuilder::new_with_implicit_indices(2);
        for _ in 0..=self.chars.len() {
            store.add_deltas(vec![(bold(), by)]);
        }
        let hvar = Hvar::new(store.build().0, None, None, None);
        self.tables.push((*b"HVAR", dump_table(&hvar).unwrap()));
        self
    }

    /// Makes the font variable, with these `MVAR` values changed at `wght` 900. Sorted by tag.
    pub fn metrics_when_bold(mut self, changes: &[(&[u8; 4], i16)]) -> Self {
        self.variable = true;
        let mut store = VariationStoreBuilder::new_with_implicit_indices(2);
        for (_, by) in changes {
            store.add_deltas(vec![(bold(), *by)]);
        }
        let tags = changes.iter().zip(0..);
        let records = tags.map(|((tag, _), index)| ValueRecord::new(Tag::new(tag), 0, index));
        let store = Some(store.build().0);
        let mvar = Mvar::new(MajorMinor::VERSION_1_0, store, records.collect());
        self.tables.push((*b"MVAR", dump_table(&mvar).unwrap()));
        self
    }
}
