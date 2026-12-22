// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The file's Windows property store to `Tag`s.
//!
//! Media Foundation offers a property store only for sources opened from a path, so the
//! property handler Windows registers for the kind of file is opened on the stream directly.

use std::mem::transmute;
use std::path::Path;

use syrp_format_api::{Metadata, Tag};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_Comment, PKEY_Copyright, PKEY_Media_EncodedBy, PKEY_Media_EncodingSettings,
    PKEY_Media_Year, PKEY_Music_AlbumTitle, PKEY_Music_Artist, PKEY_Music_Genre,
    PKEY_Music_TrackNumber, PKEY_Title,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IStream, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IInitializeWithStream, IPropertyStore};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, Result, s, w};

use super::api::find;

/// Reads the tags of the file in `stream`, whose kind `extension` names; a kind of file
/// without a property handler has none.
pub(super) fn read(stream: &IStream, extension: &str) -> Metadata {
    let mut metadata = Metadata::new();
    let Ok(store) = property_store(stream, extension) else {
        return metadata;
    };
    // The first non-empty value of a tag wins.
    let keys: [(&PROPERTYKEY, Tag); 10] = [
        (&PKEY_Title, Tag::Title),
        (&PKEY_Music_Artist, Tag::Artist),
        (&PKEY_Music_AlbumTitle, Tag::Album),
        (&PKEY_Music_Genre, Tag::Genre),
        (&PKEY_Media_Year, Tag::Date),
        (&PKEY_Comment, Tag::Comment),
        (&PKEY_Music_TrackNumber, Tag::TrackNumber),
        (&PKEY_Copyright, Tag::Copyright),
        (&PKEY_Media_EncodedBy, Tag::Encoder),
        (&PKEY_Media_EncodingSettings, Tag::Encoder),
    ];
    for (key, tag) in keys {
        if metadata.tag(&tag).is_none()
            && let Some(value) = text(&store, key)
        {
            metadata.set_tag(tag, value);
        }
    }
    metadata
}

fn property_store(stream: &IStream, extension: &str) -> Result<IPropertyStore> {
    type Lookup = unsafe extern "system" fn(PCWSTR, *mut GUID) -> HRESULT;
    // Only the extension of this made-up name matters: no file is opened.
    let name = HSTRING::from(Path::new("audio").with_extension(extension).as_path());
    let mut class = GUID::zeroed();
    // SAFETY: the function has the documented signature `Lookup` declares; `name` and `class`
    // are live for the call. The other calls take live interfaces.
    unsafe {
        let lookup = find(w!("propsys.dll"), s!("PSLookupPropertyHandlerCLSID"))?;
        let lookup = transmute::<super::api::Proc, Lookup>(lookup);
        lookup(PCWSTR(name.as_ptr()), &mut class).ok()?;
        let handler: IInitializeWithStream = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)?;
        handler.Initialize(stream, STGM_READ.0)?;
        handler.cast()
    }
}

/// The property as text; lists are joined with "; " by the OS. `None` when absent or empty.
fn text(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: `key` is a live property key, the variant is a live local, and the returned
    // string is NUL-terminated, owned by this function and freed once.
    unsafe {
        let value = store.GetValue(key).ok()?;
        if value.is_empty() {
            return None;
        }
        let wide = PropVariantToStringAlloc(&value).ok()?;
        let text = String::from_utf16_lossy(wide.as_wide());
        CoTaskMemFree(Some(wide.0.cast()));
        (!text.is_empty()).then_some(text)
    }
}
