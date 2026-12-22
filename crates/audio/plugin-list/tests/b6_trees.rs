// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: the folder tree for a fixed list of 20 descriptions, pinned as JSON for each sort method.
//! Set `SYRP_BLESS=1` to rewrite the golden files after an intended change.

use serde_json::{Value, json};
use syrp_plugin_list::{KnownPluginList, PluginDescription, PluginTree, SortMethod};
use syrp_sys::Time;

/// name, format, file, category, manufacturer, info time
const TWENTY: [(&str, &str, &str, &str, &str, i64); 20] = [
    (
        "Warm Delay",
        "VST3",
        "/Library/Audio/Plug-Ins/VST3/WarmDelay.vst3",
        "Delay",
        "Acme Audio",
        900,
    ),
    (
        "Big Hall",
        "VST3",
        "/Library/Audio/Plug-Ins/VST3/BigHall.vst3",
        "Reverb",
        "Acme Audio",
        800,
    ),
    (
        "Pocket Comp",
        "CLAP",
        "/usr/lib/clap/pocket.clap",
        "Dynamics",
        "Basement Labs",
        700,
    ),
    (
        "Sub Synth",
        "CLAP",
        "/usr/lib/clap/subsynth.clap",
        "Instrument",
        "Basement Labs",
        600,
    ),
    ("tape", "LV2", "urn:example:tape", "Delay", "", 500),
    (
        "Chorus One",
        "VST3",
        "C:\\Program Files\\Common Files\\VST3\\ChorusOne.vst3",
        "Modulation",
        "cedar",
        400,
    ),
    (
        "Chorus Two",
        "VST3",
        "C:\\Program Files\\Common Files\\VST3\\ChorusTwo.vst3",
        "Modulation",
        "Cedar",
        300,
    ),
    (
        "Grain",
        "AudioUnit",
        "AudioUnit:Effects/aufx,Grn ,Dlta",
        "Effect",
        "Delta",
        200,
    ),
    (
        "Pad Maker",
        "AudioUnit",
        "AudioUnit:Synths/aumu,Padm,Dlta",
        "Instrument",
        "Delta",
        100,
    ),
    (
        "EQ Eight",
        "VST3",
        "/Library/Audio/Plug-Ins/VST3/EQ8.vst3",
        "Filter",
        "acme audio",
        950,
    ),
    (
        "Shimmer",
        "CLAP",
        "/usr/lib/clap/shimmer.clap",
        "Reverb",
        "Basement Labs",
        50,
    ),
    (
        "Overdrive",
        "LV2",
        "urn:example:overdrive",
        "Distortion",
        "Echo Park",
        60,
    ),
    (
        "Meter",
        "VST3",
        "/opt/vst3/meter.vst3",
        "Analyzer",
        "Echo Park",
        70,
    ),
    (
        "Gate",
        "VST3",
        "/opt/vst3/gate.vst3",
        "Dynamics",
        "Echo Park",
        80,
    ),
    (
        "Vocoder",
        "CLAP",
        "/usr/lib/clap/vocoder.clap",
        "",
        "Fjord",
        90,
    ),
    (
        "Wavetable",
        "CLAP",
        "/usr/lib/clap/wavetable.clap",
        "Instrument",
        "Fjord",
        110,
    ),
    (
        "Limiter",
        "VST3",
        "/opt/vst3/limiter.vst3",
        "Dynamics",
        "Acme Audio",
        120,
    ),
    (
        "Phaser",
        "LV2",
        "urn:example:phaser",
        "Modulation",
        "Gamma",
        130,
    ),
    (
        "Flanger",
        "VST3",
        "/opt/vst3/flanger.vst3",
        "Modulation",
        "gamma",
        140,
    ),
    (
        "Utility",
        "VST3",
        "/opt/vst3/utility.vst3",
        "Utility",
        "Gamma",
        150,
    ),
];

fn list() -> KnownPluginList {
    let list = KnownPluginList::new();
    for (i, (name, format, file, category, maker, time)) in TWENTY.into_iter().enumerate() {
        list.add_type(
            PluginDescription::new(name, format, file)
                .with_uid(i as u32 + 1)
                .with_category(category)
                .with_manufacturer(maker)
                .with_last_info_update_time(Time::from_millis(time)),
        );
    }
    list
}

fn to_json(tree: &PluginTree, names: &[String]) -> Value {
    json!({
        "name": tree.name(),
        "plugins": tree.plugin_indices().iter().map(|&i| names[i].as_str()).collect::<Vec<_>>(),
        "folders": tree.sub_folders().iter().map(|f| to_json(f, names)).collect::<Vec<_>>(),
    })
}

fn check(method: SortMethod, golden_name: &str, golden: &str) {
    let list = list();
    assert_eq!(list.num_types(), 20);
    let names: Vec<String> = list.types().iter().map(|d| d.name().to_owned()).collect();
    let actual = to_json(&list.create_tree(method), &names).to_string();
    if std::env::var_os("SYRP_BLESS").is_some() {
        let path = format!("{}/tests/golden/{golden_name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::write(path, format!("{actual}\n")).unwrap();
        return;
    }
    assert_eq!(actual, golden.lines().next().unwrap_or(""), "{method:?}");
}

#[test]
fn b6_tree_default_order() {
    check(
        SortMethod::DefaultOrder,
        "tree_default.json",
        include_str!("golden/tree_default.json"),
    );
}

#[test]
fn b6_tree_by_category() {
    check(
        SortMethod::Category,
        "tree_category.json",
        include_str!("golden/tree_category.json"),
    );
}

#[test]
fn b6_tree_by_manufacturer() {
    check(
        SortMethod::Manufacturer,
        "tree_manufacturer.json",
        include_str!("golden/tree_manufacturer.json"),
    );
}

#[test]
fn b6_tree_by_format() {
    check(
        SortMethod::Format,
        "tree_format.json",
        include_str!("golden/tree_format.json"),
    );
}

#[test]
fn b6_tree_by_folder_hierarchy() {
    check(
        SortMethod::FolderHierarchy,
        "tree_folders.json",
        include_str!("golden/tree_folders.json"),
    );
}

#[test]
fn b6_tree_most_recently_used() {
    check(
        SortMethod::MostRecentlyUsed,
        "tree_recent.json",
        include_str!("golden/tree_recent.json"),
    );
}

#[test]
fn b6_every_plugin_appears_exactly_once_in_every_tree() {
    fn collect(tree: &PluginTree, out: &mut Vec<usize>) {
        out.extend_from_slice(tree.plugin_indices());
        tree.sub_folders().iter().for_each(|f| collect(f, out));
    }
    for method in [
        SortMethod::DefaultOrder,
        SortMethod::Category,
        SortMethod::Manufacturer,
        SortMethod::Format,
        SortMethod::FolderHierarchy,
        SortMethod::MostRecentlyUsed,
    ] {
        let mut all = Vec::new();
        collect(&list().create_tree(method), &mut all);
        all.sort_unstable();
        assert_eq!(all, (0..20).collect::<Vec<_>>(), "{method:?}");
    }
}
