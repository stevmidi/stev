//! The `.stev` format version and the one way a project file is read
//! (`620-stable-project-file.md`). Every file says its format
//! ([`ProjectData::format`]). [`parse_project`] reads that first, refuses a
//! newer one whole, runs an older one through the migration steps, and only
//! then parses the project. A file in the current format is parsed straight
//! from its text, as before formats (decision 8).

use std::error::Error;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::dto::ProjectData;
use super::migrations::automation_to_tracks;

/// The format this Stev writes and the newest it reads, always an integer
/// under the `format` key, so every Stev can read it. It goes up with any
/// change an older Stev would lose or misread: a new field that carries data,
/// a new variant of a saved enum, a wider range for a saved value, a rename,
/// a removal or a change of meaning (`620-stable-project-file.md` decision
/// 2). A bump freezes the new format's files in `fixtures/projects/format-N/`,
/// and a rename, removal or change of meaning also adds a step to
/// [`MIGRATIONS`].
///
/// - 2 (Stev 0.22): an instrument track may be an AU, with an empty
///   `bundle_path` and an `aumu/…` `plugin_id`, which a format-1 Stev would
///   read as "no plugin" and lose (`680-audio-units.md` decision 4).
/// - 3 (Stev 0.24): a knob's recorded moves are their track's `automation`,
///   where a format-2 clip held them among its events
///   (`730-track-automation.md` decision 23).
/// - 4 (Stev 0.25): `tempo_changes`, the tempo section markers, which a
///   format-3 Stev would drop, playing every section at the first tempo
///   (`740-tempo-sections.md` decision 12).
pub(crate) const PROJECT_FORMAT: u32 = 4;

/// The format of a file with no `format` key: every `.stev` saved before
/// formats.
const FIRST_FORMAT: u32 = 1;

/// The version of Stev writing a file ([`ProjectData::saved_by`]).
pub(crate) const SAVED_BY: &str = env!("CARGO_PKG_VERSION");

/// A step on a file's JSON, from the format it names to the next one.
type Migration = (u32, fn(Value) -> Value);

/// The migration steps, in order of the format each starts from. A format
/// that only added fields with neutral defaults has none: `#[serde(default)]`
/// reads its older files already (decision 7). Never deleted, so a file from
/// any format since the first still opens.
const MIGRATIONS: &[Migration] = &[(2, automation_to_tracks)];

/// Serde default for a file's format: the first.
pub(super) fn first_format() -> u32 {
    FIRST_FORMAT
}

/// What a project file says of itself, read before the project is: every
/// other key is skipped without being kept (decision 3).
#[derive(Deserialize)]
pub(super) struct FormatHeader {
    /// The file's format.
    #[serde(default = "first_format")]
    format: u32,
    /// The version of Stev that wrote it; anything but a string reads as
    /// none, so a newer Stev writing it otherwise still gets its refusal.
    #[serde(default, deserialize_with = "string_or_none")]
    saved_by: Option<String>,
}

/// A string value, or `None` for a value of any other kind.
fn string_or_none<'de, D: Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(value)? {
        Value::String(text) => Some(text),
        _ => None,
    })
}

impl FormatHeader {
    /// The file's format, refused when newer than this Stev reads.
    fn checked(self) -> Result<u32, ProjectLoadError> {
        let format = self.format.max(FIRST_FORMAT);
        if format > PROJECT_FORMAT {
            return Err(ProjectLoadError::Newer {
                saved_by: self.saved_by,
            });
        }
        Ok(format)
    }
}

/// Why a project file didn't open.
#[derive(Debug)]
pub(crate) enum ProjectLoadError {
    /// It was saved in a newer format than this Stev reads, by `saved_by`
    /// when the file says.
    Newer {
        /// The version of Stev that wrote it.
        saved_by: Option<String>,
    },
    /// It isn't a project, or not a whole one.
    Json(serde_json::Error),
}

impl From<serde_json::Error> for ProjectLoadError {
    fn from(error: serde_json::Error) -> Self {
        ProjectLoadError::Json(error)
    }
}

impl fmt::Display for ProjectLoadError {
    /// What follows `Could not open "<name>": ` in the `OPEN` notice.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectLoadError::Newer {
                saved_by: Some(version),
            } => write!(
                f,
                "it was saved by Stev {version}, newer than this one ({SAVED_BY}). \
                 Update Stev to open it."
            ),
            ProjectLoadError::Newer { saved_by: None } => write!(
                f,
                "it was saved by a newer Stev than this one ({SAVED_BY}). Update Stev to open it."
            ),
            ProjectLoadError::Json(error) => error.fmt(f),
        }
    }
}

impl Error for ProjectLoadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            ProjectLoadError::Newer { .. } => None,
            ProjectLoadError::Json(error) => Some(error),
        }
    }
}

/// The project in a `.stev` file's text: its format checked, an older one
/// migrated, then parsed. Every way a project file opens goes through here
/// (decision 5).
pub(crate) fn parse_project(json: &str) -> Result<ProjectData, ProjectLoadError> {
    parse_checked(json, serde_json::from_str(json)?, "")
}

/// The `T` in `json`, whose project sits at the JSON pointer `at` (`""` for
/// the whole file) and says of itself `header`: refused when newer, parsed
/// straight from the text when current, and through the migration steps when
/// older. The one reader of a project, in a `.stev` and in the recovery copy.
pub(super) fn parse_checked<T: DeserializeOwned>(
    json: &str,
    header: FormatHeader,
    at: &str,
) -> Result<T, ProjectLoadError> {
    let format = header.checked()?;
    if format == PROJECT_FORMAT {
        return Ok(serde_json::from_str(json)?);
    }
    let mut file: Value = serde_json::from_str(json)?;
    if let Some(project) = file.pointer_mut(at) {
        *project = migrate_with(project.take(), format, MIGRATIONS);
    }
    Ok(serde_json::from_value(file)?)
}

/// A project's JSON in `format`, brought to the current one through `steps`
/// ([`MIGRATIONS`], or a test's).
fn migrate_with(mut project: Value, format: u32, steps: &[Migration]) -> Value {
    for (_, step) in steps.iter().filter(|(from, _)| *from >= format) {
        project = step(project);
    }
    if let Some(fields) = project.as_object_mut() {
        fields.insert("format".to_owned(), Value::from(PROJECT_FORMAT));
    }
    project
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD as BASE64;

    use super::*;
    use crate::core::project::dto::{
        AutomationData, ClipData, EventData, KeyLengthData, KnobData, MarkerData, MeterData,
        TempoChangeData, TrackData, TrackOutputData,
    };
    use crate::core::sequencer::{Sequencer, test_support::test_sequencer};
    use crate::core::time::Meter;
    use crate::models::automation::AutomationMove;
    use crate::models::performance_lane::KeyLength;
    use crate::models::track::TrackOutput;

    /// The version that froze the current format's fixtures, as they say.
    const FROZEN_BY: &str = "0.25.0";

    /// The made-up state blob of the CLAP track: never a real plugin's
    /// (`080` § Licensing).
    const CLAP_STATE: &[u8] = b"made-up CLAP state";

    /// The made-up state blob of the VST3 track.
    const VST3_STATE: &[u8] = b"made-up VST3 state";

    /// The made-up state blob of the AU track (format 2 on).
    const AU_STATE: &[u8] = b"made-up AU state";

    /// What the pinned test says when it fails.
    const PINNED: &str = "The saved format changed. If an older Stev would lose or misread this \
        (`docs/620` decision 2), bump `PROJECT_FORMAT` and add `fixtures/projects/format-N/`; \
        never edit a shipped fixture.";

    /// The folder of every format's fixtures.
    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/projects")
    }

    /// The fixture `name` of `format`, as JSON.
    fn fixture(format: u32, name: &str) -> Value {
        let path = fixtures().join(format!("format-{format}")).join(name);
        let json = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        serde_json::from_str(&json).unwrap()
    }

    /// A MIDI event at `tick`, `length` long.
    fn midi(tick: i32, length: i32, bytes: [u8; 3], muted: bool) -> EventData {
        EventData {
            tick,
            length,
            midi_message: bytes.to_vec(),
            muted,
        }
    }

    /// Eight knobs, `assigned` at their places and the rest unassigned.
    fn knobs(assigned: [(usize, u32); 2]) -> Vec<KnobData> {
        let mut knobs = vec![KnobData { param: None }; 8];
        for (place, param) in assigned {
            knobs[place].param = Some(param);
        }
        knobs
    }

    /// A project with every field set away from its default, built from
    /// struct literals alone, never `..Default::default()`: a new field
    /// won't compile until it is given a value here. It is what the current
    /// format's `everything.stev` holds, and loads back as itself.
    fn full_project() -> ProjectData {
        ProjectData {
            format: PROJECT_FORMAT,
            saved_by: Some(FROZEN_BY.to_owned()),
            tempo_us: 600_000,
            tempo_changes: vec![TempoChangeData {
                tick: 6720,
                tempo_us: 450_000,
            }],
            meter: vec![MeterData {
                bar_index: 0,
                numerator: 7,
                denominator: 8,
            }],
            performance_lane_key_length: KeyLengthData::HalfBar,
            performance_lane_launch_quantize: false,
            region_start: 1920,
            region_end: 9600,
            tracks: vec![
                TrackData {
                    output: TrackOutputData::Instrument {
                        bundle_path: "/Library/Audio/Plug-Ins/CLAP/Example Synth.clap".to_owned(),
                        plugin_id: "com.example.synth".to_owned(),
                        display_name: "Example Synth".to_owned(),
                        state: BASE64.encode(CLAP_STATE),
                    },
                    volume_db: -6.5,
                    pan: -0.25,
                    muted: false,
                    color: Some(3),
                    name: Some("Lead".to_owned()),
                    knobs: knobs([(0, 714), (5, 2001)]),
                    automation: vec![
                        AutomationData {
                            param: 714,
                            moves: vec![(0, 0.5), (60, 0.25), (9600, 1.0)],
                        },
                        AutomationData {
                            param: 2001,
                            moves: vec![(2400, 0.125)],
                        },
                    ],
                    clips: vec![
                        ClipData {
                            start_tick: 0,
                            region_start: 0,
                            region_end: 1920,
                            muted: false,
                            swing_pct: 62,
                            events: vec![
                                midi(0, 240, [0x90, 60, 100], false),
                                midi(120, 0, [0xE0, 0x00, 80], false),
                                midi(240, 0, [0x80, 60, 0], false),
                                midi(300, 0, [0xB0, 1, 64], true),
                            ],
                        },
                        ClipData {
                            start_tick: 3840,
                            region_start: 480,
                            region_end: 2400,
                            muted: true,
                            swing_pct: 50,
                            events: vec![
                                midi(480, 0, [0xB0, 64, 127], false),
                                midi(480, 480, [0x90, 64, 90], false),
                                midi(960, 0, [0x80, 64, 0], false),
                                midi(1440, 0, [0xB0, 64, 0], false),
                            ],
                        },
                    ],
                },
                TrackData {
                    output: TrackOutputData::Instrument {
                        bundle_path: "/Library/Audio/Plug-Ins/VST3/Example Keys.vst3".to_owned(),
                        plugin_id: "ABCDEF0123456789ABCDEF0123456789".to_owned(),
                        display_name: "Example Keys".to_owned(),
                        state: BASE64.encode(VST3_STATE),
                    },
                    volume_db: 0.0,
                    pan: 0.5,
                    muted: false,
                    color: Some(9),
                    name: None,
                    knobs: Vec::new(),
                    automation: Vec::new(),
                    clips: vec![ClipData {
                        start_tick: 1920,
                        region_start: 0,
                        region_end: 960,
                        muted: false,
                        swing_pct: 50,
                        events: vec![
                            midi(0, 960, [0x90, 48, 80], false),
                            midi(960, 0, [0x80, 48, 0], false),
                        ],
                    }],
                },
                TrackData {
                    output: TrackOutputData::MidiOut { channel: 9 },
                    volume_db: -12.0,
                    pan: 0.0,
                    muted: true,
                    color: Some(14),
                    name: Some("Drums".to_owned()),
                    knobs: Vec::new(),
                    automation: Vec::new(),
                    clips: vec![ClipData {
                        start_tick: 0,
                        region_start: 0,
                        region_end: 480,
                        muted: false,
                        swing_pct: 50,
                        events: vec![
                            midi(0, 120, [0x99, 36, 110], false),
                            midi(120, 0, [0x89, 36, 0], false),
                        ],
                    }],
                },
                TrackData {
                    output: TrackOutputData::MidiOut { channel: 3 },
                    volume_db: -12.0,
                    pan: 0.0,
                    muted: false,
                    color: Some(5),
                    name: None,
                    knobs: Vec::new(),
                    automation: Vec::new(),
                    clips: Vec::new(),
                },
                TrackData {
                    output: TrackOutputData::Instrument {
                        bundle_path: String::new(),
                        plugin_id: "aumu/Exmp/Demo".to_owned(),
                        display_name: "Example Pad".to_owned(),
                        state: BASE64.encode(AU_STATE),
                    },
                    volume_db: -3.0,
                    pan: 0.0,
                    muted: false,
                    color: Some(7),
                    name: Some("Pad".to_owned()),
                    knobs: knobs([(1, 12), (2, 0)]),
                    automation: vec![AutomationData {
                        param: 12,
                        moves: vec![(960, 0.5)],
                    }],
                    clips: vec![ClipData {
                        start_tick: 0,
                        region_start: 0,
                        region_end: 1920,
                        muted: false,
                        swing_pct: 50,
                        events: vec![
                            midi(0, 1920, [0x90, 55, 70], false),
                            midi(1920, 0, [0x80, 55, 0], false),
                        ],
                    }],
                },
            ],
            markers: vec![
                MarkerData {
                    number: 1,
                    tick: 0,
                    name: Some("Intro".to_owned()),
                },
                MarkerData {
                    number: 3,
                    tick: 3840,
                    name: None,
                },
            ],
        }
    }

    /// The state blob of `sequencer`'s track `idx`; it must have a plugin.
    fn state_of(sequencer: &Sequencer, idx: usize) -> Vec<u8> {
        let TrackOutput::Instrument(instrument) = sequencer.tracks()[idx].output() else {
            panic!("track {idx} lost its plugin");
        };
        instrument.state.to_vec()
    }

    /// The automation of knob `knob` on `sequencer`'s track `idx`.
    fn moves_of(sequencer: &Sequencer, idx: usize, knob: usize) -> &[AutomationMove] {
        let track = &sequencer.tracks()[idx];
        track.automation().moves(track.knobs()[knob].unwrap())
    }

    /// Checks that what `name`, in `format`'s folder, holds arrived in
    /// `sequencer`. Each fixture name has its checks: a new one needs some
    /// here.
    fn check_loaded(format: u32, name: &str, sequencer: &Sequencer) {
        match name {
            "everything.stev" | "before-format.stev" => {
                // Format 2 added the AU track.
                let tracks = if format >= 2 { 5 } else { 4 };
                assert_eq!(sequencer.tracks().len(), tracks, "{name}");
                if format >= 2 {
                    assert_eq!(state_of(sequencer, 4), AU_STATE, "{name}");
                    let TrackOutput::Instrument(au) = sequencer.tracks()[4].output() else {
                        unreachable!("state_of checked the plugin");
                    };
                    assert!(au.bundle_path.as_os_str().is_empty(), "{name}");
                    assert_eq!(au.plugin_id, "aumu/Exmp/Demo", "{name}");
                }
                assert_eq!(sequencer.meter(), Meter::new(7, 8).unwrap(), "{name}");
                assert_eq!(
                    sequencer.performance_lane_key_length(),
                    KeyLength::HalfBar,
                    "{name}"
                );
                assert_eq!(
                    sequencer.performance_lane_launch_quantize(),
                    name == "before-format.stev",
                    "{name}: off where saved, on where the file predates it"
                );
                assert_eq!(sequencer.markers().as_slice().len(), 2, "{name}");
                // Format 4 added a tempo section two bars of 7/8 in.
                let sections: &[(i32, i32)] = if format >= 4 { &[(6720, 450_000)] } else { &[] };
                let map = sequencer.tempo_map();
                assert_eq!(map.first(), 600_000, "{name}");
                let saved: Vec<(i32, i32)> = map
                    .changes()
                    .iter()
                    .map(|change| (change.tick, change.tempo_us))
                    .collect();
                assert_eq!(saved, sections, "{name}");
                assert_eq!(state_of(sequencer, 0), CLAP_STATE, "{name}");
                assert_eq!(state_of(sequencer, 1), VST3_STATE, "{name}");
                assert!(
                    matches!(
                        sequencer.tracks()[2].output(),
                        TrackOutput::MidiOut { channel: 9 }
                    ),
                    "{name}"
                );
                assert_eq!(sequencer.tracks()[0].clips().len(), 2, "{name}");
                // The parameter moves an older file has among them are the
                // track's now, the other plugin's gone.
                assert_eq!(sequencer.tracks()[0].clips()[0].events().len(), 4, "{name}");
                let ridden: &[AutomationMove] = if format >= 3 {
                    &[(0, 0.5), (60, 0.25), (9600, 1.0)]
                } else {
                    &[(60, 0.25)]
                };
                assert_eq!(moves_of(sequencer, 0, 0), ridden, "{name}");
                if format >= 2 {
                    assert_eq!(moves_of(sequencer, 4, 1), [(960, 0.5)], "{name}");
                }
            }
            // Clips at 0 (trimmed to begin at event tick 480), 3840 (muted)
            // and 7680, with a gap before each of the later two.
            "clip-automation.stev" => {
                assert_eq!(
                    moves_of(sequencer, 0, 0),
                    [(0, 0.2), (480, 0.4), (7680, 0.1), (8640, 0.9)],
                    "{name}"
                );
                for clip in sequencer.tracks()[0].clips() {
                    assert_eq!(clip.events().len(), 2, "{name}: the note stays");
                }
            }
            "minimal.stev" => {
                let clips = sequencer.tracks()[0].clips();
                assert_eq!(clips.len(), 1, "{name}");
                assert_eq!(clips[0].events()[0].midi_message(), &[0x90, 60, 100]);
            }
            _ => panic!("{name} has no checks: add some to check_loaded"),
        }
    }

    /// The test that pins the format: the every-field project is the
    /// current format's frozen file, key for key.
    #[test]
    fn the_format_is_pinned() {
        let saved = serde_json::to_value(full_project()).unwrap();
        assert_eq!(
            saved,
            fixture(PROJECT_FORMAT, "everything.stev"),
            "{PINNED}"
        );
    }

    /// Every frozen file, in every format, opens, and what it holds arrives.
    #[test]
    fn every_fixture_loads() {
        let mut loaded = 0;
        let entries = |dir: &Path| {
            fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect::<Vec<_>>()
        };
        // The `format-N` folders and their `.stev` files alone: Finder leaves
        // a `.DS_Store` in any folder it opens.
        let is_stev = |path: &PathBuf| path.extension().is_some_and(|ext| ext == "stev");
        for folder in entries(&fixtures())
            .into_iter()
            .filter(|path| path.is_dir())
        {
            let format: u32 = folder
                .file_name()
                .and_then(|name| name.to_str()?.strip_prefix("format-")?.parse().ok())
                .unwrap_or_else(|| panic!("{} is no format folder", folder.display()));
            for path in entries(&folder).into_iter().filter(is_stev) {
                let json = fs::read_to_string(&path).unwrap();
                let data =
                    parse_project(&json).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let mut sequencer = test_sequencer();
                data.apply_to_sequencer(&mut sequencer);
                check_loaded(
                    format,
                    &path.file_name().unwrap().to_string_lossy(),
                    &sequencer,
                );
                loaded += 1;
            }
        }
        assert!(loaded >= 3, "only {loaded} fixtures found");
    }

    /// The current file goes through the sequencer and comes back as it
    /// was, but for the version a save writes: a field `apply_to_sequencer`
    /// and `from_sequencer` don't treat alike fails here.
    #[test]
    fn the_current_fixture_survives_the_sequencer() {
        let file = fixture(PROJECT_FORMAT, "everything.stev");
        let data = parse_project(&file.to_string()).unwrap();
        let mut sequencer = test_sequencer();
        data.apply_to_sequencer(&mut sequencer);
        let mut saved = serde_json::to_value(ProjectData::from_sequencer(&sequencer)).unwrap();
        saved["saved_by"] = file["saved_by"].clone();
        assert_eq!(saved, file);
    }

    /// A file nested far deeper than any project is refused, not read until
    /// the stack overflows (`080` § Security).
    #[test]
    fn a_deeply_nested_older_file_is_refused_not_a_crash() {
        let depth = 100_000;
        let json = format!(
            r#"{{"format": 1, "tracks": {}{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        );
        assert!(matches!(
            parse_project(&json),
            Err(ProjectLoadError::Json(_))
        ));
    }

    /// Each format has its frozen files, so a bump without them fails.
    #[test]
    fn every_format_has_its_fixtures() {
        for format in FIRST_FORMAT..=PROJECT_FORMAT {
            let path = fixtures().join(format!("format-{format}/everything.stev"));
            assert!(path.exists(), "{} is missing", path.display());
        }
    }

    /// The steps start from formats this Stev reads, older than its own,
    /// each from its own and in order.
    #[test]
    fn the_migrations_are_in_order() {
        let froms: Vec<u32> = MIGRATIONS.iter().map(|(from, _)| *from).collect();
        assert!(froms.windows(2).all(|pair| pair[0] < pair[1]), "{froms:?}");
        assert!(
            froms
                .iter()
                .all(|from| (FIRST_FORMAT..PROJECT_FORMAT).contains(from)),
            "{froms:?}"
        );
    }

    /// The steps from a file's format on run, in order, and the result says
    /// the current format.
    #[test]
    fn a_migration_runs_the_steps_from_the_files_format() {
        fn add_a(mut project: Value) -> Value {
            project["steps"] = format!("{}a", project["steps"].as_str().unwrap()).into();
            project
        }
        fn add_b(mut project: Value) -> Value {
            project["steps"] = format!("{}b", project["steps"].as_str().unwrap()).into();
            project
        }
        let steps: &[Migration] = &[(1, add_a), (2, add_b)];
        let project = || serde_json::json!({ "steps": "" });
        let migrated = migrate_with(project(), 1, steps);
        assert_eq!(migrated["steps"], "ab");
        assert_eq!(migrated["format"], PROJECT_FORMAT);
        assert_eq!(migrate_with(project(), 2, steps)["steps"], "b");
    }

    /// A newer file is refused from its header, whatever its body holds,
    /// and the refusal names the Stev that wrote it.
    #[test]
    fn a_newer_file_is_refused_before_it_is_parsed() {
        let newer = PROJECT_FORMAT + 1;
        let json = format!(r#"{{"format":{newer},"saved_by":"9.0.0","tracks":"not a list"}}"#);
        let error = parse_project(&json).err().unwrap();
        assert!(
            matches!(&error, ProjectLoadError::Newer { saved_by: Some(v) } if v == "9.0.0"),
            "{error}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "it was saved by Stev 9.0.0, newer than this one ({SAVED_BY}). Update Stev to open it."
            )
        );

        let error = parse_project(&format!(r#"{{"format":{newer}}}"#))
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .starts_with("it was saved by a newer Stev")
        );

        // A `saved_by` written as something other than a string still gets
        // the refusal, not a parse error.
        let json = format!(r#"{{"format":{newer},"saved_by":{{"version":"9.0.0"}}}}"#);
        let error = parse_project(&json).err().unwrap();
        assert!(
            error
                .to_string()
                .starts_with("it was saved by a newer Stev")
        );
    }

    /// A file with no format is the first format's.
    #[test]
    fn no_format_reads_as_the_first() {
        let header: FormatHeader = serde_json::from_str("{}").unwrap();
        assert_eq!(header.format, FIRST_FORMAT);
        let before = fixture(FIRST_FORMAT, "before-format.stev");
        assert!(
            before.get("format").is_none(),
            "before-format.stev has a format"
        );
    }

    /// A save writes the current format first, and the version that wrote it.
    #[test]
    fn a_save_writes_the_format_and_its_version() {
        let data = ProjectData::from_sequencer(&test_sequencer());
        assert_eq!(data.format, PROJECT_FORMAT);
        assert_eq!(data.saved_by.as_deref(), Some(SAVED_BY));
        let json = serde_json::to_string(&data).unwrap();
        assert!(
            json.starts_with(&format!(r#"{{"format":{PROJECT_FORMAT},"#)),
            "{json}"
        );
    }
}
