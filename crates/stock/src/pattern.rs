//! WL Beat Bender: the last two bars played back along a pattern in time (repeats, half speed, reverse, scratches, tape
//! stops), and a pattern in volume (gates, pumps, swells). The patterns of its bank are WL Studio's own. A project's Gross
//! Beat brings its own ones with it, in its state, after the bank's: slots 36 to 71 here.

use std::f64::consts::TAU;

use lemon_small_fx::Display;
use os_dsp::curve::{Curve, MAP, map_table};
use os_dsp::num::Reader;
use os_ui::{Canvas, Rect};

use crate::dsp::Line;
use crate::plugin::{Engine, Song, param};
use crate::unit::Unit;

/// The slots of one kind, in the bank and in a project's state.
pub const SLOTS: usize = 36;
/// The beats of a pattern, and those the sound goes back at most.
const BEATS: f64 = 4.0;
const BACK: f64 = 8.0;
/// The steps of a pattern's table.
const STEPS: usize = 4096;

/// A pattern in time.
#[derive(Clone, Copy)]
enum Time {
    /// This many beats late.
    Late(f64),
    /// At this speed, starting over every so many beats.
    Speed(f64, f64),
    /// Backwards, piece by piece of so many beats.
    Reverse(f64),
    /// The first `.0` beats of every `.1` over and over.
    Repeat(f64, f64),
    /// As a repeat, in the last `.1` beats of the bar only.
    Fill(f64, f64),
    /// As a fill, the pieces halving: a build-up.
    Roll,
    /// The record moved to and fro: `.0` times a beat, `.1` beats deep.
    Scratch(f64, f64),
    /// The tape slows to a stop over the last `.0` beats.
    Stop(f64),
    /// The tape gets up to speed over the first `.0` beats.
    Start(f64),
    /// Step k of a bar's 16 plays step `.0[k]`.
    Steps(&'static [u8; 16]),
    /// Backwards in the last `.0` beats.
    Tail(f64),
}

impl Time {
    /// The beats behind at beat `b` of the bar.
    fn behind(self, b: f64) -> f64 {
        match self {
            Time::Late(by) => by,
            Time::Speed(speed, every) => (b % every) * (1.0 - speed),
            // A piece can be played backwards once it is over.
            Time::Reverse(piece) => 2.0 * (b % piece),
            Time::Repeat(piece, every) => ((b % every) / piece).floor() * piece,
            Time::Fill(piece, last) => {
                let at = b - (BEATS - last);
                (at / piece).floor().max(0.0) * piece
            }
            Time::Roll => {
                let (mut from, mut len, mut piece) = (0.0, 2.0, 0.5);
                while b >= from + len && len > 0.25 {
                    from += len;
                    (len, piece) = (len / 2.0, piece / 2.0);
                }
                let at = ((b - from) / piece).floor() * piece;
                from + at
            }
            Time::Scratch(times, deep) => deep * (0.5 - 0.5 * (TAU * times * b).cos()),
            Time::Stop(last) => {
                let at = (b - (BEATS - last)).max(0.0);
                at * at / (2.0 * last)
            }
            Time::Start(first) => {
                let left = (first - b).max(0.0);
                left * left / (2.0 * first)
            }
            Time::Steps(steps) => {
                let k = ((b * 4.0) as usize).min(15);
                (k as f64 - f64::from(steps[k])) / 4.0
            }
            Time::Tail(last) => 2.0 * (b - (BEATS - last)).max(0.0),
        }
    }
}

/// A pattern in volume.
#[derive(Clone, Copy)]
enum Level {
    Full,
    Silent,
    /// Open for `.1` of every `.0` beats.
    Gate(f64, f64),
    /// The sixteen steps that sound, first step first.
    Steps(&'static [u8; 16]),
    /// Down on every `.0` beats and up again, by the power `.1`.
    Pump(f64, f64),
    /// Falls away over every `.0` beats, by the power `.1`.
    Pluck(f64, f64),
    /// Up over every `.0` beats.
    Swell(f64),
    /// To and fro, `.0` times a beat, down to `.1`.
    Tremolo(f64, f64),
    In,
    Out,
    /// Silent in the last `.0` beats.
    Cut(f64),
}

impl Level {
    fn at(self, b: f64) -> f64 {
        match self {
            Level::Full => 1.0,
            Level::Silent => 0.0,
            Level::Gate(every, open) => f64::from((b % every) / every < open),
            Level::Steps(steps) => f64::from(steps[((b * 4.0) as usize).min(15)]),
            Level::Pump(every, power) => ((b % every) / every).powf(power),
            Level::Pluck(every, power) => (1.0 - (b % every) / every).powf(power),
            Level::Swell(every) => ((b % every) / every).powi(2),
            Level::Tremolo(times, low) => low + (1.0 - low) * (0.5 + 0.5 * (TAU * times * b).cos()),
            Level::In => b / BEATS,
            Level::Out => 1.0 - b / BEATS,
            Level::Cut(last) => f64::from(b < BEATS - last),
        }
    }
}

const TIMES: [(&str, Time); SLOTS] = [
    ("Straight", Time::Late(0.0)),
    ("Half speed, bar", Time::Speed(0.5, 4.0)),
    ("Half speed, 2 beats", Time::Speed(0.5, 2.0)),
    ("Half speed, beat", Time::Speed(0.5, 1.0)),
    ("Slow, two thirds", Time::Speed(2.0 / 3.0, 4.0)),
    ("Slow, a third", Time::Speed(1.0 / 3.0, 4.0)),
    ("Quarter speed", Time::Speed(0.25, 4.0)),
    ("Frozen beats", Time::Speed(0.05, 1.0)),
    ("Reverse, beat", Time::Reverse(1.0)),
    ("Reverse, 2 beats", Time::Reverse(2.0)),
    ("Reverse, bar", Time::Reverse(4.0)),
    ("Reverse, half beat", Time::Reverse(0.5)),
    ("Reverse the end", Time::Tail(1.0)),
    ("Repeat beat 1", Time::Repeat(1.0, 4.0)),
    ("Repeat 1/2 beat", Time::Repeat(0.5, 1.0)),
    ("Repeat 1/4 beat", Time::Repeat(0.25, 1.0)),
    ("Repeat 1/8 beat", Time::Repeat(0.125, 0.5)),
    ("Repeat 1/16 beat", Time::Repeat(0.0625, 0.5)),
    ("Repeat triplets", Time::Repeat(1.0 / 3.0, 2.0)),
    ("Repeat dotted", Time::Repeat(0.75, 4.0)),
    ("Fill, 1/4", Time::Fill(0.25, 1.0)),
    ("Fill, 1/8", Time::Fill(0.125, 1.0)),
    ("Fill, 2 beats", Time::Fill(0.5, 2.0)),
    ("Build-up", Time::Roll),
    ("Tape stop, beat", Time::Stop(1.0)),
    ("Tape stop, 2 beats", Time::Stop(2.0)),
    ("Tape stop, bar", Time::Stop(4.0)),
    ("Tape start", Time::Start(1.0)),
    ("Scratch, slow", Time::Scratch(1.0, 0.25)),
    ("Scratch, quick", Time::Scratch(2.0, 0.125)),
    ("Scratch, chirp", Time::Scratch(4.0, 0.0625)),
    ("Warble", Time::Scratch(3.0, 0.01)),
    (
        "Shuffle 1",
        Time::Steps(&[0, 1, 2, 0, 4, 5, 4, 4, 8, 9, 8, 9, 8, 9, 12, 12]),
    ),
    (
        "Shuffle 2",
        Time::Steps(&[0, 0, 2, 3, 0, 1, 6, 6, 8, 0, 10, 8, 4, 4, 0, 0]),
    ),
    ("A step late", Time::Late(0.25)),
    ("A beat late", Time::Late(1.0)),
];

const LEVELS: [(&str, Level); SLOTS] = [
    ("Full", Level::Full),
    ("Silent", Level::Silent),
    ("Gate 1 beat", Level::Gate(1.0, 0.5)),
    ("Gate 1/2 beat", Level::Gate(0.5, 0.5)),
    ("Gate 1/4 beat", Level::Gate(0.25, 0.5)),
    ("Gate 1/8 beat", Level::Gate(0.125, 0.5)),
    ("Gate triplets", Level::Gate(1.0 / 3.0, 0.5)),
    ("Gate short", Level::Gate(0.5, 0.25)),
    ("Gate long", Level::Gate(0.5, 0.75)),
    (
        "Trance 1",
        Level::Steps(&[1, 0, 1, 1, 0, 1, 1, 0, 1, 0, 1, 1, 0, 1, 0, 1]),
    ),
    (
        "Trance 2",
        Level::Steps(&[1, 1, 0, 1, 1, 0, 1, 0, 1, 1, 0, 1, 0, 1, 1, 0]),
    ),
    (
        "Trance 3",
        Level::Steps(&[1, 0, 0, 1, 0, 0, 1, 0, 1, 0, 0, 1, 0, 1, 0, 0]),
    ),
    (
        "Trance 4",
        Level::Steps(&[1, 1, 1, 0, 1, 1, 0, 1, 0, 1, 1, 0, 1, 0, 1, 0]),
    ),
    (
        "Off beats",
        Level::Steps(&[0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1]),
    ),
    (
        "Beats 2 and 4",
        Level::Steps(&[0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 1, 1, 1, 1]),
    ),
    ("Pump, quick", Level::Pump(1.0, 0.4)),
    ("Pump", Level::Pump(1.0, 1.0)),
    ("Pump, slow", Level::Pump(1.0, 2.0)),
    ("Pump 1/2 beat", Level::Pump(0.5, 1.0)),
    ("Pump 2 beats", Level::Pump(2.0, 1.0)),
    ("Pluck 1 beat", Level::Pluck(1.0, 2.0)),
    ("Pluck 1/2 beat", Level::Pluck(0.5, 2.0)),
    ("Pluck 1/4 beat", Level::Pluck(0.25, 2.0)),
    ("Pluck triplets", Level::Pluck(1.0 / 3.0, 2.0)),
    ("Swell 1 beat", Level::Swell(1.0)),
    ("Swell 2 beats", Level::Swell(2.0)),
    ("Swell bar", Level::Swell(4.0)),
    ("Tremolo 1 beat", Level::Tremolo(1.0, 0.3)),
    ("Tremolo 1/2 beat", Level::Tremolo(2.0, 0.3)),
    ("Tremolo 1/4 beat", Level::Tremolo(4.0, 0.2)),
    ("Tremolo 1/8 beat", Level::Tremolo(8.0, 0.0)),
    ("Fade in", Level::In),
    ("Fade out", Level::Out),
    ("Cut, last step", Level::Cut(0.25)),
    ("Cut, last beat", Level::Cut(1.0)),
    ("Cut, last 2 beats", Level::Cut(2.0)),
];

const fn names<const N: usize>(
    own: [&'static str; SLOTS],
    project: [&'static str; SLOTS],
) -> [&'static str; N] {
    let mut out = [""; N];
    let mut i = 0;
    while i < SLOTS {
        out[i] = own[i];
        out[SLOTS + i] = project[i];
        i += 1;
    }
    out
}

const PROJECT: [&str; SLOTS] = [
    "Project 1",
    "Project 2",
    "Project 3",
    "Project 4",
    "Project 5",
    "Project 6",
    "Project 7",
    "Project 8",
    "Project 9",
    "Project 10",
    "Project 11",
    "Project 12",
    "Project 13",
    "Project 14",
    "Project 15",
    "Project 16",
    "Project 17",
    "Project 18",
    "Project 19",
    "Project 20",
    "Project 21",
    "Project 22",
    "Project 23",
    "Project 24",
    "Project 25",
    "Project 26",
    "Project 27",
    "Project 28",
    "Project 29",
    "Project 30",
    "Project 31",
    "Project 32",
    "Project 33",
    "Project 34",
    "Project 35",
    "Project 36",
];

const TIME_NAMES: [&str; 2 * SLOTS] = {
    let mut own = [""; SLOTS];
    let mut i = 0;
    while i < SLOTS {
        own[i] = TIMES[i].0;
        i += 1;
    }
    names(own, PROJECT)
};
const LEVEL_NAMES: [&str; 2 * SLOTS] = {
    let mut own = [""; SLOTS];
    let mut i = 0;
    while i < SLOTS {
        own[i] = LEVELS[i].0;
        i += 1;
    }
    names(own, PROJECT)
};

/// Both patterns over the bar: the way back in time above, the volume under it.
fn draw(c: &mut Canvas, r: Rect, v: &[i32]) {
    use lemon_small_fx::view;
    let slot = |v: i32| usize::try_from(v).ok().filter(|&i| i < SLOTS);
    let (time, level) = (slot(v[0]), slot(v[1]));
    let half = Rect::new(r.x, r.y, r.w / 2.0 - 3.0, r.h);
    let other = Rect::new(r.x + r.w / 2.0 + 3.0, r.y, r.w / 2.0 - 3.0, r.h);
    if let Some(i) = time {
        // Drawn as in a sampler: where the sound is over the time that passes.
        view::transfer(c, half, 1.0, 1.05, |x| {
            let b = f64::from(x + 1.0) * BEATS / 2.0;
            ((b.min(3.999) - TIMES[i].1.behind(b.min(3.999))) / BEATS * 2.0 - 1.0) as f32
        });
    }
    if let Some(i) = level {
        view::transfer(c, other, 1.0, 1.05, |x| {
            let b = f64::from(x + 1.0) * BEATS / 2.0;
            (LEVELS[i].1.at(b.min(3.999)) * 2.0 - 1.0) as f32
        });
    }
}

const SHARE: Unit = Unit::Percent;

crate::stock! {
    beat_bender, "WL Beat Bender", "BEAT BENDER", "org.wlstudio.beat-bender",
    "WL Studio: time and volume patterns (repeats, half speed, reverse, scratches, gates, pumps)",
    instrument: false, columns: 4, top: 96.0,
    version: Some(8), fields: &[], tail: &[], blank: None,
    display: Some(Display { r: os_ui::Rect::new(8.0, 8.0, 578.0, 88.0), draw }),
    table: [
        param("time_slot", "Time pattern", "TIME", (0, 71), 0, Unit::Names(&TIME_NAMES)),
        param("volume_slot", "Volume pattern", "VOLUME", (0, 71), 0, Unit::Names(&LEVEL_NAMES)),
        param("time_mix", "Time mix", "TIME MIX", (0, 256), 256, SHARE),
        param("volume_mix", "Volume mix", "VOL MIX", (0, 256), 256, SHARE),
        param("attack", "Volume attack", "ATTACK", (0, 16384), 1765, SHARE),
        param("release", "Volume release", "RELEASE", (0, 16384), 1674, SHARE),
        param("tension", "Volume curve", "TENSION", (-256, 256), 0, Unit::Balance),
        param("offset", "Time offset", "OFFSET", (0, 256), 0, SHARE),
    ],
    engine: |rate| Box::new(Bender::new(rate)),
}

/// The patterns a project's state brings: 36 in time, then 36 in volume, each over the bar.
pub fn read(state: &[u8]) -> Vec<Vec<f32>> {
    let mut at = 49;
    let mut out = Vec::new();
    while out.len() < 2 * SLOTS {
        let Some(&len) = state.get(at) else { break };
        // The slot's own settings before its curve take 14 or 15 bytes.
        let from = at + 1 + usize::from(len);
        let head = [3, 0, 0, 0, 3, 0, 0, 0];
        let found = (from..from + 40).find(|&p| state.get(p..p + 8) == Some(&head));
        let Some(p) = found else { break };
        let mut reader = Reader::new(&state[p..]);
        let Some(mut curve) = Curve::read(&mut reader, MAP) else {
            break;
        };
        curve.keep_love_philter();
        out.push(map_table(&curve, 0.0, BEATS / STEPS as f64, STEPS));
        at = p + reader.at;
    }
    out
}

/// A project's state (Gross Beat's) with its slots after the bank's; `None` for one not read whole.
pub fn from_project(state: &[u8]) -> Option<Vec<u8>> {
    if state.len() < 49 || read(state).len() < 2 * SLOTS {
        return None;
    }
    let mut state = state.to_vec();
    for k in [1, 2] {
        let at = 4 * k;
        let slot = i32::from_le_bytes(state[at..at + 4].try_into().ok()?);
        let slot = slot.clamp(0, SLOTS as i32 - 1) + SLOTS as i32;
        state[at..at + 4].copy_from_slice(&slot.to_le_bytes());
    }
    Some(beat_bender::state_from_fl(&state))
}

struct Bender {
    rate: f32,
    lines: [Line; 2],
    /// The project's patterns, and the bank's as tables: time as `1 - beats behind / 8`, volume as it is.
    project: Vec<Vec<f32>>,
    v: [i32; 8],
    /// The two heads of the time pattern, in frames behind: the one that plays, and the one it fades from.
    head: f32,
    old: f32,
    /// 1: the new head alone.
    fade: f32,
    gain: f32,
    beat: f64,
}

impl Bender {
    fn new(rate: f32) -> Self {
        // Two bars at 60 bpm; slower songs go back as far as this.
        let frames = (8.5 * rate) as usize;
        Self {
            rate,
            lines: [Line::new(frames), Line::new(frames)],
            project: Vec::new(),
            v: [0; 8],
            head: 0.0,
            old: 0.0,
            fade: 1.0,
            gain: 1.0,
            beat: 0.0,
        }
    }

    /// Slot `slot`'s value at beat `b`: a project's table between its steps, but not over a jump.
    fn project_at(&self, slot: usize, b: f64) -> Option<f64> {
        let table = self.project.get(slot)?;
        let at = b / BEATS * STEPS as f64;
        let (i, part) = (at as usize, at.fract());
        let (a, z) = (f64::from(*table.get(i)?), f64::from(*table.get(i + 1)?));
        Some(if (a - z).abs() > 0.01 {
            a
        } else {
            a + (z - a) * part
        })
    }

    fn behind(&self, b: f64) -> f64 {
        let slot = self.v[0].max(0) as usize;
        match TIMES.get(slot) {
            Some((_, time)) => time.behind(b),
            None => self
                .project_at(slot - SLOTS, b)
                .map_or(0.0, |y| (1.0 - y) * BACK),
        }
    }

    fn level(&self, b: f64) -> f64 {
        let slot = self.v[1].max(0) as usize;
        match LEVELS.get(slot) {
            Some((_, level)) => level.at(b),
            None => self.project_at(slot, b).unwrap_or(1.0),
        }
    }
}

impl Engine for Bender {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
    }

    fn state(&mut self, state: &[u8]) {
        self.project = read(state);
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        (self.head, self.old, self.fade, self.gain) = (0.0, 0.0, 1.0, 1.0);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song) {
        let frame = song.tempo / 60.0 / f64::from(self.rate);
        let frames_a_beat = 1.0 / frame;
        if let Some(beat) = song.beat {
            self.beat = beat;
        }
        let share = |v: i32| (v as f32 / 256.0).clamp(0.0, 1.0);
        let (time_mix, volume_mix) = (share(self.v[2]), share(self.v[3]));
        // Up to half a second up and a second down.
        let glide = |v: i32, top: f32| {
            let part = (v as f32 / 16384.0).clamp(0.0, 1.0);
            1.0 - (-3.0 / ((0.0005 + top * part * part) * self.rate)).exp()
        };
        let (attack, release) = (glide(self.v[4], 0.5), glide(self.v[5], 1.0));
        let bend = (self.v[6] as f32 / -256.0).clamp(-1.0, 1.0).exp2();
        let offset = f64::from(share(self.v[7])) * BEATS;
        let step = 1.0 / (0.004 * self.rate);
        for (l, r) in left.iter_mut().zip(right) {
            self.lines[0].push(*l);
            self.lines[1].push(*r);
            // Without the song playing there is no bar to follow.
            let Some(_) = song.beat else {
                (self.head, self.old, self.fade) = (0.0, 0.0, 1.0);
                self.gain += (1.0 - self.gain) * attack;
                continue;
            };
            let b = (self.beat + offset).rem_euclid(BEATS);
            self.beat += frame;
            let want = (self.behind(b).clamp(0.0, BACK) * frames_a_beat) as f32;
            // A head that jumps is faded over to; one that moves is followed.
            if (want - self.head).abs() > 0.004 * self.rate && self.fade >= 1.0 {
                (self.old, self.fade) = (self.head, 0.0);
            }
            self.head = want;
            self.fade = (self.fade + step).min(1.0);
            let play = |line: &Line| {
                let new = line.read(self.head);
                match self.fade < 1.0 {
                    true => new * self.fade + line.read(self.old) * (1.0 - self.fade),
                    false => new,
                }
            };
            let wet = [play(&self.lines[0]), play(&self.lines[1])];
            let to = 1.0 + (self.level(b) as f32 - 1.0) * volume_mix;
            self.gain += (to - self.gain) * if to > self.gain { attack } else { release };
            let gain = if bend == 1.0 {
                self.gain
            } else {
                self.gain.powf(bend)
            };
            *l = (*l + (wet[0] - *l) * time_mix) * gain;
            *r = (*r + (wet[1] - *r) * time_mix) * gain;
        }
    }
}
