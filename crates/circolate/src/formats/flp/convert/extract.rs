// src/convert/flp/extract.rs
//! Fidelity sidecar extraction: per-channel metadata, playlist placements,
//! and the mixer insert chain.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use crate::conversion::{identifier, AuxFile};
use crate::deps::plugins::PluginTable;
use crate::deps::registry::{RegistryTable, Resolution};
use crate::formats::flp::fidelity::{
    ChannelFidelity, ChannelPluginFidelity, CoverageFidelity, EnvelopeFidelity, Fidelity,
    InsertFidelity, InsertSlotFidelity, LevelsFidelity, PlaylistFidelity, TrackingFidelity,
    UnknownEventFidelity, FIDELITY_VERSION,
};
use crate::formats::flp::model as flp_src;
use crate::formats::flp::spec::event_name;

use super::resolve::{canonical_name, resolve_plugin, Resolved};

// ── per-channel + playlist metadata ────────────────────────────────────

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn build_fidelity(
    prj: &flp_src::Project,
    resolved_map: &HashMap<u16, Resolved>,
    sidecar_path: &HashMap<u16, String>,
    aux_files: &[AuxFile],
) -> Fidelity {
    let mut f = Fidelity {
        version: FIDELITY_VERSION,
        ..Default::default()
    };

    // Preserve the events Circolate observes but does not yet apply to
    // playback.  They are the only record of FL mixer automation, remote
    // controller links, and track state once the original FLP is gone.
    f.remote_controllers_hex = prj.remote_controllers.iter().map(|e| hex(&e.bytes)).collect();
    f.track_data_hex = prj.track_data.iter().map(|e| hex(&e.bytes)).collect();
    f.unknown_events = prj.unknown_events.iter().map(|e| {
        let end = e.bytes.len().min(32);
        UnknownEventFidelity {
            id: e.id,
            name: event_name(e.id).map(str::to_string),
            count: 1,
            preview_hex: hex(&e.bytes[..end]),
        }
    }).collect();
    f.coverage = Some(CoverageFidelity {
        total_events: prj.coverage.total_events,
        unique_ids: prj.coverage.unique_ids,
        handled_ids: prj.coverage.handled_ids.clone(),
        unhandled_id_counts: prj.coverage.unhandled_id_counts.clone(),
    });
    f.pattern_names = prj.patterns.iter().map(|p| (p.iid, p.name.clone())).collect();

    let debug = std::env::var_os("FIDELITY_DEBUG").is_some();
    let mut dumped = false;

    for chan in &prj.channels {
        let Ok(v) = serde_json::to_value(chan) else {
            eprintln!("fidelity: to_value failed for channel {}", chan.iid);
            continue;
        };
        if debug && !dumped {
            eprintln!(
                "fidelity: first channel value: {}",
                serde_json::to_string_pretty(&v).unwrap_or_default()
            );
            dumped = true;
        }
        let mut cf = channel_fidelity_from_value(chan.iid, &v);
        cf.parameters_hex = chan.parameters.as_ref().map(|e| hex(&e.bytes));
        cf.polyphony_hex = chan.polyphony.as_ref().map(|e| hex(&e.bytes));

        // Plugin info cannot come from the serde round-trip: state
        // blobs are up to 60 MB and are skipped by Serialize.  Pull it
        // straight off the parsed channel instead.
        if let Some(p) = &chan.plugin {
            let instrument_path = sidecar_path.get(&chan.iid).cloned();
            let state_path = instrument_path.as_ref().and_then(|ip| {
                ip.strip_suffix(".instrument")
                .map(|stem| format!("{}.state", stem))
            }).filter(|rel| aux_files.iter().any(|a| a.rel_path == *rel));
            let fallback = matches!(
                resolved_map.get(&chan.iid),
                                    Some(Resolved::Fallback { .. } | Resolved::Unresolved { .. })
            );

            cf.plugin = Some(ChannelPluginFidelity {
                internal_name: p.internal_name.clone(),
                             display_name: p.display_name.clone(),
                             canonical_name: canonical_name(p),
                             state_size: p.state.len(),
                             state_path,
                             instrument_path,
                             fallback,
                             wrapper_hex: Some(hex(&p.wrapper_bytes)),
            });

            if debug {
                eprintln!(
                    "fidelity: chan {:>3} plugin canonical={:?} internal={:?} vst_path={:?} state_len={} fallback={}",
                    chan.iid,
                    canonical_name(p),
                          p.internal_name,
                          p.vst_path,
                          p.state.len(),
                          fallback,
                );
            }
        }

        f.channels.insert(cf.iid.to_string(), cf);
    }

    for item in &prj.playlist {
        let Ok(v) = serde_json::to_value(item) else {
            continue;
        };
        f.playlist.push(playlist_fidelity_from_value(&v));
    }

    f
}

/// `player::inserts` reads this file to route channel IIDs to mixer
/// inserts.  Without it the converter emitted effect chains that no
/// channel ever used.
pub(super) fn routing_file(channel_to_insert: &HashMap<u16, u8>) -> Option<AuxFile> {
    if channel_to_insert.is_empty() {
        return None;
    }
    let map: BTreeMap<String, u8> = channel_to_insert
        .iter()
        .map(|(&iid, &insert)| (iid.to_string(), insert))
        .collect();
    match serde_json::to_string_pretty(&map) {
        Ok(json) => Some(AuxFile {
            rel_path: "inserts/routing.json".to_string(),
            bytes: json.into_bytes(),
        }),
        Err(e) => {
            eprintln!("insert routing serialization failed: {e:#}");
            None
        }
    }
}

fn channel_fidelity_from_value(fallback_iid: u16, v: &serde_json::Value) -> ChannelFidelity {
    let iid = v.get("iid").and_then(|x| x.as_u64()).unwrap_or(fallback_iid as u64) as u16;
    let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let channel_type = v
    .get("type")
    .or_else(|| v.get("channel_type"))
    .and_then(|x| x.as_str())
    .unwrap_or("")
    .to_string();
    let sample_path = v.get("sample_path").and_then(|x| x.as_str()).unwrap_or("").to_string();

    let levels = v.get("levels").cloned().and_then(|x| serde_json::from_value::<LevelsFidelity>(x).ok());
    let level_adjusts = v
    .get("level_adjusts")
    .cloned()
    .and_then(|x| serde_json::from_value::<LevelsFidelity>(x).ok());

    let envelopes: Vec<EnvelopeFidelity> = v
    .get("envelopes")
    .and_then(|x| x.as_array())
    .map(|arr| {
        arr.iter()
        .filter_map(|e| serde_json::from_value::<EnvelopeFidelity>(e.clone()).ok())
        .collect()
    })
    .unwrap_or_default();

    let tracking: Vec<TrackingFidelity> = v
    .get("tracking")
    .and_then(|x| x.as_array())
    .map(|arr| {
        arr.iter()
        .filter_map(|t| serde_json::from_value::<TrackingFidelity>(t.clone()).ok())
        .collect()
    })
    .unwrap_or_default();

    let num = |key: &str| v.get(key).and_then(|x| x.as_f64());

    ChannelFidelity {
        iid,
        name,
        channel_type,
        sample_path,
        levels,
        level_adjusts,
        envelopes,
        tracking,
        sampler_flags: num("sampler_flags"),
        root_note: num("root_note"),
        fine_tune: num("fine_tune"),
        delay: v.get("delay").cloned().and_then(|x| serde_json::from_value(x).ok()),
        parameters_hex: None,
        polyphony_hex: None,
        plugin: None,
    }
}

fn playlist_fidelity_from_value(v: &serde_json::Value) -> PlaylistFidelity {
    let num = |key: &str| v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let ref_id = v.get("ref").or_else(|| v.get("ref_id")).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let start_offset_ms = v.get("start_offset_ms").and_then(|x| x.as_f64()).unwrap_or(-1.0);
    let end_offset_ms = v.get("end_offset_ms").and_then(|x| x.as_f64()).unwrap_or(-1.0);

    PlaylistFidelity {
        position: num("position"),
        length: num("length"),
        track: num("track"),
        kind,
        ref_id,
        clip_start_ticks: num("clip_start_ticks"),
        start_offset_ms,
        end_offset_ms,
    }
}

// ── mixer insert chains ────────────────────────────────────────────────

fn insert_volume(_ins: &flp_src::Insert) -> f32 {
    1.0
}

pub(super) fn extract_inserts(
    prj: &flp_src::Project,
    plugin_index: &PluginTable,
    registry: Option<&RegistryTable>,
    aux_files: &mut Vec<AuxFile>,
) -> (BTreeMap<String, InsertFidelity>, Vec<String>) {
    let mut out: BTreeMap<String, InsertFidelity> = BTreeMap::new();
    let mut warnings: Vec<String> = Vec::new();

    for (insert_index, ins) in &prj.inserts {
        let mut slots: Vec<InsertSlotFidelity> = Vec::new();

        let insert_vol = insert_volume(ins);

        for (slot_i, plugin) in ins.plugins.iter().enumerate() {
            let display = canonical_name(plugin);
            if display.is_empty() && plugin.state.is_empty() {
                continue;
            }

            let base_raw = format!("insert{:02}_slot{:02}_{}", insert_index, slot_i, display);
            let base = identifier(&base_raw);

            let state_rel = if !plugin.state.is_empty() {
                let rel = format!("inserts/{}.state", base);
                aux_files.push(AuxFile {
                    rel_path: rel.clone(),
                               bytes: plugin.state.clone(),
                });
                Some(rel)
            } else {
                None
            };

            let lower = plugin.vst_path.to_ascii_lowercase();
            let is_vst = !plugin.vst_path.is_empty()
            && (lower.ends_with(".vst3")
            || lower.ends_with(".vst")
            || lower.ends_with(".dll"));

            let mut instrument_rel: Option<String> = None;
            let mut fallback = false;

            if is_vst {
                let resolved = resolve_plugin(plugin, plugin_index, registry);
                fallback = matches!(
                    resolved,
                    Resolved::Fallback { .. } | Resolved::Unresolved { .. }
                );

                let mut lines = vec![
                    format!("Instrument {base}"),
                        "{".to_string(),
                        "    Kind: vst3;".to_string(),
                ];
                match &resolved {
                    Resolved::Exact { name, path: _ } => {
                        // Name only — see the module docs on `crate::paths`.
                        lines.push(format!("    Plugin: '{}';", name));
                        if state_rel.is_some() {
                            lines.push(format!("    State: '{}.state';", base));
                        }
                    }
                    Resolved::Fallback { name, path, replaces, gain, via_default, state: _ } => {
                        if *via_default {
                            warnings.push(format!(
                                "insert {:02} slot {:02}: '{}' uses default fallback '{}' (needs tuning)",
                                insert_index, slot_i, replaces, name
                            ));
                        }
                        lines.push(format!("    Plugin: '{}';", name));
                        if path.is_none() {
                            lines.push("    Unresolved: true;".to_string());
                        }
                        lines.push(format!("    Replaces: '{}';", replaces));
                        lines.push("    Fallback: true;".to_string());
                        lines.push(format!("    Gain: {};", gain));
                    }
                    Resolved::Unresolved { name } => {
                        lines.push(format!("    Plugin: '{}';", name));
                        lines.push("    Unresolved: true;".to_string());
                    }
                }
                if !plugin.internal_name.is_empty() {
                    lines.push(format!("    OriginalPlugin: '{}';", plugin.internal_name));
                }
                lines.push(format!("    Insert: {};", insert_index));
                lines.push(format!("    Slot: {};", slot_i));
                lines.push(format!("    Volume: {};", insert_vol));
                lines.push("}".to_string());

                let inst_rel = format!("inserts/{}.instrument", base);
                aux_files.push(AuxFile {
                    rel_path: inst_rel.clone(),
                               bytes: (lines.join("\n") + "\n").into_bytes(),
                });
                instrument_rel = Some(inst_rel);
            } else if !plugin.internal_name.is_empty() {
                let internal = plugin.internal_name.as_str();

                if let Some(table) = registry {
                    match table.resolve_effect(plugin_index, internal) {
                        Resolution::NativeArtifact { name: _, path, replaces, gain } => {
                            // Native artifacts ship under the Circolate data
                            // dir.  Record only a portable path — never the
                            // converting machine's absolute location.
                            let portable = crate::deps::plugins::clean_relative(&path)
                            .or_else(|| plugin_index.relative_path(&path))
                            .or_else(|| path.file_name().map(PathBuf::from))
                            .unwrap_or_default();
                            let mut lines = vec![
                                format!("Instrument {base}"),
                                    "{".to_string(),
                                    "    Kind: native;".to_string(),
                                    format!("    Artifact: '{}';", portable.display()),
                                        format!("    Replaces: '{}';", replaces),
                                            format!("    Gain: {};", gain),
                                                format!("    OriginalPlugin: '{}';", internal),
                                                    format!("    Insert: {};", insert_index),
                                                        format!("    Slot: {};", slot_i),
                                                            format!("    Volume: {};", insert_vol),
                            ];
                            if let Some(st) = &state_rel {
                                lines.push(format!("    State: '{}';", st));
                            }
                            lines.push("}".to_string());

                            let inst_rel = format!("inserts/{}.instrument", base);
                            aux_files.push(AuxFile {
                                rel_path: inst_rel.clone(),
                                           bytes: (lines.join("\n") + "\n").into_bytes(),
                            });
                            instrument_rel = Some(inst_rel);
                            fallback = true;
                        }
                        Resolution::NativeMissing { name, replaces } => {
                            warnings.push(format!(
                                "insert {:02} slot {:02}: native model for '{}' not yet profiled (looking for '{}.lut.bin' in share/native_fx/)",
                                insert_index, slot_i, replaces, name
                            ));
                        }
                        // FIX: This is Resolution::Fallback, NOT Resolved::Fallback.
                        // Path is PathBuf (no Option), so we don't use `if let Some(p) = path`
                        Resolution::Fallback { name, path: _, replaces, gain, via_default, state: _ } => {
                            if via_default {
                                warnings.push(format!(
                                    "insert {:02} slot {:02}: '{}' uses default fallback '{}' (needs tuning)",
                                    insert_index, slot_i, replaces, name
                                ));
                            }
                            let mut lines = vec![
                                format!("Instrument {base}"),
                                    "{".to_string(),
                                    "    Kind: vst3;".to_string(),
                                    format!("    Plugin: '{}';", name),
                                            format!("    Replaces: '{}';", replaces),
                                                "    Fallback: true;".to_string(),
                                                format!("    Gain: {};", gain),
                                                    format!("    OriginalPlugin: '{}';", internal),
                                                        format!("    Insert: {};", insert_index),
                                                            format!("    Slot: {};", slot_i),
                                                                format!("    Volume: {};", insert_vol),
                            ];
                            // An FL-native effect's state blob is not VST3
                            // state.  Feeding it to the substitute plugin
                            // can hang in setStateInformation; the raw blob
                            // is still archived for analysis, but the
                            // fallback chain must load stateless.
                            lines.push("}".to_string());

                            let inst_rel = format!("inserts/{}.instrument", base);
                            aux_files.push(AuxFile {
                                rel_path: inst_rel.clone(),
                                           bytes: (lines.join("\n") + "\n").into_bytes(),
                            });
                            instrument_rel = Some(inst_rel);
                            fallback = true;
                        }
                        Resolution::FallbackMissing { name, replaces } => {
                            warnings.push(format!(
                                "insert {:02} slot {:02}: fallback '{}' for '{}' not installed",
                                insert_index, slot_i, name, replaces
                            ));
                        }
                        Resolution::Skipped { note } => {
                            warnings.push(format!(
                                "insert {:02} slot {:02}: {} skipped ({})",
                                insert_index, slot_i, internal, note
                            ));
                        }
                        Resolution::NoMatch => {
                            warnings.push(format!(
                                "insert {:02} slot {:02}: no rule for '{}'",
                                insert_index, slot_i, internal
                            ));
                        }
                        Resolution::Exact { .. } => {
                            // An installed copy of a native FL plugin.
                        }
                    }
                }
            }

            slots.push(InsertSlotFidelity {
                slot: slot_i as u32,
                plugin: display,
                internal_name: plugin.internal_name.clone(),
                       instrument: instrument_rel,
                       state: state_rel,
                       fallback,
            });
        }

        if slots.is_empty() {
            continue;
        }
        out.insert(
            insert_index.to_string(),
                   InsertFidelity { name: ins.name.clone(), slots },
        );
    }

    (out, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::flp::model::{Insert, Plugin, Project};

    #[test]
    fn native_effect_fallback_does_not_receive_fl_state() {
        // FL-native effect blobs are not VST3 state.  Passing them to a
        // substitute plugin hung Floe in setStateInformation.
        let mut prj = Project::default();
        prj.inserts.insert(
            1,
            Insert {
                index: 1,
                name: "Insert1".into(),
                plugins: vec![Plugin {
                    owner: 1,
                    internal_name: "Effector".into(),
                    display_name: "Effector".into(),
                    state_size: 3,
                    state: vec![1, 2, 3],
                    ..Default::default()
                }],
            },
        );

        let registry = RegistryTable::load().ok();
        let mut aux = Vec::new();
        let _ = extract_inserts(&prj, PluginTable::get(), registry.as_ref(), &mut aux);

        let instrument = aux
            .iter()
            .find(|a| a.rel_path.ends_with(".instrument"))
            .expect("fallback instrument must be emitted");
        let text = std::str::from_utf8(&instrument.bytes).expect("instrument must be UTF-8");
        assert!(!text.contains("State:"), "FL state leaked into fallback VST chain");
        assert!(
            aux.iter().any(|a| a.rel_path.ends_with(".state")),
            "raw FL state must still be archived for analysis"
        );
    }
}
