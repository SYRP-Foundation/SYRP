// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FontCollection`]: the installed fonts, and fonts an application brings itself.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::{fmt, io};

use fontique::{
    Blob, Collection, CollectionOptions, FallbackKey, FamilyInfo, FontInfo, GenericFamily,
    Language, Script, SourceCache, SourceKind,
};

use crate::style::StyleRequest;
use crate::{FontTag, FontVariation, TextError, Typeface};

/// The families that stand for "whatever this system uses for this job".
///
/// ```
/// use syrp_text::DefaultFamily;
/// assert_eq!(DefaultFamily::Monospaced.placeholder(), "monospace");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum DefaultFamily {
    /// The family used when nothing else is asked for.
    SansSerif,
    /// A family with serifs.
    Serif,
    /// A family whose characters all have the same width.
    Monospaced,
    /// The family of the system's own menus and dialogs.
    SystemUi,
    /// The family for emoji, which fallback looks in.
    Emoji,
}

impl DefaultFamily {
    const ALL: [Self; 5] = [
        Self::SansSerif,
        Self::Serif,
        Self::Monospaced,
        Self::SystemUi,
        Self::Emoji,
    ];

    /// A name that can be used wherever a family name is asked for, and means this default. It
    /// is not the name of a real family: [`FontCollection::default_family`] gives that. The
    /// names are the generic families of CSS.
    /// ```
    /// use syrp_text::DefaultFamily;
    /// assert_eq!(DefaultFamily::SansSerif.placeholder(), "sans-serif");
    /// ```
    #[doc(alias = "getDefaultSansSerifFontName")]
    #[doc(alias = "getDefaultSerifFontName")]
    #[doc(alias = "getDefaultMonospacedFontName")]
    #[doc(alias = "getSystemUIFontName")]
    pub const fn placeholder(self) -> &'static str {
        match self {
            Self::SansSerif => "sans-serif",
            Self::Serif => "serif",
            Self::Monospaced => "monospace",
            Self::SystemUi => "system-ui",
            Self::Emoji => "emoji",
        }
    }

    fn from_placeholder(name: &str) -> Option<Self> {
        (Self::ALL.into_iter()).find(|kind| kind.placeholder().eq_ignore_ascii_case(name))
    }

    fn generic(self) -> GenericFamily {
        match self {
            Self::SansSerif => GenericFamily::SansSerif,
            Self::Serif => GenericFamily::Serif,
            Self::Monospaced => GenericFamily::Monospace,
            Self::SystemUi => GenericFamily::SystemUi,
            Self::Emoji => GenericFamily::Emoji,
        }
    }

    /// Families that come before the system's own answer. JUCE documents Verdana as its
    /// default sans-serif font on Windows.
    fn preferred(self) -> &'static [&'static str] {
        match self {
            Self::SansSerif if cfg!(windows) => &["Verdana"],
            _ => &[],
        }
    }
}

/// A typeface found by family and style, with the axis settings that give it that style.
///
/// ```
/// use syrp_text::FontCollection;
/// let fonts = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
/// assert!(fonts.find("Any", "Bold").is_none());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontMatch {
    typeface: Typeface,
    variations: Vec<FontVariation>,
}

impl FontMatch {
    pub(crate) fn new(typeface: Typeface, variations: Vec<FontVariation>) -> Self {
        FontMatch {
            typeface,
            variations,
        }
    }

    /// The typeface.
    /// ```
    /// # fn f(found: &syrp_text::FontMatch) {
    /// println!("{}", found.typeface().family());
    /// # }
    /// ```
    pub fn typeface(&self) -> &Typeface {
        &self.typeface
    }

    /// The settings to draw a variable typeface with, sorted by tag and without
    /// settings that equal the default. Empty when the typeface has the style already.
    /// ```
    /// use syrp_text::GlyphId;
    /// # fn f(found: &syrp_text::FontMatch) {
    /// let path = found.typeface().glyph_outline(GlyphId::new(4), 16.0, found.variations());
    /// # }
    /// ```
    pub fn variations(&self) -> &[FontVariation] {
        &self.variations
    }
}

/// A set of font families to look fonts up in: the fonts installed on this computer, fonts
/// given as data, or both.
///
/// A collection is a shared handle: clones see the same fonts, and it can be used from any
/// thread. The first lookup in a system collection lists every installed font, which can take
/// a noticeable time, so call [`preload`](Self::preload) when the application starts. Any
/// lookup made meanwhile waits for it. The list is kept until [`rescan`](Self::rescan).
///
/// Family names are matched without regard to case.
///
/// ```no_run
/// use syrp_text::FontCollection;
/// let fonts = FontCollection::system();
/// for family in fonts.typeface_names() {
///     println!("{family}: {}", fonts.typeface_styles(&family).join(", "));
/// }
/// ```
#[derive(Clone)]
pub struct FontCollection(Arc<Mutex<State>>);

struct State {
    system: bool,
    /// Fonts given as data, in the order they were given.
    registered: Vec<Blob<u8>>,
    defaults: HashMap<DefaultFamily, String>,
    /// Fallback families the application chose, by script and lower-case locale.
    fallbacks: HashMap<(FontTag, Option<String>), Vec<String>>,
    /// Every face handed out, so that one face is always the same `Typeface`. `None` marks a
    /// file that could not be loaded.
    faces: HashMap<FaceKey, Option<Typeface>>,
    fonts: Option<Fonts>,
}

struct Fonts {
    collection: Collection,
    sources: SourceCache,
    /// The sorted names, once they have been asked for.
    names: Option<Vec<String>>,
}

/// Where a face comes from. It outlives a rescan, unlike fontique's own ids.
#[derive(Clone, PartialEq, Eq, Hash)]
enum FaceKey {
    File(Arc<Path>, u32),
    Data(u64, u32),
}

impl FontCollection {
    /// The fonts installed on this computer. Every call returns the same collection, so fonts
    /// added to it with [`register`](Self::register) are seen by the whole process. This does
    /// not list the fonts yet.
    /// ```
    /// use syrp_text::FontCollection;
    /// assert_eq!(FontCollection::system(), FontCollection::system());
    /// ```
    pub fn system() -> Self {
        static SYSTEM: OnceLock<FontCollection> = OnceLock::new();
        SYSTEM.get_or_init(|| Self::new(true)).clone()
    }

    /// Only the given fonts, with no access to the installed ones. The same fonts always give
    /// the same results, which makes this the collection for tests and golden images.
    ///
    /// # Errors
    /// The errors of [`Typeface::from_bytes`], for the first font that cannot be loaded.
    ///
    /// ```no_run
    /// use syrp_text::FontCollection;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let fonts = FontCollection::from_fonts([std::fs::read("Inter.ttf")?])?;
    /// assert_eq!(fonts.typeface_names(), ["Inter"]);
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_fonts<D>(fonts: impl IntoIterator<Item = D>) -> Result<Self, TextError>
    where
        D: AsRef<[u8]> + Send + Sync + 'static,
    {
        let collection = Self::new(false);
        for data in fonts {
            collection.register(data)?;
        }
        Ok(collection)
    }

    fn new(system: bool) -> Self {
        FontCollection(Arc::new(Mutex::new(State {
            system,
            registered: Vec::new(),
            defaults: HashMap::new(),
            fallbacks: HashMap::new(),
            faces: HashMap::new(),
            fonts: None,
        })))
    }

    /// Adds every face of a font file to the collection and returns them. They can then be
    /// found by family name, before an installed family of the same name. A face without a
    /// family name can only be used through the returned handle.
    ///
    /// # Errors
    /// The errors of [`Typeface::from_bytes`]. The collection is then unchanged.
    ///
    /// ```no_run
    /// use syrp_text::FontCollection;
    /// # fn main() -> Result<(), syrp_text::TextError> {
    /// # static INTER: &[u8] = &[];
    /// let faces = FontCollection::system().register(INTER)?;
    /// println!("added {}", faces[0].family());
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias = "createSystemTypefaceFor")]
    pub fn register(
        &self,
        data: impl AsRef<[u8]> + Send + Sync + 'static,
    ) -> Result<Vec<Typeface>, TextError> {
        let blob = Blob::new(Arc::new(data));
        let count = Typeface::face_count(blob.as_ref())?;
        let faces = (0..count)
            .map(|index| Typeface::from_bytes(blob.clone(), index))
            .collect::<Result<Vec<_>, _>>()?;

        let mut state = self.lock();
        for (index, face) in (0..).zip(&faces) {
            let key = FaceKey::Data(blob.id(), index);
            state.faces.insert(key, Some(face.clone()));
        }
        if let Some(fonts) = &mut state.fonts {
            fonts.collection.register_fonts(blob.clone(), None);
            fonts.names = None;
        }
        state.registered.push(blob);
        Ok(faces)
    }

    /// Lists the fonts on a new thread, so that later lookups do not wait. Join the returned
    /// handle to know when it is done, and always before unloading a plugin.
    ///
    /// # Errors
    /// The system's error when it cannot start a thread.
    ///
    /// ```no_run
    /// let ready = syrp_text::FontCollection::system().preload()?;
    /// // ...open the window...
    /// ready.join().expect("font listing does not panic");
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn preload(&self) -> io::Result<JoinHandle<()>> {
        let collection = self.clone();
        std::thread::Builder::new()
            .name("syrp-fonts".to_owned())
            .spawn(move || {
                collection.lock().family_names();
            })
    }

    /// Lists the fonts again, to pick up fonts installed or removed since. Runs on the calling
    /// thread. Registered fonts and defaults stay, and typefaces already handed out stay valid.
    /// ```no_run
    /// syrp_text::FontCollection::system().rescan();
    /// ```
    pub fn rescan(&self) {
        let mut state = self.lock();
        state.fonts = None;
        state.faces.retain(|_, face| face.is_some());
        state.family_names();
    }

    /// The names of all families, sorted, without duplicates. A family that the system knows by
    /// several names is listed once, but can be found by any of them.
    /// ```
    /// use syrp_text::FontCollection;
    /// let fonts = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    /// assert!(fonts.typeface_names().is_empty());
    /// ```
    #[doc(alias = "findAllTypefaceNames")]
    pub fn typeface_names(&self) -> Vec<String> {
        self.lock().family_names().to_vec()
    }

    /// The styles of a family, sorted, without duplicates: those of its faces and the named
    /// instances of its variable faces. Empty for an unknown family.
    /// ```
    /// use syrp_text::FontCollection;
    /// let fonts = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    /// assert!(fonts.typeface_styles("Inter").is_empty());
    /// ```
    #[doc(alias = "findAllTypefaceStyles")]
    pub fn typeface_styles(&self, family: &str) -> Vec<String> {
        let mut state = self.lock();
        let Some(family) = state.family(family) else {
            return Vec::new();
        };
        let mut styles = BTreeSet::new();
        for font in family.fonts() {
            if let Some(face) = state.face(font) {
                styles.insert(face.style().to_owned());
                styles.extend(face.instances().iter().map(|(name, _)| name.clone()));
            }
        }
        styles.into_iter().collect()
    }

    /// The real family name behind a default, or `None` when the collection is empty.
    ///
    /// This is the family set with [`set_default_family`](Self::set_default_family), else the
    /// system's own choice (Verdana for sans-serif on Windows, as in JUCE). Without either,
    /// the sans-serif default is the first registered family, or the first by name, and the
    /// other defaults are the sans-serif one.
    /// ```no_run
    /// use syrp_text::{DefaultFamily, FontCollection};
    /// let mono = FontCollection::system().default_family(DefaultFamily::Monospaced);
    /// ```
    pub fn default_family(&self, kind: DefaultFamily) -> Option<String> {
        let family = self.lock().default_family(kind)?;
        Some(family.name().to_owned())
    }

    /// Makes `family` the default of this kind.
    ///
    /// # Errors
    /// [`TextError::NoSuchFamily`] when the collection has no such family.
    ///
    /// ```no_run
    /// use syrp_text::{DefaultFamily, FontCollection};
    /// # fn main() -> Result<(), syrp_text::TextError> {
    /// FontCollection::system().set_default_family(DefaultFamily::SansSerif, "Inter")?;
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias = "setDefaultSansSerifTypefaceName")]
    pub fn set_default_family(&self, kind: DefaultFamily, family: &str) -> Result<(), TextError> {
        let mut state = self.lock();
        match state.named_family(family) {
            Some(found) => {
                state.defaults.insert(kind, found.name().to_owned());
                Ok(())
            }
            None => Err(TextError::NoSuchFamily {
                family: family.to_owned(),
            }),
        }
    }

    /// Sets the families that [`FallbackResolver`](crate::FallbackResolver) tries for a script
    /// before the system's own choice, in order. An empty list goes back to the system's
    /// choice alone.
    ///
    /// `script` is an ISO 15924 code such as `Grek` or `Hani`. With a `locale` such as `ja` or
    /// `zh-Hant` the list is for text in that locale only. Text in `zh-Hant-TW` uses the list for
    /// that, else the ones for `zh-Hant` and `zh`, else the one without a locale.
    ///
    /// # Errors
    /// [`TextError::NoSuchFamily`] for the first family the collection does not have. Nothing
    /// is then changed.
    ///
    /// ```no_run
    /// use syrp_text::{FontCollection, FontTag};
    /// # fn main() -> Result<(), syrp_text::TextError> {
    /// let han = FontTag::new(b"Hani");
    /// FontCollection::system().set_script_fallback(han, Some("ja"), &["Noto Sans JP"])?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_script_fallback(
        &self,
        script: FontTag,
        locale: Option<&str>,
        families: &[&str],
    ) -> Result<(), TextError> {
        let mut state = self.lock();
        for name in families {
            if state.family(name).is_none() {
                return Err(TextError::NoSuchFamily {
                    family: (*name).to_owned(),
                });
            }
        }
        let key = (script, locale.map(locale_key));
        let families = families.iter().map(|name| (*name).to_owned()).collect();
        state.fallbacks.insert(key, families);
        Ok(())
    }

    /// The faces to try for a script and locale, best first: the application's families, then
    /// the system's.
    pub(crate) fn script_faces(
        &self,
        script: FontTag,
        locale: Option<&str>,
        style: &str,
    ) -> Vec<FontMatch> {
        let mut state = self.lock();
        let families = state.script_families(script, locale);
        let faces = families.iter().filter_map(|f| state.pick(f, style));
        faces.collect()
    }

    /// The face for emoji, or `None` when neither the application nor the system names one.
    pub(crate) fn emoji_face(&self, style: &str) -> Option<FontMatch> {
        let mut state = self.lock();
        let family = state.named_default(DefaultFamily::Emoji)?;
        state.pick(&family, style)
    }

    /// The face of `family` that fits `style` best, or `None` when there is no such family.
    /// `family` may be a [`DefaultFamily::placeholder`].
    ///
    /// A face or named instance called exactly `style` wins, whatever the case. Otherwise the
    /// weight, width and slant that the style's words stand for (`Semi Bold`, `Condensed`,
    /// `Oblique`) are matched as CSS matches fonts, and a variable face is set to them.
    /// ```no_run
    /// use syrp_text::{DefaultFamily, FontCollection};
    /// let sans = DefaultFamily::SansSerif.placeholder();
    /// let bold = FontCollection::system().find(sans, "Bold");
    /// ```
    pub fn find(&self, family: &str, style: &str) -> Option<FontMatch> {
        let mut state = self.lock();
        let family = state.family(family)?;
        state.pick(&family, style)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic elsewhere cannot leave the state half changed in a way that matters: at
        // worst a face is loaded again.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Equal when both are handles to the same collection.
impl PartialEq for FontCollection {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for FontCollection {}

impl std::hash::Hash for FontCollection {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl fmt::Debug for FontCollection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("FontCollection");
        // Never waits: another thread may be listing fonts.
        if let Ok(state) = self.0.try_lock() {
            out.field("system", &state.system)
                .field("registered", &state.registered.len())
                .field("listed", &state.fonts.is_some());
        }
        out.finish_non_exhaustive()
    }
}

/// A language tag as the fallback lists are kept under: lower case, with hyphens.
fn locale_key(locale: &str) -> String {
    locale.to_lowercase().replace('_', "-")
}

impl State {
    /// The listed fonts, listing them now if that has not been done.
    fn fonts(&mut self) -> &mut Fonts {
        let (system_fonts, registered) = (self.system, &self.registered);
        self.fonts.get_or_insert_with(|| {
            let options = CollectionOptions {
                shared: false,
                system_fonts,
            };
            let mut collection = Collection::new(options);
            for blob in registered {
                collection.register_fonts(blob.clone(), None);
            }
            Fonts {
                collection,
                sources: SourceCache::default(),
                names: None,
            }
        })
    }

    /// Families with at least one readable font, under their main name only: a system can know
    /// one family by several names, and can list formats that Syrp does not read.
    fn family_names(&mut self) -> &[String] {
        let Fonts {
            collection, names, ..
        } = self.fonts();
        names.get_or_insert_with(|| {
            let ids: Vec<_> = collection.family_ids().collect();
            let families = ids.into_iter().filter_map(|id| collection.family(id));
            let names = families.filter(|family| !family.fonts().is_empty());
            let names: BTreeSet<_> = names.map(|family| family.name().to_owned()).collect();
            names.into_iter().collect()
        })
    }

    fn named_family(&mut self, name: &str) -> Option<FamilyInfo> {
        self.fonts().collection.family_by_name(name)
    }

    /// The family with this name or placeholder.
    fn family(&mut self, name: &str) -> Option<FamilyInfo> {
        match DefaultFamily::from_placeholder(name) {
            Some(kind) => self.default_family(kind),
            None => self.named_family(name),
        }
    }

    fn script_families(&mut self, script: FontTag, locale: Option<&str>) -> Vec<FamilyInfo> {
        // `zh-hant-tw`, then `zh-hant`, then `zh`, then any locale.
        let mut key = locale.map(locale_key);
        let chosen = loop {
            if let Some(chosen) = self.fallbacks.get(&(script, key.clone())) {
                break chosen.clone();
            }
            let Some(tag) = key else { break Vec::new() };
            key = tag.rsplit_once('-').map(|(shorter, _)| shorter.to_owned());
        };
        let mut families: Vec<_> = chosen.iter().filter_map(|name| self.family(name)).collect();

        let language = locale.and_then(|locale| Language::parse(locale).ok());
        let key = FallbackKey::new(Script::from_bytes(script.to_bytes()), language.as_ref());
        let collection = &mut self.fonts().collection;
        let system: Vec<_> = collection.fallback_families(key).collect();
        families.extend(system.into_iter().filter_map(|id| collection.family(id)));
        families
    }

    /// The default the application or the system names for `kind`, with no other to stand in.
    fn named_default(&mut self, kind: DefaultFamily) -> Option<FamilyInfo> {
        let chosen = self.defaults.get(&kind).cloned();
        let preferred = kind.preferred().iter().map(|name| (*name).to_owned());
        for name in chosen.into_iter().chain(preferred) {
            if let Some(family) = self.named_family(&name) {
                return Some(family);
            }
        }
        let collection = &mut self.fonts().collection;
        let generic: Vec<_> = collection.generic_families(kind.generic()).collect();
        generic.into_iter().find_map(|id| collection.family(id))
    }

    fn default_family(&mut self, kind: DefaultFamily) -> Option<FamilyInfo> {
        if let Some(family) = self.named_default(kind) {
            return Some(family);
        }
        if kind != DefaultFamily::SansSerif {
            return self.default_family(DefaultFamily::SansSerif);
        }
        let registered = self.registered.iter().map(Blob::id);
        let first = registered
            .filter_map(|id| self.faces.get(&FaceKey::Data(id, 0))?.as_ref())
            .map(|face| face.family().to_owned())
            .find(|family| !family.is_empty());
        let first = first.or_else(|| self.family_names().first().cloned())?;
        self.named_family(&first)
    }

    /// The loaded face behind a listed font.
    fn face(&mut self, font: &FontInfo) -> Option<Typeface> {
        let key = match font.source().kind() {
            SourceKind::Path(path) => FaceKey::File(path.clone(), font.index()),
            SourceKind::Memory(blob) => FaceKey::Data(blob.id(), font.index()),
        };
        if let Some(face) = self.faces.get(&key) {
            return face.clone();
        }
        let data = font.load(Some(&mut self.fonts().sources));
        let face = data.and_then(|data| Typeface::from_bytes(data, font.index()).ok());
        self.faces.insert(key, face.clone());
        face
    }

    fn pick(&mut self, family: &FamilyInfo, style: &str) -> Option<FontMatch> {
        let style = style.trim();
        let faces: Vec<_> = family.fonts().iter().map(|font| self.face(font)).collect();
        for face in faces.iter().flatten() {
            if face.style().eq_ignore_ascii_case(style) {
                return Some(FontMatch {
                    typeface: face.clone(),
                    variations: Vec::new(),
                });
            }
        }
        for face in faces.iter().flatten() {
            let mut instances = face.instances().iter();
            if let Some((_, at)) = instances.find(|(name, _)| name.eq_ignore_ascii_case(style)) {
                return Some(FontMatch {
                    typeface: face.clone(),
                    variations: face.supported(at),
                });
            }
        }

        let want = StyleRequest::parse(style);
        // `false`: nothing here slants an upright face, so an italic one is the better answer.
        let best = family.match_index(want.width, want.slant, want.weight, false);
        // One damaged file must not hide the rest of its family.
        let index = best
            .filter(|index| faces[*index].is_some())
            .or_else(|| faces.iter().position(Option::is_some))?;
        let (font, typeface) = (family.fonts().get(index)?, faces[index].clone()?);
        let synthesis = font.synthesis(want.width, want.slant, want.weight);
        let settings = synthesis.variation_settings().iter();
        let settings = settings
            .map(|(tag, value)| FontVariation::new(FontTag::new(&tag.to_be_bytes()), *value));
        let variations = typeface.supported(&settings.collect::<Vec<_>>());
        Some(FontMatch {
            typeface,
            variations,
        })
    }
}
