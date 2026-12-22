// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The data side of plugin scanning (master plan §5.8): what a host knows about a plugin
//! before it loads it.
//!
//! - [`PluginDescription`]: one plugin as a scanner found it, with an identifier string for
//!   comparisons, a duplicate rule, conversion from the contract's `PluginDescriptor` and an XML form
//!   ([`PluginDescription::to_xml`]).
//!
//! The known-plugin list and the format trait and manager follow in later
//! increments of WP-2.3-05. Errors are [`PluginListError`], with codes `SYRP-PLUGIN-0100` to
//! `0149` (`errors/plugin.toml`).
//!
//! ```
//! use syrp_plugin_list::PluginDescription;
//! let d = PluginDescription::new("Gain", "VST3", "/plugins/gain.vst3").with_uid(7);
//! let rescanned = d.clone().with_version("1.1");
//! assert!(d.is_duplicate_of(&rescanned));
//! assert!(d.matches_identifier_string(&rescanned.identifier_string()));
//! ```

mod description;
mod error;
mod xml;

pub use description::PluginDescription;
pub use error::PluginListError;
pub use syrp_error::Diagnostic;
