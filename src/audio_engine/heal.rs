//! An engine for every song (WL Studio): where a song holds something the engine refuses (a clip without a length, a
//! value that is no number, an effect that will not start), what it refuses is left out and the rest plays. Before, the
//! engine of the song that was open went on playing in place of the one just opened.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use super::{EngineError, LiveInput, SampleCache, SongAudioEngine};
use crate::song::{Channel, Event, LaneKind, Song};

/// What the last healed engine left out, for [`take_left_out`], and what was told before.
static LEFT_OUT: Mutex<(Vec<String>, bool)> = Mutex::new((Vec::new(), false));

/// What the engine built last had to leave out, once for each change of it.
pub fn take_left_out() -> Vec<String> {
    let mut held = LEFT_OUT.lock().unwrap_or_else(|e| e.into_inner());
    match std::mem::take(&mut held.1) {
        true => held.0.clone(),
        false => Vec::new(),
    }
}

fn report(lines: Vec<String>) {
    let mut held = LEFT_OUT.lock().unwrap_or_else(|e| e.into_inner());
    if held.0 != lines {
        *held = (lines.clone(), !lines.is_empty());
    }
}

/// Why a build failed: an error, or a panic (`None`).
type Failure = Option<EngineError>;

impl SongAudioEngine {
    /// [`Self::with_input`] for `song` or, where that fails, for what of it plays: never an error but for an output
    /// rate that is none.
    pub fn playing(
        song: &Song,
        sample_rate: f32,
        samples: &SampleCache,
        input: Option<&LiveInput>,
    ) -> Result<Self, EngineError> {
        let build = |song: &Song| -> Result<Self, Failure> {
            catch_unwind(AssertUnwindSafe(|| {
                Self::with_input(song, sample_rate, samples, input)
            }))
            .unwrap_or(Err(EngineError::InvalidTiming))
            .map_err(Some)
        };
        if let Ok(engine) = build(song) {
            report(Vec::new());
            return Ok(engine);
        }
        if !sample_rate.is_finite() || sample_rate <= 0.0 {
            return Err(EngineError::InvalidTiming);
        }
        let mut healed = song.clone();
        let mut lines = clean(&mut healed);
        if let Ok(engine) = build(&healed) {
            report(lines);
            return Ok(engine);
        }
        // Each channel alone among empty ones: what of it does not build goes.
        let mut empty = healed.clone();
        empty.channels.iter_mut().for_each(bare);
        for index in 0..healed.channels.len() {
            let whole = healed.channels[index].clone();
            let builds = |channel: &Channel| {
                let mut alone = empty.clone();
                alone.channels[index] = channel.clone();
                build(&alone).is_ok()
            };
            if builds(&whole) {
                continue;
            }
            healed.channels[index] = part(&whole, builds, &mut lines);
        }
        if let Ok(engine) = build(&healed) {
            report(lines);
            return Ok(engine);
        }
        // Too much for one engine altogether: the channels in order, as many as play together.
        let mut fits = empty.clone();
        for index in 0..healed.channels.len() {
            let before = std::mem::replace(&mut fits.channels[index], healed.channels[index].clone());
            if build(&fits).is_err() {
                lines.push(format!("{}: the whole channel", before.name));
                fits.channels[index] = before;
            }
        }
        let engine = build(&fits).map_err(|err| err.unwrap_or(EngineError::InvalidTiming))?;
        report(lines);
        Ok(engine)
    }
}

/// Leaves `channel` its name and strip alone.
fn bare(channel: &mut Channel) {
    channel.rack.modules.clear();
    channel.drum_kit = None;
    channel.lanes.iter_mut().for_each(|lane| lane.clips.clear());
}

/// As much of `channel` as `builds`: without the module or the lane that does not, else its strip alone.
fn part(channel: &Channel, builds: impl Fn(&Channel) -> bool, lines: &mut Vec<String>) -> Channel {
    let name = &channel.name;
    for at in 0..channel.rack.modules.len() {
        let mut less = channel.clone();
        let gone = less.rack.modules.remove(at);
        if builds(&less) {
            lines.push(format!("{name}: {}", gone.title()));
            return less;
        }
    }
    let mut kept = channel.clone();
    bare(&mut kept);
    let mut left = 0;
    for (at, module) in channel.rack.modules.iter().enumerate() {
        kept.rack.modules.push(module.clone());
        if !builds(&kept) {
            kept.rack.modules.pop();
            lines.push(format!("{name}: {}", channel.rack.modules[at].title()));
        }
    }
    kept.drum_kit.clone_from(&channel.drum_kit);
    if !builds(&kept) {
        kept.drum_kit = None;
        lines.push(format!("{name}: its drum kit"));
    }
    for (at, lane) in channel.lanes.iter().enumerate() {
        kept.lanes[at].clips.clone_from(&lane.clips);
        if !builds(&kept) {
            kept.lanes[at].clips.clear();
            left += lane.clips.len();
        }
    }
    if left > 0 {
        lines.push(format!("{name}: {left} clip(s)"));
    }
    kept
}

/// Mends what the engine is known to refuse: numbers that are none or out of range, clips without a length.
fn clean(song: &mut Song) -> Vec<String> {
    let mut lines = Vec::new();
    if !song.tempo_bpm.is_finite() || song.tempo_bpm <= 0.0 {
        song.tempo_bpm = 120.0;
        lines.push("The tempo (120 BPM instead)".into());
    }
    let unit = |v: &mut f32| *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    for channel in &mut song.channels {
        channel.params.0.iter_mut().for_each(unit);
        for module in &mut channel.rack.modules {
            module.params.iter_mut().for_each(unit);
            module.common.0.iter_mut().for_each(unit);
        }
        if let Some(kit) = &mut channel.drum_kit {
            (kit.slots.iter_mut()).for_each(|slot| slot.params.iter_mut().for_each(unit));
        }
        let mut gone = 0;
        for lane in &mut channel.lanes {
            let before = lane.clips.len();
            lane.clips.retain(|clip| {
                let numbers = [
                    clip.visible_ticks(),
                    clip.loop_len_beats,
                    clip.offset_beats,
                ];
                clip.loop_ticks().is_some()
                    && numbers.iter().all(|n| n.is_finite())
                    && clip.visible_ticks() > 0.0
            });
            gone += before - lane.clips.len();
            for clip in &mut lane.clips {
                for event in &mut clip.events {
                    if let Event::Automation { value, .. } = event {
                        unit(value);
                    }
                }
                if lane.kind == LaneKind::Notes {
                    (clip.events)
                        .retain(|e| !matches!(e, Event::Note { key, .. } if *key > 127));
                }
            }
        }
        if gone > 0 {
            lines.push(format!("{}: {gone} clip(s) without a length", channel.name));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{AutomationTarget, ChannelKind, SynthKind};

    /// A song whose parts the engine refuses still gets an engine of its own, with the rest of it.
    #[test]
    fn a_song_the_engine_refuses_plays_without_the_part_refused() {
        let mut song = Song::default();
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        let note = Event::Note {
            pos: 0,
            len_beats: 1.0,
            key: 60,
            velocity: 200,
            pan: 128,
            slide: false,
        };
        for channel in [1, 2] {
            let clip = song.channels[channel].lanes[0].add_clip(0, 4.0);
            clip.events = vec![note.clone()];
        }
        let target = AutomationTarget {
            instance_id: 0,
            param: 0,
        };
        song.channels[1].add_automation_lane(target);
        let lane = song.channels[1].lanes.last_mut().expect("added");
        lane.add_clip(0, 4.0).events = vec![Event::Automation {
            pos: 0,
            value: f32::NAN,
            control: true,
        }];
        song.channels[2].lanes[0].add_clip(1000, 4.0).offset_beats = f64::INFINITY;
        let samples = SampleCache::default();
        assert!(SongAudioEngine::with_input(&song, 48_000.0, &samples, None).is_err());
        let engine = SongAudioEngine::playing(&song, 48_000.0, &samples, None);
        assert!(engine.is_ok());
        let told = take_left_out();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(take_left_out().is_empty(), "told once");
    }
}
