//! The steps that bring an older project file's JSON to the next format
//! (`archive/620-stable-project-file.md` decision 7), one function each, listed in
//! [`MIGRATIONS`](super::format). A step reads the file as it stood when its
//! format was current, so it names keys as strings and touches no DTO: those
//! move on, and the step must not.

use serde_json::{Value, json};

use crate::models::knobs::plugin_tag;

/// A clip's parameter move, as a format-2 file has it: the parameter, where
/// it sounded in the arrangement, and its value.
type SoundedMove = (u64, i64, f64);

/// Format 2 to 3: the parameter moves leave the clips for their track
/// (`archive/730-track-automation.md` decision 24). What a clip played goes where it
/// sounded: the moves inside its window, after the value in force at its
/// start. What it never played is dropped: moves outside the window, muted
/// ones, all of a muted clip's, and those of a parameter no knob of the track
/// held.
pub(super) fn automation_to_tracks(mut project: Value) -> Value {
    let tracks = project.get_mut("tracks").and_then(Value::as_array_mut);
    for track in tracks.into_iter().flatten() {
        let curves = track_curves(track);
        let clips = track.get_mut("clips").and_then(Value::as_array_mut);
        for clip in clips.into_iter().flatten() {
            if let Some(events) = clip.get_mut("events").and_then(Value::as_array_mut) {
                events.retain(|event| event.get("param_move").is_none_or(Value::is_null));
            }
        }
        if !curves.is_empty()
            && let Some(fields) = track.as_object_mut()
        {
            fields.insert("automation".to_owned(), Value::Array(curves));
        }
    }
    project
}

/// The `automation` of a format-2 `track`, from its clips.
fn track_curves(track: &Value) -> Vec<Value> {
    let Some(plugin_id) = track["output"]["plugin_id"].as_str() else {
        return Vec::new();
    };
    let plugin = u64::from(plugin_tag(plugin_id));
    let knobs: Vec<u64> = array(&track["knobs"])
        .filter_map(|knob| knob["param"].as_u64())
        .collect();
    let mut clips: Vec<&Value> = array(&track["clips"])
        .filter(|clip| clip["muted"] != true)
        .collect();
    clips.sort_by_key(|clip| clip["start_tick"].as_i64());
    let sounded: Vec<SoundedMove> = clips
        .into_iter()
        .flat_map(|clip| sounded_moves(clip, plugin))
        .collect();
    knobs
        .into_iter()
        .filter_map(|param| {
            let moves: Vec<Value> = sounded
                .iter()
                .filter(|(of, ..)| *of == param)
                .map(|(_, tick, value)| json!([tick, value]))
                .collect();
            (!moves.is_empty()).then(|| json!({ "param": param, "moves": moves }))
        })
        .collect()
}

/// The moves of `plugin`'s parameters a format-2 `clip` played, in tick
/// order, the values in force at its start first.
fn sounded_moves(clip: &Value, plugin: u64) -> Vec<SoundedMove> {
    let tick_of = |key: &str| clip[key].as_i64().unwrap_or_default();
    let (start, end) = (tick_of("region_start"), tick_of("region_end"));
    let placed = tick_of("start_tick") - start;
    let mut moves: Vec<SoundedMove> = array(&clip["events"])
        .filter(|event| event["muted"] != true)
        .filter_map(|event| {
            let moved = event.get("param_move")?;
            // Absent means the track's own plugin.
            let own = moved["plugin"].as_u64().is_none_or(|tag| tag == plugin);
            let tick = event["tick"].as_i64().filter(|&tick| own && tick < end)?;
            Some((moved["param"].as_u64()?, tick, moved["value"].as_f64()?))
        })
        .collect();
    moves.sort_by_key(|&(_, tick, _)| tick);
    // Of those up to the window's start, each parameter's last is in force
    // there.
    let inside = moves.partition_point(|&(_, tick, _)| tick <= start);
    let mut sounded: Vec<SoundedMove> = Vec::new();
    for &(param, _, value) in moves[..inside].iter().rev() {
        if sounded.iter().all(|(of, ..)| *of != param) {
            sounded.push((param, start, value));
        }
    }
    sounded.extend(&moves[inside..]);
    for (_, tick, _) in &mut sounded {
        *tick += placed;
    }
    sounded
}

/// The items of `value`; none when it is no list.
fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYNTH: &str = "com.example.synth";

    /// A parameter move as a format-2 clip has it.
    fn moved(tick: i64, param: u64, plugin: &str, value: f64) -> Value {
        json!({
            "tick": tick, "length": 0, "muted": false,
            "param_move": { "param": param, "plugin": plugin_tag(plugin), "value": value },
        })
    }

    fn clip(start: i64, region: (i64, i64), muted: bool, events: &[Value]) -> Value {
        json!({
            "start_tick": start, "region_start": region.0, "region_end": region.1,
            "muted": muted, "events": events,
        })
    }

    /// A format-2 project of one track on [`SYNTH`], knobs on parameters 7
    /// and 8.
    fn project(clips: &[Value]) -> Value {
        json!({ "tracks": [{
            "output": { "type": "Instrument", "plugin_id": SYNTH },
            "knobs": [{ "param": 7 }, {}, { "param": 8 }],
            "clips": clips,
        }] })
    }

    /// The migrated track's automation.
    fn automation(clips: &[Value]) -> Value {
        automation_to_tracks(project(clips))["tracks"][0]["automation"].clone()
    }

    /// A trimmed clip plays the value in force at its start, then the moves
    /// in its window, at the place they sounded.
    #[test]
    fn a_trimmed_clips_moves_land_where_they_sounded() {
        let events = [
            moved(0, 7, SYNTH, 0.1),
            moved(100, 7, SYNTH, 0.2),
            moved(500, 7, SYNTH, 0.3),
            moved(2000, 7, SYNTH, 0.9),
            moved(600, 8, SYNTH, 0.4),
        ];
        assert_eq!(
            automation(&[clip(4000, (480, 2000), false, &events)]),
            json!([
                { "param": 7, "moves": [[4000, 0.2], [4020, 0.3]] },
                { "param": 8, "moves": [[4120, 0.4]] },
            ])
        );
    }

    /// Two clips out of order in the file, with a gap between: each brings
    /// its own, and nothing is written in the gap.
    #[test]
    fn clips_follow_each_other_along_the_track() {
        let late = clip(9000, (0, 1000), false, &[moved(0, 7, SYNTH, 0.6)]);
        let early = clip(0, (0, 1000), false, &[moved(10, 7, SYNTH, 0.5)]);
        assert_eq!(
            automation(&[late, early]),
            json!([{ "param": 7, "moves": [[10, 0.5], [9000, 0.6]] }])
        );
    }

    /// What no one heard is dropped: a muted clip's, a muted move, another
    /// plugin's, a parameter on no knob.
    #[test]
    fn moves_that_never_sounded_are_dropped() {
        let mut muted = moved(20, 7, SYNTH, 0.5);
        muted["muted"] = json!(true);
        let clips = [
            clip(0, (0, 1000), true, &[moved(0, 7, SYNTH, 0.5)]),
            clip(
                1000,
                (0, 1000),
                false,
                &[
                    muted,
                    moved(30, 7, "com.example.other", 0.5),
                    moved(40, 9, SYNTH, 0.5),
                ],
            ),
        ];
        let migrated = automation_to_tracks(project(&clips));
        let track = &migrated["tracks"][0];
        assert!(track.get("automation").is_none());
        for clip in array(&track["clips"]) {
            assert_eq!(clip["events"], json!([]));
        }
    }

    /// Notes and wheels stay; a move with no plugin named is the track's
    /// own, as in the first projects with knobs.
    #[test]
    fn the_midi_stays_and_an_unnamed_plugin_is_the_tracks() {
        let note = json!({ "tick": 0, "length": 10, "midi_message": [144, 60, 100] });
        let mut unnamed = moved(5, 7, SYNTH, 0.5);
        unnamed["param_move"]
            .as_object_mut()
            .unwrap()
            .remove("plugin");
        let migrated = automation_to_tracks(project(&[clip(
            0,
            (0, 1000),
            false,
            &[note.clone(), unnamed],
        )]));
        let track = &migrated["tracks"][0];
        assert_eq!(track["clips"][0]["events"], json!([note]));
        assert_eq!(track["automation"][0]["moves"], json!([[5, 0.5]]));
    }

    /// A file that isn't shaped like a project is left for the parse to
    /// refuse.
    #[test]
    fn a_misshapen_file_is_left_alone() {
        for file in [
            json!(null),
            json!({ "tracks": 3 }),
            json!({ "tracks": [4] }),
        ] {
            assert_eq!(automation_to_tracks(file.clone()), file);
        }
    }
}
