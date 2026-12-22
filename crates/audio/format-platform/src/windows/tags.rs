// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The source's property store to `Tag`s.

use std::ptr;

use syrp_format_api::{Metadata, Tag};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::MediaFoundation::{
    IMFSourceReader, MF_PROPERTY_HANDLER_SERVICE, MF_SOURCE_READER_MEDIASOURCE,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_Comment, PKEY_Copyright, PKEY_Media_EncodedBy, PKEY_Media_EncodingSettings,
    PKEY_Media_Year, PKEY_Music_AlbumTitle, PKEY_Music_Artist, PKEY_Music_Genre,
    PKEY_Music_TrackNumber, PKEY_Title,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::Interface;

/// Reads the tags the source offers; a source without a property store has none.
pub(super) fn read(reader: &IMFSourceReader) -> Metadata {
    let mut metadata = Metadata::new();
    let Some(store) = property_store(reader) else {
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

fn property_store(reader: &IMFSourceReader) -> Option<IPropertyStore> {
    let mut out = ptr::null_mut();
    // SAFETY: the ids are live for the call, and `out` receives an owned interface of the type
    // whose id is passed.
    unsafe {
        reader
            .GetServiceForStream(
                MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                &MF_PROPERTY_HANDLER_SERVICE,
                &IPropertyStore::IID,
                &mut out,
            )
            .ok()?;
        (!out.is_null()).then(|| IPropertyStore::from_raw(out))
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
