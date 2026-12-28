//! [`fingerprint`]: what a project would save, as one number, hashed straight
//! from the sequencer. The unsaved-changes check (`060-persistence.md`) and
//! the crash recovery check (`archive/410-crash-recovery.md` decision 4) share it, so
//! a project has a recovery copy exactly when the quit prompt would ask. The
//! recovery check runs during playback, so it takes no snapshot and walks no
//! JSON: on a real project that is 0.06 ms against 1.65. A clip's events
//! unchanged since the last fingerprint aren't hashed again
//! ([`FingerprintCache`], `archive/420-large-projects.md` decision 8).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use crate::core::sequencer::Sequencer;
use crate::models::automation::Automation;
use crate::models::event::Event;
use crate::models::track::TrackOutput;

/// An event list a fingerprint hashed, and its hash.
type HashedEvents = (Arc<Vec<Event>>, u64);

/// A track's automation a fingerprint hashed, and its hash.
type HashedAutomation = (Automation, u64);

/// The clips' event lists as the last fingerprint hashed them, with their
/// hashes, by address. Kept by the [`Sequencer`] so every [`fingerprint`]
/// shares it.
///
/// Events still at an address kept here haven't changed: a clip's events
/// are shared (`Clip::shared_events`) and edited only through
/// `Arc::make_mut`, which copies them first while anything else holds them,
/// and holding the `Arc` here is what keeps the allocation from being freed
/// and its address reused. So the hash is reused, and only edited clips are
/// hashed again; no edit has to say it changed anything. Clips sharing one
/// list (a duplicate, a paste) share its hash. The cost is a copy: the first
/// edit of a clip after a fingerprint copies its events, since this holds
/// them too (decision 9).
#[derive(Default)]
pub(crate) struct FingerprintCache {
    /// Each event list's address, the list, and its hash.
    hashes: RefCell<HashMap<usize, HashedEvents>>,
    /// Likewise each track's automation, whose curves are shared the same
    /// way ([`Automation::address`]).
    automation: RefCell<HashMap<usize, HashedAutomation>>,
}

impl FingerprintCache {
    /// Whether the last fingerprint hashed `events`, this very allocation.
    #[cfg(test)]
    fn holds(&self, events: &Arc<Vec<Event>>) -> bool {
        self.hashes.borrow().contains_key(&address(events))
    }

    /// Forgets every hash, so the next edit of a clip copies nothing on the
    /// cache's account: the long-take timing's contrast.
    #[cfg(test)]
    pub(crate) fn clear(&self) {
        self.hashes.borrow_mut().clear();
        self.automation.borrow_mut().clear();
    }
}

/// One kind of shared list's hashes during a fingerprint: the last one's to
/// reuse, and this one's to keep, which drops those no longer in the project.
struct Hashes<T> {
    /// The last fingerprint's, by address.
    last: HashMap<usize, (T, u64)>,
    /// This one's.
    next: HashMap<usize, (T, u64)>,
}

impl<T: Clone> Hashes<T> {
    /// Takes the last fingerprint's hashes out of `cache`.
    fn after(cache: &RefCell<HashMap<usize, (T, u64)>>) -> Self {
        let last = cache.take();
        Self {
            next: HashMap::with_capacity(last.len()),
            last,
        }
    }

    /// The hash of `list` at `address`: the last fingerprint's when it is
    /// still there, else from `hash`.
    fn hash(&mut self, address: usize, list: &T, hash: impl Fn(&T) -> u64) -> u64 {
        let last = &self.last;
        let hashed = self.next.entry(address).or_insert_with(|| {
            let known = last.get(&address).map(|&(_, hash)| hash);
            (list.clone(), known.unwrap_or_else(|| hash(list)))
        });
        hashed.1
    }
}

/// Where `events` live: the cache's key.
fn address(events: &Arc<Vec<Event>>) -> usize {
    Arc::as_ptr(events).addr()
}

/// A hash of everything `sequencer`'s project would write to disk but the
/// plugins' state blobs: two projects with the same fingerprint save the same
/// file, presets aside.
///
/// Every field of `ProjectData` belongs here: a new one is hashed too, and a
/// test stops the build until it is (`every_saved_field_is_listed`). The
/// blobs are left out because plenty of plugins write a different one on
/// every save of an unchanged preset (Nexus encrypts it afresh, DUNE
/// recompresses it), so they would make such a project always look changed.
/// Where the hand left each knob counts though it is never written
/// (`Track::knobs_by_hand`): a hand turn changes the plugin's state, which is
/// saved, while playback's never asks to save. So does each preset the plugin
/// says it loaded (`Track::plugin_changes`).
///
/// Clips whose events are unchanged since the last call reuse their hash
/// ([`FingerprintCache`]); the result is the same as hashing them all.
///
/// Stable within one run only — never persisted.
pub(crate) fn fingerprint(sequencer: &Sequencer) -> u64 {
    let cache = sequencer.fingerprint_cache();
    let mut events_hashes = Hashes::after(&cache.hashes);
    let mut automation_hashes = Hashes::after(&cache.automation);
    let hash = hash_project(
        sequencer,
        |events| events_hashes.hash(address(events), events, |events| hash_events(events)),
        |automation| automation_hashes.hash(automation.address(), automation, hash_automation),
    );
    cache.hashes.replace(events_hashes.next);
    cache.automation.replace(automation_hashes.next);
    hash
}

/// The fingerprint of `sequencer`'s project, each clip's events hashed by
/// `events_hash` and each track's automation by `automation_hash`.
fn hash_project(
    sequencer: &Sequencer,
    mut events_hash: impl FnMut(&Arc<Vec<Event>>) -> u64,
    mut automation_hash: impl FnMut(&Automation) -> u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    let meter = sequencer.meter();
    (
        sequencer.tempo_map(),
        meter.numerator(),
        meter.denominator(),
        sequencer.performance_lane_key_length(),
        sequencer.performance_lane_launch_quantize(),
        sequencer.region_start(),
        sequencer.region_end(),
        sequencer.markers(),
        sequencer.tracks().len(),
    )
        .hash(&mut hasher);
    for (track_idx, track) in sequencer.tracks().iter().enumerate() {
        match track.output() {
            TrackOutput::MidiOut { channel } => channel.hash(&mut hasher),
            TrackOutput::Instrument(instrument) => (
                &instrument.bundle_path,
                &instrument.plugin_id,
                &instrument.display_name,
            )
                .hash(&mut hasher),
        }
        (
            sequencer.track_volume_db(track_idx).to_bits(),
            sequencer.track_pan(track_idx).to_bits(),
            sequencer.track_muted(track_idx),
            track.color_slot(),
            track.name(),
            track.plugin_changes(),
            track.clips().len(),
            automation_hash(track.automation()),
        )
            .hash(&mut hasher);
        for (param, by_hand) in track.knobs().iter().zip(track.knobs_by_hand()) {
            (param.map(|param| param.id), by_hand.map(f64::to_bits)).hash(&mut hasher);
        }
        for clip in track.clips() {
            (
                clip.start_tick(),
                clip.region().start(),
                clip.region().end(),
                clip.is_muted(),
                clip.swing_pct(),
                events_hash(sequencer.saved_events(clip)),
            )
                .hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// A hash of one clip's events, as a save writes them.
fn hash_events(events: &[Event]) -> u64 {
    let mut hasher = DefaultHasher::new();
    events.len().hash(&mut hasher);
    for event in events {
        (
            event.tick(),
            event.end_tick(),
            event.midi_message(),
            event.is_muted(),
        )
            .hash(&mut hasher);
    }
    hasher.finish()
}

/// A hash of one track's automation, as a save writes it.
fn hash_automation(automation: &Automation) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (param, moves) in automation.curves() {
        (param.id, moves.len()).hash(&mut hasher);
        for &(tick, value) in moves {
            (tick, value.to_bits()).hash(&mut hasher);
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use crate::core::project::dto::{
        AutomationData, ClipData, EventData, KnobData, MarkerData, MeterData, ProjectData,
        TempoChangeData, TrackData, TrackOutputData,
    };
    use crate::core::sequencer::test_support::{
        clip_at, note_off, note_on, stub_instrument, test_sequencer,
    };
    use crate::core::time::Meter;
    use crate::models::clip::Clip;
    use crate::models::event::Event;
    use crate::models::knobs::{UNASSIGNED_KNOBS, test_param};
    use crate::models::performance_lane::KeyLength;
    use crate::models::track::InstrumentRef;

    use super::*;

    /// The fingerprint as it was before [`fingerprint`] replaced it: the
    /// snapshot's JSON, blobs left out, then what the JSON never holds. What
    /// the direct hash is tested against.
    fn json_hash(sequencer: &Sequencer) -> u64 {
        let mut data = ProjectData::from_sequencer(sequencer);
        for track in &mut data.tracks {
            if let TrackOutputData::Instrument { state, .. } = &mut track.output {
                state.clear();
            }
        }
        let mut hasher = DefaultHasher::new();
        hasher.write(serde_json::to_string(&data).unwrap().as_bytes());
        for track in sequencer.tracks() {
            for by_hand in track.knobs_by_hand() {
                hasher.write_u64(by_hand.map_or(u64::MAX, f64::to_bits));
            }
            hasher.write_u32(track.plugin_changes());
        }
        hasher.finish()
    }

    /// The fingerprint with nothing reused: every clip's events hashed. What
    /// the cached one is tested against.
    fn full_hash(sequencer: &Sequencer) -> u64 {
        hash_project(sequencer, |events| hash_events(events), hash_automation)
    }

    /// The events [`project`]'s clip starts with.
    fn events() -> Vec<Event> {
        vec![note_on(0), note_off(240)]
    }

    /// A project with something in every field: a clip with notes on
    /// track 0, a plugin on track 1, a knob assigned and automated.
    fn project() -> Sequencer {
        let mut sequencer = test_sequencer();
        let mut clip = clip_at(0, 1920);
        clip.restore_events(events());
        sequencer.tracks_mut()[0].add_clip(&clip);
        sequencer.tracks_mut()[1].set_output(stub_instrument(vec![1, 2, 3]));
        let mut knobs = UNASSIGNED_KNOBS;
        knobs[0] = Some(test_param(714));
        sequencer.tracks_mut()[1].set_knobs(knobs);
        automate(&mut sequencer, 714, &[(10, 0.25), (20, 0.5)]);
        sequencer
    }

    /// Runs `edit` on [`project`]'s clip.
    fn edit_clip(sequencer: &mut Sequencer, edit: impl FnOnce(&mut Clip)) {
        let id = sequencer.tracks()[0].clips()[0].id();
        edit(sequencer.tracks_mut()[0].get_clip_by_id_mut(id).unwrap());
    }

    /// Gives [`project`]'s clip its [`events`] with `edit` made to them.
    fn edit_events(sequencer: &mut Sequencer, edit: impl FnOnce(&mut Vec<Event>)) {
        let mut list = events();
        edit(&mut list);
        edit_clip(sequencer, |clip| clip.restore_events(list));
    }

    /// Gives [`project`]'s track 1 `moves` of parameter `id`.
    fn automate(sequencer: &mut Sequencer, id: u32, moves: &[(i32, f64)]) {
        let automation = Automation::from_saved([(test_param(id), moves.to_vec())]);
        sequencer.tracks_mut()[1].set_automation(automation);
    }

    /// Replaces the plugin on [`project`]'s track 1 with `edit` of it.
    fn edit_plugin(sequencer: &mut Sequencer, edit: impl FnOnce(&mut InstrumentRef)) {
        let track = &mut sequencer.tracks_mut()[1];
        let mut output = track.output().clone();
        if let TrackOutput::Instrument(instrument) = &mut output {
            edit(instrument);
        }
        track.set_output(output);
    }

    /// One edit of [`project`], named for the failure message.
    type Change = (&'static str, fn(&mut Sequencer));

    /// One edit for each thing a project saves.
    const SAVED_CHANGES: &[Change] = &[
        ("tempo", |s| s.set_tempo(400_000)),
        ("a tempo section", |s| {
            let mut map = s.tempo_map().clone();
            map.add_change(3840);
            s.set_tempo_map(map);
        }),
        ("a tempo section's tempo", |s| {
            let mut map = s.tempo_map().clone();
            map.add_change(3840);
            map.set_section_tempo(3840, 400_000);
            s.set_tempo_map(map);
        }),
        ("meter", |s| s.set_meter(Meter::new(3, 4).unwrap())),
        ("performance-lane key length", |s| {
            s.set_performance_lane_key_length(KeyLength::HalfBar);
        }),
        ("performance-lane launch quantize", |s| {
            s.set_performance_lane_launch_quantize(false);
        }),
        ("region start", |s| s.set_global_region(480, s.region_end())),
        ("region end", |s| s.set_global_region(0, 1920)),
        ("a marker", |s| s.markers_mut().set(1, 960)),
        ("track count", |s| s.set_track_count(5)),
        ("channel", |s| {
            s.tracks_mut()[0].set_output(TrackOutput::MidiOut { channel: 9 });
        }),
        ("a plugin in place of MIDI", |s| {
            s.tracks_mut()[0].set_output(stub_instrument(Vec::new()));
        }),
        ("bundle path", |s| {
            edit_plugin(s, |i| i.bundle_path = "/y.clap".into());
        }),
        ("plugin id", |s| {
            edit_plugin(s, |i| i.plugin_id = "b".into())
        }),
        ("plugin name", |s| {
            edit_plugin(s, |i| i.display_name = "B".into());
        }),
        ("volume", |s| s.set_track_volume(0, -3.0)),
        ("pan", |s| s.set_track_pan(0, 0.5)),
        ("track mute", |s| s.set_track_muted(0, true)),
        ("colour", |s| s.tracks_mut()[0].set_color_slot(7)),
        ("track name", |s| {
            s.tracks_mut()[1].set_name(Some("Bass".to_owned()));
        }),
        ("knob", |s| {
            let mut knobs = UNASSIGNED_KNOBS;
            knobs[1] = Some(test_param(714));
            s.tracks_mut()[1].set_knobs(knobs);
        }),
        ("a hand turn", |s| s.turn_knob(0, 0, 0.25, 0)),
        ("a preset loaded", |s| s.count_plugin_change(0)),
        ("another clip", |s| {
            s.tracks_mut()[0].add_clip(&clip_at(3840, 1920));
        }),
        ("clip start", |s| edit_clip(s, |c| c.set_start_tick(480))),
        ("clip region start", |s| {
            edit_clip(s, |c| {
                c.region_mut().set_region(Some(10), Some(1920));
            });
        }),
        ("clip region end", |s| {
            edit_clip(s, |c| {
                c.region_mut().set_region(Some(0), Some(960));
            });
        }),
        ("clip mute", |s| edit_clip(s, |c| c.set_muted(true))),
        ("swing", |s| edit_clip(s, |c| c.set_swing_pct(60))),
        ("event tick", |s| edit_events(s, |e| e[0] = note_on(5))),
        ("note length", |s| edit_events(s, |e| e[0].set_length(120))),
        ("event bytes", |s| {
            edit_events(s, |e| e[0] = Event::new(0, 0, vec![0x90, 61, 100]));
        }),
        ("event mute", |s| edit_events(s, |e| e[0].set_muted(true))),
        ("automation value", |s| {
            automate(s, 714, &[(10, 0.25), (20, 0.75)]);
        }),
        ("automation tick", |s| {
            automate(s, 714, &[(10, 0.25), (21, 0.5)]);
        }),
        ("automation parameter", |s| {
            automate(s, 715, &[(10, 0.25), (20, 0.5)]);
        }),
        ("one move fewer", |s| automate(s, 714, &[(10, 0.25)])),
        ("one event fewer", |s| {
            edit_events(s, |e| {
                e.pop();
            });
        }),
    ];

    /// What a project doesn't save, or that the check leaves out.
    const UNSAVED_CHANGES: &[Change] = &[
        ("cursor", |s| s.set_cursor_tick(480)),
        ("solo", |s| s.set_track_soloed(0, true)),
        ("plugin state", |s| {
            edit_plugin(s, |i| i.state = [9, 9].into())
        }),
    ];

    /// The same project hashes the same, however it was built.
    #[test]
    fn a_project_fingerprints_the_same_each_time() {
        assert_eq!(fingerprint(&project()), fingerprint(&project()));
    }

    /// Each thing a project saves changes both the direct hash and the JSON
    /// one (`archive/410-crash-recovery.md` decision 4).
    #[test]
    fn the_direct_hash_sees_every_change_the_json_does() {
        let direct = fingerprint(&project());
        let json = json_hash(&project());
        for (name, change) in SAVED_CHANGES {
            let mut sequencer = project();
            change(&mut sequencer);
            assert_ne!(fingerprint(&sequencer), direct, "direct: {name}");
            assert_ne!(json_hash(&sequencer), json, "json: {name}");
        }
    }

    /// Transient state changes neither hash, and nor does a state blob: a
    /// plugin that writes a different one for the same preset on every save
    /// must not make the project look changed.
    #[test]
    fn neither_hash_sees_what_a_save_leaves_out() {
        let direct = fingerprint(&project());
        let json = json_hash(&project());
        for (name, change) in UNSAVED_CHANGES {
            let mut sequencer = project();
            change(&mut sequencer);
            assert_eq!(fingerprint(&sequencer), direct, "direct: {name}");
            assert_eq!(json_hash(&sequencer), json, "json: {name}");
        }
    }

    /// After any change, a fingerprint reusing the last one's hashes equals
    /// one hashing everything (`archive/420-large-projects.md` decision 8).
    #[test]
    fn the_cached_fingerprint_equals_a_full_hash() {
        for (name, change) in SAVED_CHANGES.iter().chain(UNSAVED_CHANGES) {
            let mut sequencer = project();
            fingerprint(&sequencer);
            change(&mut sequencer);
            assert_eq!(fingerprint(&sequencer), full_hash(&sequencer), "{name}");
        }
    }

    /// An edit made in place, through `Arc::make_mut`, copies the events the
    /// cache holds rather than changing them under it, so the clip is hashed
    /// again; the clip it didn't touch keeps the allocation the cache holds.
    #[test]
    fn an_edit_in_place_is_hashed_again() {
        let mut sequencer = project();
        sequencer.tracks_mut()[0].add_clip(&clip_at(3840, 1920));
        let before = fingerprint(&sequencer);
        let untouched = Arc::clone(sequencer.tracks()[0].clips()[1].shared_events());
        let cached = |sequencer: &Sequencer, clip: usize| {
            let events = sequencer.tracks()[0].clips()[clip].shared_events();
            sequencer.fingerprint_cache().holds(events)
        };
        assert!(cached(&sequencer, 0));

        edit_clip(&mut sequencer, |clip| clip.shift_event_space(480));
        assert!(!cached(&sequencer, 0));
        assert!(cached(&sequencer, 1));
        assert!(Arc::ptr_eq(
            &untouched,
            sequencer.tracks()[0].clips()[1].shared_events()
        ));

        let after = fingerprint(&sequencer);
        assert_ne!(after, before);
        assert_eq!(after, full_hash(&sequencer));
    }

    /// A copy of a clip shares its events, and so their entry in the cache:
    /// a duplicate isn't hashed again.
    #[test]
    fn a_copy_shares_its_clips_hash() {
        let mut sequencer = project();
        let mut copy = sequencer.tracks()[0].clips()[0].clone();
        copy.generate_new_id();
        copy.set_start_tick(3840);
        sequencer.tracks_mut()[0].add_clip(&copy);
        let hash = fingerprint(&sequencer);
        assert_eq!(sequencer.fingerprint_cache().hashes.borrow().len(), 1);
        assert_eq!(hash, full_hash(&sequencer));
    }

    /// A count or a value that goes back goes back to the same hash, so
    /// undoing to the saved state counts as no change.
    #[test]
    fn undoing_a_change_restores_the_fingerprint() {
        let mut sequencer = project();
        let saved = fingerprint(&sequencer);
        let tempo = sequencer.tempo_us();
        sequencer.set_tempo(tempo + 1);
        assert_ne!(fingerprint(&sequencer), saved);
        sequencer.set_tempo(tempo);
        assert_eq!(fingerprint(&sequencer), saved);
    }

    /// Every field the project file has, named without a `..`: a new one
    /// stops this compiling until it is added here, and to [`fingerprint`]
    /// and `SAVED_CHANGES` with it. Never called.
    #[allow(dead_code)]
    fn every_saved_field_is_listed(data: ProjectData) {
        let ProjectData {
            // Neither is hashed: they say how the file was written, not what
            // the project holds (`archive/620-stable-project-file.md` decision 4).
            format: _,
            saved_by: _,
            tempo_us: _,
            tempo_changes,
            meter,
            performance_lane_key_length: _,
            performance_lane_launch_quantize: _,
            region_start: _,
            region_end: _,
            tracks,
            markers,
        } = data;
        for MarkerData {
            number: _,
            tick: _,
            name: _,
        } in markers
        {}
        for TempoChangeData {
            tick: _,
            tempo_us: _,
        } in tempo_changes
        {}
        let [
            MeterData {
                bar_index: _,
                numerator: _,
                denominator: _,
            },
        ] = meter[..]
        else {
            return;
        };
        for track in tracks {
            let TrackData {
                output,
                volume_db: _,
                pan: _,
                muted: _,
                color: _,
                name: _,
                knobs,
                automation,
                clips,
            } = track;
            match output {
                TrackOutputData::MidiOut { channel: _ } => {}
                TrackOutputData::Instrument {
                    bundle_path: _,
                    plugin_id: _,
                    display_name: _,
                    state: _,
                } => {}
            }
            for KnobData { param: _ } in knobs {}
            for AutomationData { param: _, moves: _ } in automation {}
            for clip in clips {
                let ClipData {
                    start_tick: _,
                    region_start: _,
                    region_end: _,
                    muted: _,
                    swing_pct: _,
                    events,
                } = clip;
                for event in events {
                    let EventData {
                        tick: _,
                        length: _,
                        midi_message: _,
                        muted: _,
                    } = event;
                }
            }
        }
    }
}
