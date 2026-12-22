// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The device list, built from the cards and the PCM name hints.

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::AlsaError;
use crate::pcm::{Backend, CardPcm, Hint};

/// The id of the PCM alsa-lib opens for programs that name none.
pub(crate) const DEFAULT: &str = "default";

fn card_info(pcm: &CardPcm) -> DeviceInfo {
    let id = DeviceId::new(format!("hw:CARD={},DEV={}", pcm.card_id, pcm.device));
    DeviceInfo::new(id, format!("{}, {}", pcm.card_name, pcm.pcm_name))
}

/// The device for a hint, or `None` for hints that repeat a card already listed directly
/// (their names carry `CARD=`) and for `null`, which plays nowhere.
fn hint_info(hint: &Hint) -> Option<DeviceInfo> {
    if hint.name.contains("CARD=") || hint.name == "null" {
        return None;
    }
    let name = match hint.description.lines().next().map(str::trim) {
        Some(text) if !text.is_empty() => format!("{text} ({})", hint.name),
        _ => hint.name.clone(),
    };
    Some(DeviceInfo::new(DeviceId::new(hint.name.clone()), name))
}

/// Sound-card devices first, in card order, then the system-wide plugin PCMs.
pub(crate) fn devices<B: Backend>(backend: &B) -> Result<Vec<DeviceInfo>, AlsaError> {
    with_hints(&backend.cards()?, backend)
}

fn with_hints<B: Backend>(cards: &[CardPcm], backend: &B) -> Result<Vec<DeviceInfo>, AlsaError> {
    let mut list: Vec<DeviceInfo> = cards.iter().map(card_info).collect();
    for info in backend.hints()?.iter().filter_map(hint_info) {
        if !list.iter().any(|d| d.id() == info.id()) {
            list.push(info);
        }
    }
    Ok(list)
}

/// `default` when the configuration defines it, else the first card device that plays, else
/// the first device.
pub(crate) fn default_device<B: Backend>(backend: &B) -> Result<Option<DeviceId>, AlsaError> {
    let cards = backend.cards()?;
    let list = with_hints(&cards, backend)?;
    let playing = cards.iter().find(|c| c.playback).map(card_info);
    Ok(list
        .iter()
        .find(|d| d.id().as_str() == DEFAULT)
        .or(playing.as_ref())
        .or(list.first())
        .map(|d| d.id().clone()))
}
