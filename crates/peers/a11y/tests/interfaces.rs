//! B2: values, text, tables and cells.

use syrp_a11y::ValueRange;

#[test]
fn b2_ranges_must_make_sense() {
    assert!(ValueRange::new(0.0, 0.0, 0.0).is_some());
    for (min, max, step) in [(1.0, 0.0, 0.1), (0.0, 1.0, -0.1), (0.0, f64::INFINITY, 0.1)] {
        assert!(ValueRange::new(min, max, step).is_none());
    }
}
