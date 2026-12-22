// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Variation tables for test fonts.

use write_fonts::dump_table;
use write_fonts::tables::hvar::Hvar;
use write_fonts::tables::mvar::{Mvar, ValueRecord};
use write_fonts::tables::variations::ivs_builder::VariationStoreBuilder;
use write_fonts::tables::variations::{RegionAxisCoordinates, VariationRegion};
use write_fonts::types::{F2Dot14, MajorMinor, Tag};

use super::TestFont;

/// A region of the test font's `wght` axis with its peak at the maximum.
fn bold() -> VariationRegion {
    let axis = |peak: f32| {
        let [zero, peak] = [0.0, peak].map(F2Dot14::from_f32);
        RegionAxisCoordinates::new(zero, peak, peak)
    };
    VariationRegion::new(vec![axis(1.0), axis(0.0)])
}

impl TestFont {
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
