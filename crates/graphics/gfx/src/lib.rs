// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Syrp 2D graphics, layer L3 (master plan §4.6 and §5.7): the colour and fill layer over the
//! frozen [`syrp_gfx_api`] contract.
//!
//! - [`colours`]: the named colours of JUCE's `Colours` namespace.
//!
//! ```
//! use syrp_gfx::colours;
//! assert_eq!(colours::find_by_name("red"), Some(colours::RED));
//! ```

pub mod colours;
