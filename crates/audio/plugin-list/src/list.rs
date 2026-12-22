// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `KnownPluginList`: the plugins a host knows about, plus its blacklist.

use std::cmp::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

use syrp_var::XmlElement;

use crate::PluginListError;
use crate::description::PluginDescription;
use crate::tree::{self, PluginTree};

/// The tag name of a saved list.
const LIST_TAG: &str = "KNOWNPLUGINS";
/// The tag name of a blacklist entry in a saved list.
const BLACKLIST_TAG: &str = "BLACKLISTED";

type Callback = Arc<Mutex<Box<dyn FnMut() + Send>>>;

/// How [`KnownPluginList::sort`] and [`KnownPluginList::create_tree`] order plugins.
///
/// Text comparisons ignore case. Plugins that compare equal keep their current order, and
/// `forwards = false` reverses the comparison, not the list, so ties still keep their order.
///
/// ```
/// use syrp_plugin_list::SortMethod;
/// assert_ne!(SortMethod::Category, SortMethod::Format);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SortMethod {
    /// By plugin name (Syrp's choice for the default order).
    DefaultOrder,
    /// By category text.
    Category,
    /// By manufacturer name.
    Manufacturer,
    /// By format name.
    Format,
    /// By the folder the plugin's file is in, compared as text.
    FolderHierarchy,
    /// By when the description was last refreshed, newest first when forwards (Syrp's choice:
    /// a description has no last-used time, so the scan time stands in for it).
    MostRecentlyUsed,
}

#[derive(Default)]
struct Inner {
    types: Vec<PluginDescription>,
    blacklist: Vec<String>,
    callbacks: Vec<Callback>,
}

/// The plugins a host knows about and the files it has blacklisted.
///
/// It can be shared between threads: every method takes `&self` and locks an internal mutex, so
/// a scanner thread can add types while the message thread reads them. Change callbacks run on
/// the thread that made the change, after the lock is released, so a callback may call back into
/// the list. A change made from inside a callback notifies the other callbacks but not the one
/// that is running; and if another thread is running a callback at that moment, that callback
/// is skipped for this change too (it is told about the change that started it).
///
/// ```
/// use syrp_plugin_list::{KnownPluginList, PluginDescription};
/// let list = KnownPluginList::new();
/// assert!(list.add_type(PluginDescription::new("Gain", "VST3", "/p/gain.vst3").with_uid(1)));
/// assert_eq!(list.num_types(), 1);
/// assert!(list.is_listed_or_blacklisted("/p/gain.vst3", "VST3"));
/// ```
#[derive(Default)]
pub struct KnownPluginList {
    inner: Mutex<Inner>,
}

fn ci(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

fn compare(a: &PluginDescription, b: &PluginDescription, method: SortMethod) -> Ordering {
    let folder = |d: &PluginDescription| tree::folder_components(d.file_or_identifier()).join("/");
    match method {
        SortMethod::DefaultOrder => ci(a.name(), b.name()),
        SortMethod::Category => ci(a.category(), b.category()),
        SortMethod::Manufacturer => ci(a.manufacturer(), b.manufacturer()),
        SortMethod::Format => ci(a.format_name(), b.format_name()),
        SortMethod::FolderHierarchy => ci(&folder(a), &folder(b)),
        SortMethod::MostRecentlyUsed => b.last_info_update_time().cmp(&a.last_info_update_time()),
    }
}

/// Indices of `types` in the order `method` gives.
fn sorted_indices(types: &[PluginDescription], method: SortMethod, forwards: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..types.len()).collect();
    order.sort_by(|&a, &b| {
        let o = compare(&types[a], &types[b], method);
        if forwards { o } else { o.reverse() }
    });
    order
}

impl KnownPluginList {
    /// An empty list.
    ///
    /// ```
    /// assert_eq!(syrp_plugin_list::KnownPluginList::new().num_types(), 0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `change` under the lock; if it returns true, runs the change callbacks after
    /// releasing the lock. Returns what `change` returned.
    fn mutate(&self, change: impl FnOnce(&mut Inner) -> bool) -> bool {
        let callbacks = {
            let mut inner = self.lock();
            if !change(&mut inner) {
                return false;
            }
            inner.callbacks.clone()
        };
        for callback in callbacks {
            // A callback that is already running on this thread (because it changed the list
            // itself) is skipped, so it cannot block on its own lock.
            let mut callback = match callback.try_lock() {
                Ok(guard) => guard,
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(TryLockError::WouldBlock) => continue,
            };
            (*callback)();
        }
        true
    }

    /// Registers a callback that runs once for every call that changed the list or its
    /// blacklist, on the thread that made the call.
    ///
    /// ```
    /// use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// let count = Arc::new(AtomicUsize::new(0));
    /// let seen = Arc::clone(&count);
    /// list.on_change(Box::new(move || { seen.fetch_add(1, Ordering::SeqCst); }));
    /// list.add_type(PluginDescription::new("A", "VST3", "a"));
    /// list.add_type(PluginDescription::new("A", "VST3", "a")); // nothing changed
    /// assert_eq!(count.load(Ordering::SeqCst), 1);
    /// ```
    pub fn on_change(&self, callback: Box<dyn FnMut() + Send>) {
        self.lock().callbacks.push(Arc::new(Mutex::new(callback)));
    }

    /// A copy of the known plugins, in list order.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("A", "VST3", "a"));
    /// assert_eq!(list.types()[0].name(), "A");
    /// ```
    #[must_use]
    pub fn types(&self) -> Vec<PluginDescription> {
        self.lock().types.clone()
    }

    /// How many plugins are known.
    ///
    /// ```
    /// assert_eq!(syrp_plugin_list::KnownPluginList::new().num_types(), 0);
    /// ```
    #[must_use]
    pub fn num_types(&self) -> usize {
        self.lock().types.len()
    }

    /// Adds a plugin. If the list already has one that
    /// [`is_duplicate_of`](PluginDescription::is_duplicate_of) it, that entry is replaced in
    /// place. Returns whether anything changed: false when the list already held an equal
    /// description.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// let d = PluginDescription::new("A", "VST3", "a").with_uid(1);
    /// assert!(list.add_type(d.clone()));
    /// assert!(!list.add_type(d.clone()));
    /// assert!(list.add_type(d.with_version("2")));
    /// assert_eq!(list.num_types(), 1);
    /// ```
    pub fn add_type(&self, description: PluginDescription) -> bool {
        self.mutate(|inner| {
            match inner
                .types
                .iter_mut()
                .find(|t| t.is_duplicate_of(&description))
            {
                Some(existing) if *existing == description => false,
                Some(existing) => {
                    *existing = description;
                    true
                }
                None => {
                    inner.types.push(description);
                    true
                }
            }
        })
    }

    /// Removes every plugin that is a duplicate of `description`. Returns whether any was removed.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// let d = PluginDescription::new("A", "VST3", "a");
    /// list.add_type(d.clone());
    /// assert!(list.remove_type(&d));
    /// assert!(!list.remove_type(&d));
    /// ```
    pub fn remove_type(&self, description: &PluginDescription) -> bool {
        self.mutate(|inner| {
            let before = inner.types.len();
            inner.types.retain(|t| !t.is_duplicate_of(description));
            inner.types.len() != before
        })
    }

    /// Removes every plugin; the blacklist is kept. Returns whether there was any.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("A", "VST3", "a"));
    /// assert!(list.clear());
    /// assert_eq!(list.num_types(), 0);
    /// ```
    pub fn clear(&self) -> bool {
        self.mutate(|inner| {
            let had = !inner.types.is_empty();
            inner.types.clear();
            had
        })
    }

    /// The first plugin whose file or identifier is exactly `file_or_identifier`.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("A", "VST3", "/p/a.vst3"));
    /// assert!(list.type_for_file("/p/a.vst3").is_some());
    /// assert!(list.type_for_file("/p/b.vst3").is_none());
    /// ```
    #[must_use]
    pub fn type_for_file(&self, file_or_identifier: &str) -> Option<PluginDescription> {
        let inner = self.lock();
        inner
            .types
            .iter()
            .find(|t| t.file_or_identifier() == file_or_identifier)
            .cloned()
    }

    /// The plugin whose [`identifier_string`](PluginDescription::identifier_string) is `identifier`.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// let d = PluginDescription::new("A", "VST3", "a");
    /// list.add_type(d.clone());
    /// assert_eq!(list.type_for_identifier_string(&d.identifier_string()), Some(d));
    /// ```
    #[must_use]
    pub fn type_for_identifier_string(&self, identifier: &str) -> Option<PluginDescription> {
        let inner = self.lock();
        inner
            .types
            .iter()
            .find(|t| t.matches_identifier_string(identifier))
            .cloned()
    }

    /// Whether a plugin with this file or identifier and this format name is in the list, or
    /// the file or identifier is blacklisted (in any format). A scanner uses it to skip files
    /// it has seen.
    ///
    /// ```
    /// use syrp_plugin_list::KnownPluginList;
    /// let list = KnownPluginList::new();
    /// assert!(!list.is_listed_or_blacklisted("/p/bad.vst3", "VST3"));
    /// list.add_to_blacklist("/p/bad.vst3");
    /// assert!(list.is_listed_or_blacklisted("/p/bad.vst3", "VST3"));
    /// ```
    #[must_use]
    pub fn is_listed_or_blacklisted(&self, file_or_identifier: &str, format_name: &str) -> bool {
        let inner = self.lock();
        inner.blacklist.iter().any(|f| f == file_or_identifier)
            || inner.types.iter().any(|t| {
                t.file_or_identifier() == file_or_identifier && t.format_name() == format_name
            })
    }

    /// Blacklists a file or identifier. Returns false if it already was.
    ///
    /// ```
    /// let list = syrp_plugin_list::KnownPluginList::new();
    /// assert!(list.add_to_blacklist("/p/bad"));
    /// assert!(!list.add_to_blacklist("/p/bad"));
    /// ```
    pub fn add_to_blacklist(&self, file_or_identifier: &str) -> bool {
        self.mutate(|inner| {
            let new = !inner.blacklist.iter().any(|f| f == file_or_identifier);
            if new {
                inner.blacklist.push(file_or_identifier.to_owned());
            }
            new
        })
    }

    /// Removes a file or identifier from the blacklist. Returns whether it was there.
    ///
    /// ```
    /// let list = syrp_plugin_list::KnownPluginList::new();
    /// list.add_to_blacklist("/p/bad");
    /// assert!(list.remove_from_blacklist("/p/bad"));
    /// assert!(!list.remove_from_blacklist("/p/bad"));
    /// ```
    pub fn remove_from_blacklist(&self, file_or_identifier: &str) -> bool {
        self.mutate(|inner| {
            let before = inner.blacklist.len();
            inner.blacklist.retain(|f| f != file_or_identifier);
            inner.blacklist.len() != before
        })
    }

    /// Empties the blacklist. Returns whether it had entries.
    ///
    /// ```
    /// let list = syrp_plugin_list::KnownPluginList::new();
    /// list.add_to_blacklist("/p/bad");
    /// assert!(list.clear_blacklist());
    /// assert!(list.blacklisted_files().is_empty());
    /// ```
    pub fn clear_blacklist(&self) -> bool {
        self.mutate(|inner| {
            let had = !inner.blacklist.is_empty();
            inner.blacklist.clear();
            had
        })
    }

    /// A copy of the blacklisted files and identifiers, in the order they were added.
    ///
    /// ```
    /// let list = syrp_plugin_list::KnownPluginList::new();
    /// list.add_to_blacklist("b");
    /// list.add_to_blacklist("a");
    /// assert_eq!(list.blacklisted_files(), ["b", "a"]);
    /// ```
    #[must_use]
    pub fn blacklisted_files(&self) -> Vec<String> {
        self.lock().blacklist.clone()
    }

    /// Sorts the list by `method`; see [`SortMethod`] for the rules. Returns whether the order
    /// changed.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription, SortMethod};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("b", "VST3", "b"));
    /// list.add_type(PluginDescription::new("A", "VST3", "a"));
    /// assert!(list.sort(SortMethod::DefaultOrder, true));
    /// assert_eq!(list.types()[0].name(), "A");
    /// assert!(!list.sort(SortMethod::DefaultOrder, true));
    /// ```
    pub fn sort(&self, method: SortMethod, forwards: bool) -> bool {
        self.mutate(|inner| {
            let order = sorted_indices(&inner.types, method, forwards);
            if order.iter().enumerate().all(|(i, &o)| i == o) {
                return false;
            }
            inner.types = order.iter().map(|&i| inner.types[i].clone()).collect();
            true
        })
    }

    /// Groups the plugins into folders for a menu, in the order of `method` (forwards). The list
    /// itself is not changed, and the tree's indices refer to [`types`](Self::types) as it is now.
    ///
    /// For [`SortMethod::Category`], [`Manufacturer`](SortMethod::Manufacturer) and
    /// [`Format`](SortMethod::Format) there is one folder per distinct value (`Unknown` when it
    /// is empty); for [`FolderHierarchy`](SortMethod::FolderHierarchy) the folders nest as the
    /// plugin's path does; the other methods give a flat list in the root.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription, SortMethod};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("A", "VST3", "/x/y/a.vst3"));
    /// let tree = list.create_tree(SortMethod::FolderHierarchy);
    /// assert_eq!(tree.sub_folders()[0].name(), "x");
    /// assert_eq!(tree.sub_folders()[0].sub_folders()[0].plugin_indices(), [0]);
    /// ```
    #[must_use]
    pub fn create_tree(&self, method: SortMethod) -> PluginTree {
        let inner = self.lock();
        let order = sorted_indices(&inner.types, method, true);
        tree::build(&inner.types, &order, method)
    }

    /// The list and its blacklist as XML: a `KNOWNPLUGINS` element holding one `PLUGIN` child
    /// per type (see [`PluginDescription::to_xml`]) in list order, then one `BLACKLISTED` child
    /// per blacklist entry with the text in its `file` attribute.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("A", "VST3", "a"));
    /// list.add_to_blacklist("bad");
    /// let xml = list.create_xml();
    /// assert_eq!((xml.tag_name(), xml.num_children()), ("KNOWNPLUGINS", 2));
    /// ```
    #[must_use]
    pub fn create_xml(&self) -> XmlElement {
        let inner = self.lock();
        let mut xml = XmlElement::new(LIST_TAG).expect("KNOWNPLUGINS is a valid tag name");
        for t in &inner.types {
            xml.add_child_element(t.to_xml());
        }
        for file in &inner.blacklist {
            let mut entry =
                XmlElement::new(BLACKLIST_TAG).expect("BLACKLISTED is a valid tag name");
            entry
                .set_attribute("file", file.as_str())
                .expect("`file` is a valid attribute name");
            xml.add_child_element(entry);
        }
        xml
    }

    /// Replaces the types and the blacklist with those in `xml`, as [`create_xml`](Self::create_xml)
    /// writes them. Children of other kinds are ignored, repeated blacklist entries are kept
    /// once, and a plugin element is read as it is (duplicates are not merged).
    ///
    /// If the root is not `KNOWNPLUGINS` ([`PluginListError::UnexpectedElement`]) or a plugin
    /// child cannot be read (the errors of [`PluginDescription::from_xml`]), nothing changes.
    /// Returns whether the list changed.
    ///
    /// ```
    /// use syrp_plugin_list::{KnownPluginList, PluginDescription};
    /// let list = KnownPluginList::new();
    /// list.add_type(PluginDescription::new("A", "VST3", "a"));
    /// let copy = KnownPluginList::new();
    /// assert!(copy.recreate_from_xml(&list.create_xml())?);
    /// assert!(copy == list);
    /// # Ok::<(), syrp_plugin_list::PluginListError>(())
    /// ```
    pub fn recreate_from_xml(&self, xml: &XmlElement) -> Result<bool, PluginListError> {
        if !xml.has_tag_name(LIST_TAG) {
            return Err(PluginListError::UnexpectedElement {
                expected: LIST_TAG,
                found: xml.tag_name().to_owned(),
            });
        }
        let mut types = Vec::new();
        let mut blacklist: Vec<String> = Vec::new();
        for child in xml.child_elements() {
            if child.has_tag_name("PLUGIN") {
                types.push(PluginDescription::from_xml(child)?);
            } else if child.has_tag_name(BLACKLIST_TAG) {
                let file = child.string_attribute_or("file", "").to_owned();
                if !blacklist.contains(&file) {
                    blacklist.push(file);
                }
            }
        }
        Ok(self.mutate(|inner| {
            if inner.types == types && inner.blacklist == blacklist {
                return false;
            }
            inner.types = types;
            inner.blacklist = blacklist;
            true
        }))
    }
}

/// Two lists are equal when they hold the same types in the same order and the same blacklist
/// in the same order. Callbacks are not compared.
impl PartialEq for KnownPluginList {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        // Copy one side out and release its lock before locking the other, so two threads
        // comparing a == b and b == a cannot wait on each other.
        let (types, blacklist) = {
            let a = self.lock();
            (a.types.clone(), a.blacklist.clone())
        };
        let b = other.lock();
        b.types == types && b.blacklist == blacklist
    }
}

impl Eq for KnownPluginList {}

impl std::fmt::Debug for KnownPluginList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.lock();
        f.debug_struct("KnownPluginList")
            .field("types", &inner.types)
            .field("blacklist", &inner.blacklist)
            .finish_non_exhaustive()
    }
}
