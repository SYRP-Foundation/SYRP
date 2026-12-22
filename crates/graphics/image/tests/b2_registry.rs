// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: handles and the registry.

use std::collections::HashSet;
use std::sync::Arc;

use syrp_gfx_api::{Colour, ImageHandle};
use syrp_image::{Image, ImageRegistry, PixelFormat};

fn img() -> Image {
    Image::new(PixelFormat::Argb, 3, 2, true).unwrap()
}

#[test]
fn b2_copies_share_one_handle_and_distinct_data_gets_distinct_handles() {
    let reg = ImageRegistry::new();
    let a = img();
    let b = img();
    let ha = reg.handle_for(&a).unwrap();
    assert_eq!(ha, reg.handle_for(&a.clone()).unwrap());
    assert_ne!(ha, reg.handle_for(&b).unwrap());
    assert_eq!(
        reg.handle_for(&a).unwrap(),
        ha,
        "stable while the data lives"
    );
    assert!(reg.handle_for(&Image::null()).is_none());
}

#[test]
fn b2_resolve_gives_a_read_only_view() {
    let reg = ImageRegistry::new();
    let mut a = img();
    a.set_pixel_at(0, 0, Colour::WHITE);
    let v = reg.resolve(reg.handle_for(&a).unwrap()).unwrap();
    assert_eq!(
        (v.width(), v.height(), v.format(), v.line_stride()),
        (3, 2, PixelFormat::Argb, 12)
    );
    assert_eq!(&v.bytes()[..4], &[255; 4]);
    assert_eq!(v.bytes().len(), 24);
}

#[test]
fn b2_dropping_the_last_image_ends_the_handle() {
    let reg = ImageRegistry::new();
    let a = img();
    let b = a.clone();
    let h = reg.handle_for(&a).unwrap();
    drop(a);
    assert!(reg.resolve(h).is_some());
    drop(b);
    assert!(reg.resolve(h).is_none());
    assert!(reg.is_empty());
}

#[test]
fn b2_a_view_keeps_the_data_alive() {
    let reg = ImageRegistry::new();
    let a = img();
    let h = reg.handle_for(&a).unwrap();
    let v = reg.resolve(h).unwrap();
    drop(a);
    assert!(reg.resolve(h).is_some());
    drop(v);
    assert!(reg.resolve(h).is_none());
}

#[test]
fn b2_unknown_handles_resolve_to_none() {
    let reg = ImageRegistry::new();
    assert!(reg.resolve(ImageHandle::from_raw(0)).is_none());
    assert!(reg.resolve(ImageHandle::from_raw(u64::MAX)).is_none());
    let other = ImageRegistry::new();
    let h = other.handle_for(&img()).unwrap();
    assert!(reg.resolve(h).is_none());
}

#[test]
fn b2_handles_are_never_reused_syrp_choice() {
    let reg = ImageRegistry::new();
    let mut seen = HashSet::new();
    for _ in 0..200 {
        let a = img();
        assert!(
            seen.insert(reg.handle_for(&a).unwrap()),
            "a handle was reused"
        );
    }
}

#[test]
fn b2_writing_a_registered_image_gives_it_a_new_handle_syrp_choice() {
    let reg = ImageRegistry::new();
    let mut a = img();
    let old = reg.handle_for(&a).unwrap();
    let view = reg.resolve(old).unwrap();
    a.set_pixel_at(0, 0, Colour::WHITE);
    assert_eq!(
        &view.bytes()[..4],
        &[0; 4],
        "the renderer's view never changes"
    );
    assert!(
        reg.resolve(old).is_some(),
        "the old data lives while the view does"
    );
    // Writes before the next registration go in place: nothing else shares the new data.
    a.set_pixel_at(1, 0, Colour::WHITE);
    let new = reg.handle_for(&a).unwrap();
    assert_ne!(old, new);
    assert_eq!(reg.handle_for(&a).unwrap(), new);
}

#[test]
fn b2_registry_is_usable_from_many_threads() {
    let reg = Arc::new(ImageRegistry::new());
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let reg = Arc::clone(&reg);
            std::thread::spawn(move || {
                let mut hs = Vec::new();
                for _ in 0..100 {
                    let a = img();
                    let h = reg.handle_for(&a).unwrap();
                    assert!(reg.resolve(h).is_some());
                    hs.push(h);
                }
                hs
            })
        })
        .collect();
    let all: Vec<_> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
}
