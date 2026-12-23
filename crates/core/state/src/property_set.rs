//! [`PropertySet`]: a thread-safe, ordered set of string properties.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use syrp_var::{TextFormat, Var, XmlDocument, XmlElement};

use crate::{StateError, StateErrorKind};

const PROPERTY_TAG: &str = "property";
const NAME: &str = "name";
const VALUE: &str = "value";

/// Keys and values in order.
pub(crate) type Pairs = Vec<(String, String)>;

/// The text [`PropertySet::set_value`] stores for a value.
///
/// Numbers and `bool` are written as [`Var::to_text`] writes them, and an [`XmlElement`] as
/// single-line XML without a header.
///
/// ```
/// use syrp_state::PropertyText;
/// assert_eq!(PropertyText::from(0.5).as_str(), "0.5");
/// assert_eq!(PropertyText::from("a b").as_str(), "a b");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PropertyText(String);

impl PropertyText {
    /// The text.
    ///
    /// ```
    /// assert_eq!(syrp_state::PropertyText::from(-3).as_str(), "-3");
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for PropertyText {
    fn from(text: &str) -> Self {
        Self(text.to_owned())
    }
}

impl From<&String> for PropertyText {
    fn from(text: &String) -> Self {
        Self(text.clone())
    }
}

impl From<String> for PropertyText {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl From<i32> for PropertyText {
    fn from(value: i32) -> Self {
        Self(Var::from(value).to_text())
    }
}

impl From<i64> for PropertyText {
    fn from(value: i64) -> Self {
        Self(Var::from(value).to_text())
    }
}

impl From<f64> for PropertyText {
    fn from(value: f64) -> Self {
        Self(Var::from(value).to_text())
    }
}

impl From<bool> for PropertyText {
    fn from(value: bool) -> Self {
        Self(Var::from(value).to_text())
    }
}

impl From<&XmlElement> for PropertyText {
    fn from(xml: &XmlElement) -> Self {
        Self(xml.to_string(&TextFormat::new().single_line().without_header()))
    }
}

/// Keys and values in insertion order, with an index from each folded key to its position.
#[derive(Clone, Default)]
struct Entries {
    ignore_case: bool,
    list: Pairs,
    index: HashMap<String, usize>,
}

impl Entries {
    fn new(ignore_case: bool) -> Self {
        Self {
            ignore_case,
            ..Self::default()
        }
    }

    fn fold(&self, key: &str) -> String {
        if self.ignore_case {
            key.to_lowercase()
        } else {
            key.to_owned()
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        if self.ignore_case {
            self.index.get(&key.to_lowercase()).copied()
        } else {
            self.index.get(key).copied()
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.position(key).map(|at| self.list[at].1.as_str())
    }

    /// Returns whether anything changed. An existing key keeps its place and spelling.
    fn set(&mut self, key: &str, value: String) -> bool {
        if key.is_empty() {
            return false;
        }
        if let Some(at) = self.position(key) {
            let old = &mut self.list[at].1;
            let changed = *old != value;
            *old = value;
            return changed;
        }
        self.index.insert(self.fold(key), self.list.len());
        self.list.push((key.to_owned(), value));
        true
    }

    /// Returns whether anything changed.
    fn replace(&mut self, pairs: Pairs) -> bool {
        let mut next = Self::new(self.ignore_case);
        for (key, value) in pairs {
            next.set(&key, value);
        }
        let changed = self.list != next.list;
        *self = next;
        changed
    }

    fn remove(&mut self, key: &str) -> bool {
        let Some(at) = self.index.remove(&self.fold(key)) else {
            return false;
        };
        self.list.remove(at);
        for index in self.index.values_mut().filter(|i| **i > at) {
            *index -= 1;
        }
        true
    }
}

type Callback = Arc<dyn Fn(&PropertySet) + Send + Sync>;

struct State {
    entries: Entries,
    fallback: Option<Arc<PropertySet>>,
    callback: Option<Callback>,
}

/// A thread-safe set of named string values, such as an application's settings.
///
/// Values are stored as text, in the order their keys were first set. The typed readers convert
/// that text by the table in the [`syrp_var`] crate documentation, so `"12px"` reads as the
/// integer 12 and `"yes"` as `false`.
///
/// Every method takes `&self` and locks internally, so one set can be shared between threads
/// in an [`Arc`]. The change callback runs after the lock is released, on the thread that made
/// the change, so it may use the set.
///
/// A key must not be empty: setting an empty key does nothing (Syrp's choice, as is
/// everything below that is marked so).
///
/// # XML layout
/// [`create_xml`](Self::create_xml) makes one `property` element for each value, in order. This
/// layout is Syrp's own; files written by JUCE need a separate reader.
///
/// ```xml
/// <settings>
///   <property name="gain" value="0.5"/>
/// </settings>
/// ```
///
/// ```
/// use syrp_state::PropertySet;
/// let set = PropertySet::new(false);
/// set.set_value("gain", 0.5);
/// set.set_value("name", "Lead");
/// assert_eq!(set.double_value("gain", 1.0), 0.5);
/// assert_eq!(set.value("name").as_deref(), Some("Lead"));
/// assert_eq!(set.int_value("voices", 8), 8);
/// ```
#[doc(alias = "juce::PropertySet")]
pub struct PropertySet {
    state: RwLock<State>,
    /// Told of each change before the callback; set once by the owning `PropertiesFile`.
    hook: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl PropertySet {
    /// An empty set. With `ignore_case_of_key_names`, keys that differ only in case are the
    /// same key, by Unicode lowercase; the spelling first used is kept.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(true);
    /// set.set_value("Gain", 1);
    /// assert!(set.contains_key("GAIN"));
    /// ```
    #[must_use]
    pub fn new(ignore_case_of_key_names: bool) -> Self {
        Self::with_entries(Entries::new(ignore_case_of_key_names))
    }

    fn with_entries(entries: Entries) -> Self {
        Self {
            state: RwLock::new(State {
                entries,
                fallback: None,
                callback: None,
            }),
            hook: OnceLock::new(),
        }
    }

    fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.state.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn write<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.state.write().unwrap_or_else(PoisonError::into_inner))
    }

    /// Changes the entries, then runs the hook and the callback, with no lock held, if `f`
    /// returns `true`.
    fn change(&self, f: impl FnOnce(&mut Entries) -> bool) -> bool {
        let changed = self.write(|state| f(&mut state.entries));
        if changed {
            if let Some(hook) = self.hook.get() {
                hook();
            }
            self.run_callback();
        }
        changed
    }

    pub(crate) fn run_callback(&self) {
        if let Some(callback) = self.read(|state| state.callback.clone()) {
            callback(self);
        }
    }

    /// Has no effect after the first call.
    pub(crate) fn set_change_hook(&self, hook: impl Fn() + Send + Sync + 'static) {
        let _ = self.hook.set(Box::new(hook));
    }

    /// Replaces every value, runs neither the hook nor the callback, and returns whether anything
    /// changed. The keys must have passed [`check_keys`].
    pub(crate) fn replace_quietly(&self, pairs: Pairs) -> bool {
        self.write(|state| state.entries.replace(pairs))
    }

    /// The value of `key`, from this set or else from its fallback sets.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// assert_eq!(set.value("gain"), None);
    /// ```
    #[doc(alias = "getValue")]
    #[must_use]
    pub fn value(&self, key: &str) -> Option<String> {
        let look = |set: &Self| {
            set.read(|s| match s.entries.get(key) {
                Some(value) => Ok(value.to_owned()),
                None => Err(s.fallback.clone()),
            })
        };
        let mut result = look(self);
        // Each set is asked once, so sets that fall back to each other cannot loop.
        let mut seen: Vec<Arc<Self>> = Vec::new();
        loop {
            match result {
                Ok(value) => return Some(value),
                Err(Some(next))
                    if !std::ptr::eq(&*next, self)
                        && !seen.iter().any(|s| Arc::ptr_eq(s, &next)) =>
                {
                    result = look(&next);
                    seen.push(next);
                }
                Err(_) => return None,
            }
        }
    }

    /// Like [`value`](Self::value), with a default for a missing key.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// assert_eq!(set.value_or("theme", "dark"), "dark");
    /// ```
    #[must_use]
    pub fn value_or(&self, key: &str, default: &str) -> String {
        self.value(key).unwrap_or_else(|| default.to_owned())
    }

    /// The value of `key` as an integer, or `default` if the key is missing.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_value("width", "640 px");
    /// assert_eq!(set.int_value("width", 0), 640);
    /// ```
    #[doc(alias = "getIntValue")]
    #[must_use]
    pub fn int_value(&self, key: &str, default: i32) -> i32 {
        self.value(key).map_or(default, |v| Var::from(v).as_i32())
    }

    /// The value of `key` as a number, or `default` if the key is missing.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_value("gain", "-1.5e1 dB");
    /// assert_eq!(set.double_value("gain", 0.0), -15.0);
    /// ```
    #[doc(alias = "getDoubleValue")]
    #[must_use]
    pub fn double_value(&self, key: &str, default: f64) -> f64 {
        self.value(key).map_or(default, |v| Var::from(v).as_f64())
    }

    /// The value of `key` as a `bool`, or `default` if the key is missing. Non-zero numbers and
    /// `true` in any case are `true`; other text is `false`.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_value("on", "1");
    /// assert!(set.bool_value("on", false));
    /// ```
    #[doc(alias = "getBoolValue")]
    #[must_use]
    pub fn bool_value(&self, key: &str, default: bool) -> bool {
        self.value(key).map_or(default, |v| Var::from(v).as_bool())
    }

    /// The value of `key` parsed as XML, or `None` if it is missing or is not valid XML. With the
    /// `juce-compat` feature, names may also start with a digit or `-`, as JUCE writes them (see
    /// [`XmlDocument::allow_juce_names`]).
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_value("window", "<window w=\"640\"/>");
    /// assert_eq!(set.xml_value("window").unwrap().int_attribute("w", 0), 640);
    /// ```
    #[doc(alias = "getXmlValue")]
    #[must_use]
    pub fn xml_value(&self, key: &str) -> Option<XmlElement> {
        XmlDocument::new(&self.value(key)?)
            .allow_juce_names(cfg!(feature = "juce-compat"))
            .document_element()
            .ok()
    }

    /// Sets `key` to a string, number, `bool` or `&XmlElement`, and returns whether that changed
    /// the set. Setting the value a key already has is not a change (Syrp's choice).
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// assert!(set.set_value("voices", 8));
    /// assert!(!set.set_value("voices", "8"));
    /// ```
    #[doc(alias = "setValue")]
    pub fn set_value(&self, key: &str, value: impl Into<PropertyText>) -> bool {
        let PropertyText(text) = value.into();
        self.change(|entries| entries.set(key, text))
    }

    /// Copies every value of `source`, not of its fallback, into this set. Other keys are kept.
    /// The callback runs once.
    ///
    /// ```
    /// use syrp_state::PropertySet;
    /// let (a, b) = (PropertySet::new(false), PropertySet::new(false));
    /// (a.set_value("x", 1), b.set_value("y", 2));
    /// a.add_all_properties_from(&b);
    /// assert_eq!(a.all_properties().len(), 2);
    /// ```
    #[doc(alias = "addAllPropertiesFrom")]
    pub fn add_all_properties_from(&self, source: &Self) -> bool {
        // Copied out first, so the two locks are never held together.
        let properties = source.all_properties();
        self.change(|entries| {
            let mut changed = false;
            for (key, value) in properties {
                changed |= entries.set(&key, value);
            }
            changed
        })
    }

    /// Removes `key` from this set, and returns whether it was there. A fallback set is not
    /// changed, so its value for the key shows again.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_value("gain", 1);
    /// assert!(set.remove_value("gain"));
    /// ```
    #[doc(alias = "removeValue")]
    pub fn remove_value(&self, key: &str) -> bool {
        self.change(|entries| entries.remove(key))
    }

    /// Whether this set, not its fallback, has `key`.
    ///
    /// ```
    /// assert!(!syrp_state::PropertySet::new(false).contains_key("gain"));
    /// ```
    #[doc(alias = "containsKey")]
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.read(|s| s.entries.position(key).is_some())
    }

    /// Removes every value, and returns whether there were any.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_value("gain", 1);
    /// set.clear();
    /// assert!(set.all_properties().is_empty());
    /// ```
    pub fn clear(&self) -> bool {
        self.change(|entries| {
            let changed = !entries.list.is_empty();
            *entries = Entries::new(entries.ignore_case);
            changed
        })
    }

    /// A copy of this set's keys and values, in insertion order.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// (set.set_value("b", 1), set.set_value("a", 2));
    /// let expected = [("b".to_owned(), "1".to_owned()), ("a".to_owned(), "2".to_owned())];
    /// assert_eq!(set.all_properties(), expected);
    /// ```
    #[doc(alias = "getAllProperties")]
    #[must_use]
    pub fn all_properties(&self) -> Vec<(String, String)> {
        self.read(|s| s.entries.list.clone())
    }

    /// Sets, or with `None` removes, the set that is asked for keys this one does not have. The
    /// fallback may have its own. Each set in the chain is asked once, so a cycle is harmless to
    /// readers, but sets in a cycle keep each other alive until one fallback is removed.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use syrp_state::PropertySet;
    /// let defaults = Arc::new(PropertySet::new(false));
    /// defaults.set_value("theme", "dark");
    /// let user = PropertySet::new(false);
    /// user.set_fallback(Some(defaults));
    /// assert_eq!(user.value_or("theme", "light"), "dark");
    /// ```
    #[doc(alias = "setFallbackPropertySet")]
    pub fn set_fallback(&self, fallback: Option<Arc<Self>>) {
        // Dropped outside the lock: it may be the last handle.
        let old = self.write(|s| std::mem::replace(&mut s.fallback, fallback));
        drop(old);
    }

    /// The set that is asked for missing keys.
    ///
    /// ```
    /// assert!(syrp_state::PropertySet::new(false).fallback().is_none());
    /// ```
    #[doc(alias = "getFallbackPropertySet")]
    #[must_use]
    pub fn fallback(&self) -> Option<Arc<Self>> {
        self.read(|s| s.fallback.clone())
    }

    /// Sets a function to call after each change to this set, in place of any earlier one. It
    /// runs on the thread that made the change, with no lock held. Changes made by several
    /// threads at once can run it at the same time, and it can already see a later change than
    /// its own.
    ///
    /// ```
    /// let set = syrp_state::PropertySet::new(false);
    /// set.set_change_callback(|set| println!("{:?}", set.all_properties()));
    /// set.set_value("gain", 1);
    /// ```
    #[doc(alias = "propertyChanged")]
    pub fn set_change_callback(&self, callback: impl Fn(&Self) + Send + Sync + 'static) {
        self.replace_callback(Some(Arc::new(callback)));
    }

    /// Removes the function set by [`set_change_callback`](Self::set_change_callback).
    ///
    /// ```
    /// syrp_state::PropertySet::new(false).remove_change_callback();
    /// ```
    pub fn remove_change_callback(&self) {
        self.replace_callback(None);
    }

    fn replace_callback(&self, callback: Option<Callback>) {
        let old = self.write(|s| std::mem::replace(&mut s.callback, callback));
        drop(old);
    }

    /// This set's values, without its fallback's, as an element named `tag`. See the
    /// [type documentation](Self#xml-layout) for the layout.
    ///
    /// # Errors
    /// `SYRP-STATE-0008` if `tag` is not a valid XML name.
    ///
    /// ```
    /// use syrp_state::PropertySet;
    /// let set = PropertySet::new(false);
    /// set.set_value("gain", 0.5);
    /// let copy = PropertySet::new(false);
    /// copy.restore_from_xml(&set.create_xml("settings")?)?;
    /// assert_eq!(copy.double_value("gain", 0.0), 0.5);
    /// # Ok::<(), syrp_state::StateError>(())
    /// ```
    #[doc(alias = "createXml")]
    pub fn create_xml(&self, tag: &str) -> Result<XmlElement, StateError> {
        pairs_to_xml(&self.all_properties(), tag)
    }

    /// Replaces this set's values with those [`create_xml`](Self::create_xml) stored. The tag of
    /// `xml` itself may be anything. If this set ignores case and the stored one did not, the last
    /// of the values whose keys now match wins.
    ///
    /// # Errors
    /// `SYRP-STATE-0023`, leaving the set as it was, if `xml` holds anything that `create_xml`
    /// does not write: other elements or attributes, text, an empty name or the same name twice.
    ///
    /// ```
    /// use syrp_state::{PropertySet, StateErrorKind};
    /// let xml = syrp_var::XmlDocument::parse("<settings><other/></settings>")?;
    /// let err = PropertySet::new(false).restore_from_xml(&xml).unwrap_err();
    /// assert_eq!(err.kind(), StateErrorKind::InvalidProperties);
    /// # Ok::<(), syrp_var::VarError>(())
    /// ```
    #[doc(alias = "restoreFromXml")]
    pub fn restore_from_xml(&self, xml: &XmlElement) -> Result<(), StateError> {
        let pairs = pairs_from_xml(xml)?;
        check_keys(&pairs)?;
        self.change(|entries| entries.replace(pairs));
        Ok(())
    }
}

/// See the layout in the [`PropertySet`] documentation.
pub(crate) fn pairs_to_xml(pairs: &Pairs, tag: &str) -> Result<XmlElement, StateError> {
    let invalid = |_| StateError::new(StateErrorKind::InvalidXmlName);
    let mut root = XmlElement::new(tag).map_err(invalid)?;
    for (key, value) in pairs {
        let child = root
            .create_new_child_element(PROPERTY_TAG)
            .map_err(invalid)?;
        child.set_attribute(NAME, key).map_err(invalid)?;
        child.set_attribute(VALUE, value).map_err(invalid)?;
    }
    Ok(root)
}

pub(crate) fn pairs_from_xml(xml: &XmlElement) -> Result<Pairs, StateError> {
    let invalid = StateError::new(StateErrorKind::InvalidProperties);
    if xml.num_attributes() != 0 {
        return Err(invalid);
    }
    let mut pairs = Pairs::new();
    for child in xml.children() {
        let child = child.as_element().ok_or(invalid)?;
        let name = child.string_attribute(NAME).ok_or(invalid)?;
        let value = child.string_attribute(VALUE).ok_or(invalid)?;
        if !child.has_tag_name(PROPERTY_TAG)
            || child.num_attributes() != 2
            || child.num_children() != 0
        {
            return Err(invalid);
        }
        pairs.push((name.to_owned(), value.to_owned()));
    }
    Ok(pairs)
}

/// Fails if a key is empty or repeated, which no stored set can have.
pub(crate) fn check_keys(pairs: &Pairs) -> Result<(), StateError> {
    let mut keys = HashSet::with_capacity(pairs.len());
    if pairs
        .iter()
        .all(|(key, _)| !key.is_empty() && keys.insert(key.as_str()))
    {
        Ok(())
    } else {
        Err(StateError::new(StateErrorKind::InvalidProperties))
    }
}

/// An empty set whose keys are case-sensitive.
impl Default for PropertySet {
    fn default() -> Self {
        Self::new(false)
    }
}

/// Copies the values, the key-case rule and the fallback, but not the change callback (Syrp's
/// choice).
impl Clone for PropertySet {
    fn clone(&self) -> Self {
        let (entries, fallback) = self.read(|s| (s.entries.clone(), s.fallback.clone()));
        let copy = Self::with_entries(entries);
        copy.set_fallback(fallback);
        copy
    }
}

/// Prints how many values there are, not the values, which may be private.
impl fmt::Debug for PropertySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.read(|s| {
            f.debug_struct("PropertySet")
                .field("len", &s.entries.list.len())
                .field("ignore_case_of_key_names", &s.entries.ignore_case)
                .finish_non_exhaustive()
        })
    }
}
