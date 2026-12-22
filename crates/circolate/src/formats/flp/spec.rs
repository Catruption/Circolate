//! FL Studio project format — event IDs and slot constants.
//!
//! Pure data tables. No logic, no I/O.
//!
//! All IDs are the FLP event stream identifiers (bytes 0..=255).
//! Ranges by size: 0–63 = 1 byte, 64–127 = 2, 128–191 = 4,
//! 192–255 = varint-length-prefixed blob.

// ── channel events ────────────────────────────────────────────────────

pub const EV_CHAN_ENABLED: u8 = 0;
pub const EV_CHAN_TYPE: u8 = 21;
pub const EV_CHAN_SAMPLE_START: u8 = 67;
pub const EV_CHAN_SAMPLE_END: u8 = 68;
pub const EV_CHAN_ROOT_NOTE: u8 = 135;
pub const EV_CHAN_FINE_TUNE: u8 = 142;
pub const EV_CHAN_SAMPLER_FLAGS: u8 = 143;
pub const EV_CHAN_ENV_LFO: u8 = 218;
pub const EV_CHAN_LEVELS: u8 = 219;
pub const EV_CHAN_TRACKING: u8 = 228;
pub const EV_CHAN_LEVEL_ADJUSTS: u8 = 229;
pub const EV_CHAN_MIXER_TRACK: u8 = 178;
pub const EV_CHAN_DELAY: u8 = 209;        // 20 bytes, 5×i32
pub const EV_CHAN_PARAMETERS: u8 = 215;   // 157 (FL ≤20.8) / 168 (FL ≥20.9)
pub const EV_CHAN_POLYPHONY: u8 = 221;    // 9 bytes
pub const EV_REMOTE_CONTROLLER: u8 = 227; // 18 bytes, project-scoped
pub const EV_TRACK_DATA: u8 = 238;        // 66 / 70 bytes, versioned

// ── structural events ────────────────────────────────────────────────

pub const EV_NEW_CHAN: u8 = 64;
pub const EV_NEW_PAT: u8 = 65;
pub const EV_TEMPO_OLD: u8 = 66;
pub const EV_FINE_TEMPO: u8 = 156;
pub const EV_COLOR: u8 = 128;
pub const EV_NEW_PLUGIN: u8 = 212;
pub const EV_PLUGIN_PARAMS: u8 = 213;
pub const EV_PAT_NOTES: u8 = 224;
pub const EV_PLAYLIST: u8 = 233;

// ── text events ──────────────────────────────────────────────────────

pub const EV_TEXT_CHAN_NAME: u8 = 192;
pub const EV_TEXT_PAT_NAME: u8 = 193;
pub const EV_TEXT_TITLE: u8 = 194;
pub const EV_TEXT_COMMENT: u8 = 195;
pub const EV_TEXT_SAMPLE: u8 = 196;
pub const EV_TEXT_VERSION: u8 = 199;
pub const EV_TEXT_DEF_PLUGIN: u8 = 201;
pub const EV_TEXT_DATA_PATH: u8 = 202;
pub const EV_TEXT_PLUGIN_NAME: u8 = 203;
pub const EV_TEXT_FX_NAME: u8 = 204;
pub const EV_TEXT_GENRE: u8 = 206;
pub const EV_TEXT_AUTHOR: u8 = 207;

// ── layout ───────────────────────────────────────────────────────────

/// Size of one pattern-note record in bytes.
pub const NOTE_SIZE: usize = 24;

/// Event IDs this parser actively matches. Anything else is preserved
/// raw in `Project.unknown_events` and counted in `Project.coverage`.
pub const HANDLED_EVENT_IDS: &[u8] = &[
    EV_CHAN_ENABLED, EV_CHAN_TYPE, EV_CHAN_SAMPLE_START, EV_CHAN_SAMPLE_END,
    EV_CHAN_ROOT_NOTE, EV_CHAN_FINE_TUNE, EV_CHAN_SAMPLER_FLAGS,
    EV_CHAN_ENV_LFO, EV_CHAN_LEVELS, EV_CHAN_TRACKING, EV_CHAN_LEVEL_ADJUSTS,
    EV_CHAN_MIXER_TRACK, EV_CHAN_DELAY, EV_CHAN_PARAMETERS, EV_CHAN_POLYPHONY,
    EV_REMOTE_CONTROLLER, EV_TRACK_DATA,
    EV_NEW_CHAN, EV_NEW_PAT, EV_TEMPO_OLD, EV_FINE_TEMPO, EV_COLOR,
    EV_TEXT_CHAN_NAME, EV_TEXT_PAT_NAME, EV_TEXT_TITLE, EV_TEXT_COMMENT,
    EV_TEXT_SAMPLE, EV_TEXT_VERSION, EV_TEXT_DEF_PLUGIN, EV_TEXT_DATA_PATH,
    EV_TEXT_PLUGIN_NAME, EV_TEXT_FX_NAME, EV_TEXT_GENRE, EV_TEXT_AUTHOR,
    EV_NEW_PLUGIN, EV_PLUGIN_PARAMS, EV_PAT_NOTES, EV_PLAYLIST,
];

/// Human-readable names for preserved events, taken from pyflp's
/// `EventEnum` members.  These name the *field*, not its semantics: an
/// event appearing here is still unparsed unless it is also in
/// `HANDLED_EVENT_IDS`.  Kept as data so `fidelity.json` can explain raw
/// payloads without guessing how FL applies them.
const EVENT_NAMES: &[(u8, &str)] = &[
    (0, "ChannelID.IsEnabled"),
    (2, "ChannelID._VolByte"),
    (3, "ChannelID._PanByte"),
    (9, "ProjectID.LoopActive"),
    (10, "ProjectID.ShowInfo"),
    (11, "RackID.Swing"),
    (12, "ProjectID._Volume"),
    (13, "RackID._FitToSteps"),
    (15, "ChannelID.Zipped"),
    (17, "ArrangementsID.TimeSigNum"),
    (18, "ArrangementsID.TimeSigBeat"),
    (20, "ChannelID.PingPongLoop"),
    (21, "ChannelID.Type"),
    (22, "ChannelID.RoutedTo"),
    (23, "ProjectID.PanLaw"),
    (26, "PatternID.Looped"),
    (28, "ProjectID.Licensed"),
    (29, "MixerID.APDC"),
    (30, "PatternsID.PlayTruncatedNotes"),
    (32, "ChannelID.IsLocked"),
    (33, "TimeMarkerID.Numerator"),
    (34, "TimeMarkerID.Denominator"),
    (64, "ChannelID.New"),
    (65, "PatternID.New"),
    (66, "ProjectID._TempoCoarse"),
    (67, "PatternsID.CurrentlySelected"),
    (69, "ChannelID.FreqTilt"),
    (70, "ChannelID.FXFlags"),
    (71, "ChannelID.Cutoff"),
    (72, "ChannelID._VolWord"),
    (73, "ChannelID._PanWord"),
    (74, "ChannelID.Preamp"),
    (75, "ChannelID.FadeOut"),
    (76, "ChannelID.FadeIn"),
    (80, "ProjectID.Pitch"),
    (83, "ChannelID.Resonance"),
    (85, "ChannelID.StereoDelay"),
    (86, "ChannelID.Pogo"),
    (89, "ChannelID.TimeShift"),
    (93, "ProjectID._TempoFine"),
    (94, "ChannelID.Children"),
    (95, "InsertID.Icon"),
    (97, "ChannelID.Swing"),
    (98, "SlotID.Index"),
    (99, "ArrangementID.New"),
    (100, "ArrangementsID.Current"),
    (128, "PluginID.Color / PatternID.Color"),
    (131, "ChannelID.RingMod"),
    (132, "ChannelID.CutGroup"),
    (133, "RackID.WindowHeight"),
    (135, "ChannelID.RootNote"),
    (138, "ChannelID.DelayModXY"),
    (139, "ChannelID.Reverb"),
    (140, "ChannelID._StretchTime"),
    (142, "ChannelID.FineTune"),
    (143, "ChannelID.SamplerFlags"),
    (144, "ChannelID.LayerFlags"),
    (145, "ChannelID.GroupNum"),
    (146, "ProjectID.CurGroupId"),
    (147, "InsertID.Output"),
    (148, "TimeMarkerID.Position"),
    (149, "InsertID.Color"),
    (150, "PatternID.Color"),
    (152, "ArrangementsID._LoopPos"),
    (153, "ChannelID.AUSampleRate"),
    (154, "InsertID.Input"),
    (155, "PluginID.Icon"),
    (156, "ProjectID.Tempo"),
    (159, "ProjectID.FLBuild"),
    (160, "PatternID.ChannelIID"),
    (161, "PatternID._161"),
    (162, "PatternID._162"),
    (164, "PatternID.Length"),
    (192, "ChannelID._Name"),
    (193, "PatternID.Name"),
    (194, "ProjectID.Title"),
    (195, "ProjectID.Comments"),
    (196, "ChannelID.SamplePath"),
    (197, "ProjectID.Url"),
    (198, "ProjectID._RTFComments"),
    (199, "ProjectID.FLVersion"),
    (200, "ProjectID.Licensee"),
    (201, "PluginID.InternalName"),
    (202, "ProjectID.DataPath"),
    (203, "PluginID.Name"),
    (204, "InsertID.Name"),
    (205, "TimeMarkerID.Name"),
    (206, "ProjectID.Genre"),
    (207, "ProjectID.Artists"),
    (209, "ChannelID.Delay"),
    (212, "PluginID.Wrapper"),
    (213, "PluginID.Data"),
    (215, "ChannelID.Parameters"),
    (217, "ArrangementsID.PLSelection"),
    (218, "ChannelID.EnvelopeLFO"),
    (219, "ChannelID.Levels"),
    (221, "ChannelID.Polyphony"),
    (223, "PatternID.Controllers"),
    (224, "PatternID.Notes"),
    (225, "MixerID.Params"),
    (226, "ControllerID.MIDI"),
    (227, "ControllerID.Remote"),
    (228, "ChannelID.Tracking"),
    (229, "ChannelID.LevelAdjusts"),
    (231, "DisplayGroupID.Name"),
    (233, "ArrangementID.Playlist"),
    (234, "ChannelID.Automation"),
    (235, "InsertID.Routing"),
    (236, "InsertID.Flags"),
    (237, "ProjectID.Timestamp"),
    (238, "TrackID.Data"),
    (239, "TrackID.Name"),
    (241, "ArrangementID.Name"),
];

/// pyflp's name for an FLP event ID, when one is known.
pub fn event_name(id: u8) -> Option<&'static str> {
    EVENT_NAMES
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, name)| *name)
}

// ── channel-envelope slots ──────────────────────────────────────────

pub const ENV_PANNING: usize = 0;
pub const ENV_VOLUME: usize = 1;
pub const ENV_MOD_X: usize = 2;
pub const ENV_MOD_Y: usize = 3;
pub const ENV_PITCH: usize = 4;

// ── channel type ids ─────────────────────────────────────────────────

/// FL's ChannelType enum in this parser's historical reading:
///   0 = Sampler, 2 = Native, 3 = Layer, 4 = Instrument, 5 = Automation.
/// LYNX-SHARE documents 1 = Native, 2 = Instrument. If channels from
/// newer FL Studio versions misclassify, verify against a known FLP
/// where the type is unambiguous before changing this table.
pub const CHANNEL_TYPE_NAMES: &[(u8, &str)] = &[
    (0, "sampler"),
    (2, "native"),
    (3, "layer"),
    (4, "instrument"),
    (5, "automation"),
];

/// Observed Slicex state layout values used by the FLP adapter.
///
/// Keep uncertain and version-sensitive byte facts here so a revised
/// profile has one authoritative place. The current profile is a working
/// corpus profile; it is not claimed to describe every Slicex version.
pub mod slicex {
    #[derive(Debug, Clone, Copy)]
    pub struct Profile {
        pub state_prefix_len: usize,
        pub path_length_offset: usize,
        pub path_start: usize,
        pub settings_header_len: usize,
        pub slice_record_len: usize,
    }

    pub const OBSERVED: Profile = Profile {
        state_prefix_len: 0x61,
        path_length_offset: 0x60,
        path_start: 0x61,
        settings_header_len: 402,
        slice_record_len: 68,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_cover_unhandled_channel_and_insert_events() {
        assert_eq!(event_name(22), Some("ChannelID.RoutedTo"));
        assert_eq!(event_name(71), Some("ChannelID.Cutoff"));
        assert_eq!(event_name(234), Some("ChannelID.Automation"));
        assert_eq!(event_name(235), Some("InsertID.Routing"));
        assert_eq!(event_name(250), None);
    }
}
