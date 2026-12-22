// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The data side of plugin scanning (master plan §5.8): what a host knows about a plugin
//! before it loads it.
//!
//! - [`PluginDescription`]: one plugin as a scanner found it, with an identifier string for
//!   comparisons and an XML form for saving ([`PluginDescription::to_xml`]).
//!
//! The known-plugin list (WP-2.3-05 increment 2) and the format trait and manager (increment 3)
//! follow. Errors are [`PluginListError`], with codes `SYRP-PLUGIN-0100` to `0149`
//! (`errors/plugin.toml`).
//!
//! ```
//! use syrp_plugin_list::PluginDescription;
//! let d = PluginDescription::new("Gain", "VST3", "/plugins/gain.vst3").with_uid(7);
//! let again = PluginDescription::from_xml(&d.to_xml())?;
//! assert_eq!(again, d);
//! assert!(d.matches_identifier_string(&again.identifier_string()));
//! # Ok::<(), syrp_plugin_list::PluginListError>(())
//! ```

mod description;
mod error;
mod xml;

pub use description::PluginDescription;
pub use error::PluginListError;
pub use syrp_error::Diagnostic;
