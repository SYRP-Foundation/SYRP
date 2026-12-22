// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `PluginTree`: the known plugins grouped into folders, for menus.

use crate::SortMethod;
use crate::description::PluginDescription;

/// A folder of plugins: its name, its sub-folders and the plugins directly inside it.
///
/// Plugins are given as indices into the list's types (as [`KnownPluginList::types`] returns
/// them), so a menu can keep the index and look the description up later. The root folder has an
/// empty name.
///
/// ```
/// use syrp_plugin_list::{KnownPluginList, PluginDescription, SortMethod};
/// let list = KnownPluginList::new();
/// list.add_type(PluginDescription::new("Gain", "VST3", "/p/gain.vst3").with_manufacturer("Acme"));
/// let tree = list.create_tree(SortMethod::Manufacturer);
/// assert_eq!(tree.sub_folders()[0].name(), "Acme");
/// assert_eq!(tree.sub_folders()[0].plugin_indices(), [0]);
/// ```
///
/// [`KnownPluginList::types`]: crate::KnownPluginList::types
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginTree {
    name: String,
    folders: Vec<PluginTree>,
    plugins: Vec<usize>,
}

impl PluginTree {
    /// The folder's name; empty for the root.
    ///
    /// ```
    /// assert_eq!(syrp_plugin_list::PluginTree::default().name(), "");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The sub-folders, in sorted order.
    ///
    /// ```
    /// assert!(syrp_plugin_list::PluginTree::default().sub_folders().is_empty());
    /// ```
    #[must_use]
    pub fn sub_folders(&self) -> &[PluginTree] {
        &self.folders
    }

    /// The plugins directly in this folder, as indices into the list, in sorted order.
    ///
    /// ```
    /// assert!(syrp_plugin_list::PluginTree::default().plugin_indices().is_empty());
    /// ```
    #[must_use]
    pub fn plugin_indices(&self) -> &[usize] {
        &self.plugins
    }

    fn folder_mut(&mut self, name: &str) -> &mut PluginTree {
        let at = match self.folders.iter().position(|f| f.name == name) {
            Some(at) => at,
            None => {
                self.folders.push(PluginTree {
                    name: name.to_owned(),
                    ..PluginTree::default()
                });
                self.folders.len() - 1
            }
        };
        &mut self.folders[at]
    }
}

/// The directory part of a plugin's file or identifier, split into components at `/` and `\`.
pub(crate) fn folder_components(file_or_identifier: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = file_or_identifier
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    parts.pop();
    parts
}

/// The folder path a plugin sits under for `method`.
fn path_for(d: &PluginDescription, method: SortMethod) -> Vec<String> {
    let or_unknown = |s: &str| {
        if s.is_empty() {
            "Unknown".to_owned()
        } else {
            s.to_owned()
        }
    };
    match method {
        SortMethod::Category => vec![or_unknown(d.category())],
        SortMethod::Manufacturer => vec![or_unknown(d.manufacturer())],
        SortMethod::Format => vec![or_unknown(d.format_name())],
        SortMethod::FolderHierarchy => folder_components(d.file_or_identifier())
            .into_iter()
            .map(str::to_owned)
            .collect(),
        SortMethod::DefaultOrder | SortMethod::MostRecentlyUsed => Vec::new(),
    }
}

/// Builds the tree for `types` visited in `order` (indices into `types`).
pub(crate) fn build(
    types: &[PluginDescription],
    order: &[usize],
    method: SortMethod,
) -> PluginTree {
    let mut root = PluginTree::default();
    for &index in order {
        let mut folder = &mut root;
        for name in path_for(&types[index], method) {
            folder = folder.folder_mut(&name);
        }
        folder.plugins.push(index);
    }
    root
}
