// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The data side of plugin scanning (master plan §5.8): what a host knows about a plugin
//! before it loads it.
//!
//! - [`PluginDescription`]: one plugin as a scanner found it, with an identifier string for
//!   comparisons, a duplicate rule, conversion from the contract's `PluginDescriptor` and an XML form
//!   ([`PluginDescription::to_xml`]).
//! - [`KnownPluginList`]: the known plugins and a blacklist, with sorting, a folder tree for
//!   menus, change callbacks and XML persistence.
//!
//! - [`PluginFormatHandler`] and [`FormatManager`]: the trait the host crates implement for each
//!   format (VST3, CLAP ...), and the set of formats a host supports. With the `test-support`
//!   feature, `FakeFormat` is a scripted format for tests.
//!
//! Directory scanning and the scanner process are WP-2.3-13. Errors are [`PluginListError`], with codes `SYRP-PLUGIN-0100` to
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
#[cfg(feature = "test-support")]
mod fake;
mod format;
mod list;
mod tree;
mod xml;

pub use description::PluginDescription;
pub use error::PluginListError;
#[cfg(feature = "test-support")]
pub use fake::FakeFormat;
pub use format::{FormatManager, PluginFormatHandler};
pub use list::{KnownPluginList, SortMethod};
pub use syrp_error::Diagnostic;
pub use tree::PluginTree;
