//! What came with 0.6.15: a three-band upward and downward compressor, a stage effect of twelve, a seven-band equalizer, a
//! many-voiced chorus, an exciter, a retrigger and a bass synthesizer of one voice that slides.

use std::f32::consts::{PI, TAU};

use crate::dsp::{Line, Mode, Reverb, Smooth, Split, Svf, blep, db, ratio, soft};
use crate::fx::{OFF_ON, PCT, TWO, part, pct};
use crate::plugin::{Engine, Song, param};
use crate::unit::Unit;

// ---------------------------------------------------------------------------------------------------------------------
// OTT

const K: (i32, i32) = (0, 1000);

crate::stock! {
    ott, "WL OTT", "OTT", "org.wlstudio.ott",
    "WL Studio: three-band compressor that lifts what is quiet and holds what is loud",
    instrument: false, columns: 5, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("depth", "Depth", "DEPTH", K, 500, Unit::Percent),
        param("time", "Time", "TIME", K, 500, Unit::Bend(1000.0, "%")),
        param("in_gain", "Gain in", "IN GAIN", K, 500, Unit::Swell(19.1)),
        param("out_gain", "Gain out", "OUT GAIN", K, 500, Unit::Swell(19.1)),
        param("upward", "Upward: how much the quiet is lifted", "UPWARD", K, 500, Unit::Span(200.0, "%")),
        param("downward", "Downward: how much the loud is held", "DOWNWARD", K, 500, Unit::Span(200.0, "%")),
        param("gain_l", "Low band's level", "LOW", K, 500, Unit::Swell(6.02)),
        param("gain_m", "Middle band's level", "MIDDLE", K, 500, Unit::Swell(6.02)),
        param("gain_h", "High band's level", "HIGH", K, 500, Unit::Swell(6.02)),
        param("thresh_l", "Low band's thresholds", "LOW THRESH", K, 500, Unit::Span(200.0, "%")),
        param("thresh_m", "Middle band's thresholds", "MID THRESH", K, 500, Unit::Span(200.0, "%")),
        param("thresh_h", "High band's thresholds", "HIGH THRESH", K, 500, Unit::Span(200.0, "%")),
        param("up_l", "Low band lifted", "LOW UP", (0, 1), 1, OFF_ON),
        param("up_m", "Middle band lifted", "MID UP", (0, 1), 1, OFF_ON),
        param("up_h", "High band lifted", "HIGH UP", (0, 1), 1, OFF_ON),
        param("down_l", "Low band held", "LOW DOWN", (0, 1), 1, OFF_ON),
        param("down_m", "Middle band held", "MID DOWN", (0, 1), 1, OFF_ON),
        param("down_h", "High band held", "HIGH DOWN", (0, 1), 1, OFF_ON),
    ],
    engine: |rate| Box::new(Ott::new(rate)),
}

/// A band: what is above `down` is held (at `ratio`), what is under `up` lifted, and all of it made up by `makeup`; the
/// times are in seconds. The numbers of the well-known multiband preset the effect is named after.
struct Band {
    down: f32,
    up: f32,
    ratio: f32,
    makeup: f32,
    attack: f32,
    release: f32,
}

const BANDS: [Band; 3] = [
    Band {
        down: -33.8,
        up: -40.8,
        ratio: 66.7,
        makeup: 10.3,
        attack: 0.0478,
        release: 0.282,
    },
    Band {
        down: -30.2,
        up: -41.8,
        ratio: 66.7,
        makeup: 5.7,
        attack: 0.0224,
        release: 0.282,
    },
    Band {
        down: -35.5,
        up: -40.8,
        ratio: 1000.0,
        makeup: 10.3,
        attack: 0.0135,
        release: 0.132,
    },
];
/// What the preset turns the sound up by before the bands.
const DRIVE: f32 = 5.2;
/// The gain is worked out this often, and glides between.
const STEP: usize = 8;

struct Ott {
    rate: f32,
    depth: f32,
    gains: [f32; 2],
    level: [f32; 3],
    shift: [f32; 3],
    up: [f32; 3],
    down: [f32; 3],
    /// Each band's attack and release, a step.
    times: [[f32; 2]; 3],
    splits: [[Split; 2]; 2],
    /// Each band's loudness as power, and its gain.
    power: [f32; 3],
    gain: [f32; 3],
}

impl Ott {
    fn new(rate: f32) -> Self {
        let mut splits = [[Split::default(); 2]; 2];
        for side in &mut splits {
            side[0].set(88.3, rate);
            side[1].set(2500.0, rate);
        }
        Self {
            rate,
            depth: 0.0,
            gains: [1.0; 2],
            level: [1.0; 3],
            shift: [0.0; 3],
            up: [1.0; 3],
            down: [1.0; 3],
            times: [[1.0; 2]; 3],
            splits,
            power: [0.0; 3],
            gain: [1.0; 3],
        }
    }

    /// Band `k`'s gain, in dB, at loudness `x` dB.
    fn curve(&self, k: usize, x: f32) -> f32 {
        let b = &BANDS[k];
        let x = x + DRIVE * self.depth;
        let hold = (x - b.down - self.shift[k]).max(0.0) * (1.0 / b.ratio - 1.0);
        let lift = ((b.up + self.shift[k] - x).max(0.0) * (1.0 - 1.0 / 4.17)).min(36.0);
        // Next to nothing is noise, or the end of a sound: it is left there.
        let lift = lift * ((x + 100.0) / 25.0).clamp(0.0, 1.0);
        self.depth * (hold * self.down[k] + lift * self.up[k] + b.makeup)
    }
}

impl Engine for Ott {
    fn set(&mut self, v: &[i32]) {
        let part = |k: usize| part(v[k], 1000);
        self.depth = part(0);
        let time = (2.0 * part(1)).powf(3.322).max(0.02);
        self.gains = [2, 3].map(|k| Unit::Swell(19.1).gain(part(k)));
        for k in 0..3 {
            self.level[k] = 2.0 * part(6 + k);
            self.shift[k] = 48.0 * (part(9 + k) - 0.5);
            self.up[k] = 2.0 * part(4) * v[12 + k] as f32;
            // Past all of it, it would turn the sound over.
            self.down[k] = (2.0 * part(5)).min(1.0 + part(5)) * v[15 + k] as f32;
            let step = |s: f32| 1.0 - (-(STEP as f32) / (s * time * self.rate)).exp();
            self.times[k] = [step(BANDS[k].attack), step(BANDS[k].release)];
        }
    }

    fn reset(&mut self) {
        let new = Self::new(self.rate);
        (self.splits, self.power, self.gain) = (new.splits, new.power, new.gain);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let [before, after] = self.gains;
        for (left, right) in left.chunks_mut(STEP).zip(right.chunks_mut(STEP)) {
            let mut bands = [[[0.0f32; STEP]; 2]; 3];
            for (side, sound) in [&*left, &*right].into_iter().enumerate() {
                for (i, &x) in sound.iter().enumerate() {
                    let (low, rest) = self.splits[side][0].next(x * before);
                    let (middle, high) = self.splits[side][1].next(rest);
                    for (k, b) in [low, middle, high].into_iter().enumerate() {
                        bands[k][side][i] = b;
                    }
                }
            }
            let n = left.len();
            left.fill(0.0);
            right.fill(0.0);
            for (k, band) in bands.iter().enumerate() {
                // Twice the mean power: a sine's peak.
                let sum: f32 = band.iter().flatten().map(|x| x * x).sum();
                let power = sum / n as f32;
                let [attack, release] = self.times[k];
                let t = if power > self.power[k] {
                    attack
                } else {
                    release
                };
                self.power[k] += (power - self.power[k]) * t;
                let loud = 10.0 * (self.power[k] + 1e-12).log10();
                let to = db(self.curve(k, loud)) * self.level[k];
                let (from, each) = (self.gain[k], (to - self.gain[k]) / n as f32);
                self.gain[k] = to;
                for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                    let gain = (from + each * (i + 1) as f32) * after;
                    *l += band[0][i] * gain;
                    *r += band[1][i] * gain;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Stage FX

crate::stock! {
    stage_fx, "WL Stage FX", "STAGE FX", "org.wlstudio.stage-fx",
    "WL Studio: twelve effects for the stage, one at a time, each on two knobs that an LFO on the beat can move",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("effect", "Effect", "EFFECT", (0, 11), 6, Unit::Names(&[
            "Distort", "Lo-fi", "Flanger", "Phaser", "Filter", "Delay", "Reverb", "Stereo", "Gate",
            "Grain", "Vowels", "Ring"])),
        param("x", "X", "X", (0, 1000), 300, Unit::Percent),
        param("y", "Y", "Y", (0, 1000), 200, Unit::Percent),
        param("wet", "Mix", "MIX", PCT, 100, Unit::Percent),
        param("rate", "Beats a cycle", "TEMPO", (0, 6), 3, Unit::Names(&["8", "4", "2", "1", "1/2", "1/4", "1/8"])),
        param("shape", "LFO shape", "SHAPE", (0, 2), 0, Unit::Names(&["Sine", "Saw", "Square"])),
        param("x_mod", "LFO on X", "X MOD", TWO, 0, Unit::Int("%")),
        param("y_mod", "LFO on Y", "Y MOD", TWO, 0, Unit::Int("%")),
        param("gain_in", "Gain before", "GAIN IN", (-240, 240), 0, Unit::Over(10.0, "dB")),
        param("gain_out", "Gain after", "GAIN OUT", (-240, 240), 0, Unit::Over(10.0, "dB")),
    ],
    engine: |rate| Box::new(StageFx::new(rate)),
}

struct StageFx {
    rate: f32,
    v: [i32; 10],
    phase: f64,
    xy: [Smooth; 2],
    lines: [Line; 2],
    reverb: Reverb,
    filters: [[Svf; 3]; 2],
    allpass: [[f32; 6]; 2],
    back: [f32; 2],
    held: [f32; 2],
    turn: f32,
    gate: f32,
}

impl StageFx {
    fn new(rate: f32) -> Self {
        Self {
            rate,
            v: [0; 10],
            phase: 0.0,
            xy: [Smooth::default(); 2],
            lines: [
                Line::new((2.0 * rate) as usize),
                Line::new((2.0 * rate) as usize),
            ],
            reverb: Reverb::new(rate),
            filters: Default::default(),
            allpass: Default::default(),
            back: [0.0; 2],
            held: [0.0; 2],
            turn: 0.0,
            gate: 1.0,
        }
    }

    /// The effect on one frame, at `x` and `y`, `cycle` of the way through the tempo's cycle of `period` frames.
    fn frame(&mut self, input: [f32; 2], x: f32, y: f32, cycle: f32, period: f32) -> [f32; 2] {
        let rate = self.rate;
        match self.v[0] {
            0 => {
                let drive = ratio(x, 1.0, 200.0);
                let mut out = [0.0; 2];
                for (k, out) in out.iter_mut().enumerate() {
                    self.filters[k][0].set(ratio(y, 400.0, 20_000.0), 0.2, 0.0, rate);
                    let hot = soft(input[k] * drive) / drive.powf(0.35).max(1.0);
                    *out = 0.8 * self.filters[k][0].next(hot, Mode::Low);
                }
                out
            }
            1 => {
                self.turn += ratio(1.0 - y, 600.0, rate) / rate;
                if self.turn >= 1.0 {
                    self.turn = self.turn.fract();
                    let steps = (1.0 + 13.0 * (1.0 - x)).exp2();
                    self.held = input.map(|s| (s * steps).round() / steps);
                }
                self.held
            }
            2 => {
                self.turn = (self.turn + 0.25 / rate).fract();
                std::array::from_fn(|k| {
                    let sweep = 0.5 + 0.5 * (TAU * (self.turn + 0.25 * k as f32)).sin();
                    let back = self.lines[k].read((0.0005 + 0.008 * x * sweep) * rate);
                    self.lines[k].push(input[k] + back * 0.95 * y);
                    0.7 * (input[k] + back)
                })
            }
            3 => {
                self.turn = (self.turn + 0.4 / rate).fract();
                std::array::from_fn(|k| {
                    let sweep = 0.5 + 0.5 * (TAU * (self.turn + 0.25 * k as f32)).sin();
                    let g = (PI * ratio(sweep * (0.2 + 0.8 * x), 150.0, 6000.0) / rate).tan();
                    let a = (g - 1.0) / (g + 1.0);
                    let mut s = input[k] + self.back[k] * 0.9 * y;
                    for z in &mut self.allpass[k] {
                        let out = a * s + *z;
                        *z = s - a * out;
                        s = out;
                    }
                    self.back[k] = s;
                    0.7 * (input[k] + s)
                })
            }
            4 => {
                let (freq, mode) = match x {
                    ..0.5 => (ratio(2.0 * x, 60.0, 20_000.0), Mode::Low),
                    _ => (ratio(2.0 * x - 1.0, 20.0, 10_000.0), Mode::High),
                };
                std::array::from_fn(|k| {
                    if x > 0.495 && x < 0.505 {
                        return input[k];
                    }
                    self.filters[k][0].set(freq, 0.95 * y, 0.0, rate);
                    self.filters[k][0].next(input[k], mode)
                })
            }
            5 => std::array::from_fn(|k| {
                let echo = self.lines[k].read((0.75 * period).min(1.9 * rate));
                self.filters[k][0].set(ratio(y, 300.0, 18_000.0), 0.2, 0.0, rate);
                let kept = self.filters[k][0].next(echo, Mode::Low);
                self.lines[k].push(input[k] + kept * 0.95 * x);
                input[k] + kept
            }),
            6 => {
                // A small room at X 0. A longer one adds up louder: it is turned down as much.
                let back = 0.2 + 0.72 * x;
                let (l, r) = self.reverb.next(input[0], input[1], back, 0.45);
                let wet = 0.4 * y * (1.0 - back * back).sqrt();
                [input[0] + l * wet, input[1] + r * wet]
            }
            7 => {
                let pan = 2.0 * x - 1.0;
                let input = [
                    input[0] * (1.0 - pan).min(1.0),
                    input[1] * (1.0 + pan).min(1.0),
                ];
                self.lines[0].push(input[0]);
                self.lines[1].push(input[1]);
                let late = |k: usize| self.lines[k].read(0.0006 * rate + 0.012 * y * rate);
                [input[0] - 0.6 * y * late(1), input[1] - 0.6 * y * late(0)]
            }
            8 => {
                // Open at the start of each cycle, closing over X, down to 1 - Y.
                let to = (1.0 - cycle / (0.05 + 0.95 * x)).max(0.0).min(1.0);
                self.gate += (1.0 - y + y * to - self.gate) * 0.02;
                input.map(|s| s * self.gate)
            }
            9 => {
                // The piece the cycle started with, over and over at an eighth of it.
                self.lines[0].push(input[0]);
                self.lines[1].push(input[1]);
                let piece = (period / 8.0).max(64.0);
                let back = (cycle * period / piece).floor() * piece;
                let at = (cycle * period % piece) / piece;
                let edge = (at.min(1.0 - at) * 40.0).min(1.0);
                std::array::from_fn(|k| self.lines[k].read(back.min(1.9 * rate)) * edge)
            }
            10 => {
                const VOWELS: [[f32; 3]; 5] = [
                    [730.0, 1090.0, 2440.0],
                    [530.0, 1840.0, 2480.0],
                    [270.0, 2290.0, 3010.0],
                    [570.0, 840.0, 2410.0],
                    [300.0, 870.0, 2240.0],
                ];
                let at = x * 3.999;
                let (i, t) = (at as usize, at.fract());
                let throat = 0.7 + 0.6 * y;
                std::array::from_fn(|k| {
                    (0..3)
                        .map(|f| {
                            let freq = VOWELS[i][f] + (VOWELS[i + 1][f] - VOWELS[i][f]) * t;
                            self.filters[k][f].set(freq * throat, 0.93, 0.0, rate);
                            let band = self.filters[k][f].next(input[k], Mode::Band);
                            band * [2.2, 1.6, 1.0][f]
                        })
                        .sum()
                })
            }
            _ => {
                self.turn = (self.turn + ratio(x, 20.0, 5000.0) / rate).fract();
                let turn = (TAU * self.turn).sin();
                input.map(|s| s * turn)
            }
        }
    }
}

impl Engine for StageFx {
    fn set(&mut self, v: &[i32]) {
        if v[0] != self.v[0] {
            // The next effect starts with nothing of the last.
            self.reset();
        }
        self.v.copy_from_slice(v);
        self.xy = self.xy.map(|s| Smooth::new(s.now, 8.0, self.rate));
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        self.reverb.clear();
        self.filters = Default::default();
        self.allpass = Default::default();
        (self.back, self.held, self.turn, self.gate) = ([0.0; 2], [0.0; 2], 0.0, 1.0);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song) {
        let beats = [8.0, 4.0, 2.0, 1.0, 0.5, 0.25, 0.125][self.v[4].clamp(0, 6) as usize];
        let period = beats * 60.0 / song.tempo * f64::from(self.rate);
        if let Some(beat) = song.beat {
            self.phase = (beat / beats).rem_euclid(1.0);
        }
        let mix = pct(self.v[3]);
        let (before, after) = (db(self.v[8] as f32 / 10.0), db(self.v[9] as f32 / 10.0));
        for (l, r) in left.iter_mut().zip(right) {
            self.phase = (self.phase + 1.0 / period).fract();
            let cycle = self.phase as f32;
            let lfo = match self.v[5] {
                0 => (TAU * cycle).sin(),
                1 => 1.0 - 2.0 * cycle,
                _ => 1f32.copysign(0.5 - cycle),
            };
            let to = |k: usize| part(self.v[1 + k], 1000) + 0.5 * pct(self.v[6 + k]) * lfo;
            let [x, y] = [to(0), to(1)];
            let (x, y) = (
                self.xy[0].next(x.clamp(0.0, 1.0)),
                self.xy[1].next(y.clamp(0.0, 1.0)),
            );
            let out = self.frame([*l * before, *r * before], x, y, cycle, period as f32);
            *l += (out[0] * after - *l) * mix;
            *r += (out[1] * after - *r) * mix;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Seven-band equalizer

const BAND: (i32, i32) = (-180, 180);
const SEVEN: [f32; 7] = [63.0, 250.0, 500.0, 1500.0, 3000.0, 5000.0, 8000.0];
const TENTH: Unit = Unit::Over(10.0, "dB");

crate::stock! {
    seven_bands, "WL Seven Band EQ", "SEVEN BAND EQ", "org.wlstudio.seven-band-eq",
    "WL Studio: equalizer with seven faders",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("b1", "63 Hz", "63 Hz", BAND, 0, TENTH),
        param("b2", "250 Hz", "250 Hz", BAND, 0, TENTH),
        param("b3", "500 Hz", "500 Hz", BAND, 0, TENTH),
        param("b4", "1.5 kHz", "1.5 kHz", BAND, 0, TENTH),
        param("b5", "3 kHz", "3 kHz", BAND, 0, TENTH),
        param("b6", "5 kHz", "5 kHz", BAND, 0, TENTH),
        param("b7", "8 kHz", "8 kHz", BAND, 0, TENTH),
        param("level", "Level", "LEVEL", BAND, 0, TENTH),
    ],
    engine: |rate| Box::new(SevenBands { rate, v: [0; 8], bands: Default::default() }),
}

struct SevenBands {
    rate: f32,
    v: [i32; 8],
    bands: [[Svf; 7]; 2],
}

impl Engine for SevenBands {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        for side in &mut self.bands {
            for (k, band) in side.iter_mut().enumerate() {
                band.set(SEVEN[k], 0.45, v[k] as f32 / 10.0, self.rate);
            }
        }
    }

    fn reset(&mut self) {
        self.bands.iter_mut().flatten().for_each(Svf::clear);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let level = db(self.v[7] as f32 / 10.0);
        for (side, sound) in [left, right].into_iter().enumerate() {
            for (k, band) in self.bands[side].iter_mut().enumerate() {
                if self.v[k] == 0 {
                    continue;
                }
                let mode = match k {
                    0 => Mode::LowShelf,
                    6 => Mode::HighShelf,
                    _ => Mode::Peak,
                };
                sound.iter_mut().for_each(|x| *x = band.next(*x, mode));
            }
            sound.iter_mut().for_each(|x| *x *= level);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Hyper Chorus

crate::stock! {
    hyper_chorus, "WL Hyper Chorus", "HYPER CHORUS", "org.wlstudio.hyper-chorus",
    "WL Studio: chorus of up to eight voices, each on its own way",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("voices", "Voices", "VOICES", (1, 8), 4, Unit::Int("")),
        param("delay", "Delay", "DELAY", PCT, 40, Unit::Ms(2.0, 40.0)),
        param("depth", "Depth", "DEPTH", PCT, 40, Unit::Percent),
        param("speed", "Speed", "SPEED", PCT, 40, Unit::Hz(0.05, 8.0)),
        param("width", "Width", "WIDTH", PCT, 100, Unit::Percent),
        param("low_cut", "Bass left alone up to", "LOW CUT", PCT, 40, Unit::Hz(20.0, 800.0)),
        param("feedback", "Feedback", "FEEDBACK", (0, 90), 0, Unit::Int("%")),
        param("mix", "Mix", "MIX", PCT, 50, Unit::Percent),
    ],
    engine: |rate| Box::new(HyperChorus {
        rate,
        v: [0; 8],
        lines: [Line::new((0.09 * rate) as usize), Line::new((0.09 * rate) as usize)],
        phase: 0.0,
        split: Default::default(),
        back: [0.0; 2],
    }),
}

struct HyperChorus {
    rate: f32,
    v: [i32; 8],
    lines: [Line; 2],
    phase: f32,
    split: [Split; 2],
    back: [f32; 2],
}

impl Engine for HyperChorus {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        let cut = ratio(pct(v[5]), 20.0, 800.0);
        self.split.iter_mut().for_each(|s| s.set(cut, self.rate));
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        (self.split, self.back, self.phase) = (Default::default(), [0.0; 2], 0.0);
        let v = self.v;
        self.set(&v);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let voices = self.v[0].clamp(1, 8) as usize;
        let delay = ratio(pct(self.v[1]), 2.0, 40.0) / 1000.0 * self.rate;
        let speed = ratio(pct(self.v[3]), 0.05, 8.0);
        // As far out of tune at any speed.
        let depth = (0.02 * pct(self.v[2]).powi(2) * self.rate / (TAU * speed)).min(0.9 * delay);
        let (width, back, mix) = (pct(self.v[4]), pct(self.v[6]), pct(self.v[7]));
        let each = 1.0 / (voices as f32).sqrt();
        for (l, r) in left.iter_mut().zip(right) {
            self.phase = (self.phase + speed / self.rate).fract();
            let (low_l, high_l) = self.split[0].next(*l);
            let (low_r, high_r) = self.split[1].next(*r);
            self.lines[0].push(high_l + back * self.back[0]);
            self.lines[1].push(high_r + back * self.back[1]);
            let mut wet = [0.0f32; 2];
            for k in 0..voices {
                let turn = (self.phase + k as f32 / voices as f32).fract();
                let at = delay * (1.0 + 0.13 * k as f32) + depth * (TAU * turn).sin();
                let pan = match voices {
                    1 => 0.0,
                    _ => width * (2.0 * (k as f32 / (voices - 1) as f32) - 1.0),
                };
                let x = self.lines[k % 2].read(at) * each;
                wet[0] += x * (1.0 - pan).min(1.0);
                wet[1] += x * (1.0 + pan).min(1.0);
            }
            self.back = wet.map(|x| soft(x * each));
            *l = low_l + high_l + (wet[0] - high_l) * mix;
            *r = low_r + high_r + (wet[1] - high_r) * mix;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Exciter

crate::stock! {
    exciter, "WL Exciter", "EXCITER", "org.wlstudio.exciter",
    "WL Studio: new overtones for a dull sound, and weight under it",
    instrument: false, columns: 3, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("air", "Air", "AIR", PCT, 30, Unit::Percent),
        param("from", "Overtones from", "FROM", PCT, 50, Unit::Hz(1000.0, 10_000.0)),
        param("color", "Even (left) or odd (right) overtones", "COLOR", TWO, 0, Unit::Int("%")),
        param("body", "Body", "BODY", PCT, 0, Unit::Percent),
        param("under", "Body up to", "UNDER", PCT, 50, Unit::Hz(50.0, 250.0)),
        param("level", "Level", "LEVEL", (-240, 120), 0, TENTH),
    ],
    engine: |rate| Box::new(Exciter { rate, ..Default::default() }),
}

#[derive(Default)]
struct Exciter {
    rate: f32,
    v: [i32; 6],
    high: [[Svf; 2]; 2],
    low: [[Svf; 2]; 2],
    loud: [f32; 2],
}

impl Engine for Exciter {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        let (from, under) = (
            ratio(pct(v[1]), 1000.0, 10_000.0),
            ratio(pct(v[4]), 50.0, 250.0),
        );
        for k in 0..2 {
            for f in &mut self.high[k] {
                f.set(from, 0.3, 0.0, self.rate);
            }
            for f in &mut self.low[k] {
                f.set(under, 0.3, 0.0, self.rate);
            }
        }
    }

    fn reset(&mut self) {
        let v = self.v;
        *self = Self {
            rate: self.rate,
            ..Default::default()
        };
        self.set(&v);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let [air, odd, body] = [pct(self.v[0]), 0.5 + 0.5 * pct(self.v[2]), pct(self.v[3])];
        let level = db(self.v[5] as f32 / 10.0);
        let fall = (-1.0 / (0.03 * self.rate)).exp();
        for (l, r) in left.iter_mut().zip(right) {
            for (k, x) in [l, r].into_iter().enumerate() {
                let high = self.high[k][0].next(*x, Mode::High);
                // The same overtones however loud the sound is.
                self.loud[k] = high.abs().max(self.loud[k] * fall);
                let loud = self.loud[k].max(1e-5);
                let y = high / loud;
                let new = odd * soft(3.0 * y) + (1.0 - odd) * (2.0 * y * y - 1.0);
                let new = self.high[k][1].next(new * loud, Mode::High);
                let low = self.low[k][0].next(*x, Mode::Low);
                let low = self.low[k][1].next(low, Mode::Low);
                *x = (*x + air * new + 1.5 * body * soft(low)) * level;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Retrigger

const LENGTHS: &[&str] = &["1", "1/2", "1/4", "1/8", "1/16", "1/32", "1/8T", "1/16T"];
/// [`LENGTHS`] in beats.
const BEATS: [f64; 8] = [4.0, 2.0, 1.0, 0.5, 0.25, 0.125, 1.0 / 3.0, 1.0 / 6.0];

crate::stock! {
    retrigger, "WL Retrigger", "RETRIGGER", "org.wlstudio.retrigger",
    "WL Studio: takes a piece of the bar and plays it over and over at the bar's end",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("on", "On", "ON", (0, 1), 1, OFF_ON),
        param("every", "Every", "EVERY", (1, 8), 1, Unit::Int(" bars")),
        param("last", "How much of the end", "LAST", (1, 16), 4, Unit::Int(" steps")),
        param("piece", "The piece", "PIECE", (0, 7), 4, Unit::Names(LENGTHS)),
        param("pitch", "Pitch at the end", "PITCH", (-24, 24), 0, Unit::Int(" semi")),
        param("fade", "Volume at the end", "FADE", PCT, 100, Unit::Percent),
        param("gate", "Length of each piece", "GATE", (5, 100), 100, Unit::Int("%")),
        param("mix", "Mix", "MIX", PCT, 100, Unit::Percent),
    ],
    engine: |rate| Box::new(Retrigger {
        rate,
        v: [0; 8],
        // Two bars at 40 beats a minute.
        lines: [Line::new((6.1 * rate) as usize), Line::new((6.1 * rate) as usize)],
        since: -1.0,
        head: 0.0,
    }),
}

struct Retrigger {
    rate: f32,
    v: [i32; 8],
    lines: [Line; 2],
    /// Frames since the piece began, below 0 outside the end; and how far into the piece it plays.
    since: f64,
    head: f64,
}

impl Engine for Retrigger {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        self.since = -1.0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song) {
        let [on, every, last, piece, pitch, fade, gate, mix] = self.v;
        let beat = song.beat.filter(|_| on == 1);
        let (bars, tail) = (4.0 * f64::from(every.max(1)), f64::from(last) / 4.0);
        let frames = 60.0 / song.tempo * f64::from(self.rate);
        let most = f64::from(self.rate) * 6.0;
        let length = (BEATS[piece.clamp(0, 7) as usize] * frames).clamp(64.0, most);
        let gate = f64::from(gate) / 100.0 * length;
        for (i, (l, r)) in left.iter_mut().zip(right).enumerate() {
            self.lines[0].push(*l);
            self.lines[1].push(*r);
            let at = beat.map(|b| (b + i as f64 / frames).rem_euclid(bars) - (bars - tail));
            let Some(at) = at.filter(|&at| at >= 0.0) else {
                self.since = -1.0;
                continue;
            };
            if self.since < 0.0 {
                (self.since, self.head) = (0.0, 0.0);
            }
            // The first time through it is recorded: it plays as it is.
            let way = (at / tail) as f32;
            let speed = f64::from((pitch as f32 * way / 12.0).exp2());
            let back = self.since - self.head;
            let edge = |x: f64| (x / 96.0).clamp(0.0, 1.0) as f32;
            let held = edge(self.head.min(gate - self.head).max(0.0) + 1.0);
            let first = self.since < length && pitch >= 0;
            let gain =
                (1.0 + (pct(fade) - 1.0) * way) * if first && gate >= length { 1.0 } else { held };
            // A piece sped up reads no further than the sound there is.
            let back = back.clamp(0.0, most) as f32;
            *l += (self.lines[0].read(back) * gain - *l) * pct(mix);
            *r += (self.lines[1].read(back) * gain - *r) * pct(mix);
            self.since += 1.0;
            self.head += if first { 1.0 } else { speed };
            if self.head >= length {
                self.head -= length;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Acid Bass

crate::stock! {
    acid_bass, "WL Acid Bass", "ACID BASS", "org.wlstudio.acid-bass",
    "WL Studio: one-voice bass synthesizer with a squelching filter, accents and slides",
    instrument: true, columns: 5, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("wave", "Saw to square", "WAVE", PCT, 0, Unit::Percent),
        param("cutoff", "Cutoff", "CUTOFF", K, 350, Unit::Hz(40.0, 8000.0)),
        param("resonance", "Resonance", "RESO", PCT, 70, Unit::Percent),
        param("env", "Envelope on the cutoff", "ENV MOD", PCT, 55, Unit::Percent),
        param("decay", "Decay", "DECAY", PCT, 45, Unit::Ms(60.0, 3000.0)),
        param("accent", "Accent of loud notes", "ACCENT", PCT, 50, Unit::Percent),
        param("slide", "Slide of tied notes", "SLIDE", PCT, 50, Unit::Ms(5.0, 500.0)),
        param("tune", "Pitch", "TUNE", (-24, 24), 0, Unit::Int(" semi")),
        param("drive", "Drive", "DRIVE", PCT, 25, Unit::Percent),
        param("level", "Level", "LEVEL", (-300, 120), 0, TENTH),
    ],
    engine: |rate| Box::new(AcidBass {
        rate,
        v: [0; 10],
        held: Vec::with_capacity(16),
        tune: 0.0,
        bend: 0.0,
        pitch: 36.0,
        phase: 0.0,
        env: 0.0,
        amp: Smooth::new(0.0, 4.0, rate),
        loud: 0.0,
        poles: [0.0; 4],
        cutoff: Smooth::new(200.0, 3.0, rate),
        dc: Svf::default(),
    }),
}

struct AcidBass {
    rate: f32,
    v: [i32; 10],
    /// The keys down, the last one sounding.
    held: Vec<u8>,
    tune: f32,
    bend: f32,
    pitch: f32,
    phase: f32,
    env: f32,
    amp: Smooth,
    /// The note's accent.
    loud: f32,
    poles: [f32; 4],
    cutoff: Smooth,
    dc: Svf,
}

impl Engine for AcidBass {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        self.dc.set(25.0, 0.3, 0.0, self.rate);
    }

    fn reset(&mut self) {
        self.held.clear();
        (self.amp.now, self.env, self.poles) = (0.0, 0.0, [0.0; 4]);
    }

    fn note_on(&mut self, key: u8, velocity: f32) {
        // A note begun while another is down slides to its pitch, its envelopes going on.
        if self.held.is_empty() {
            self.pitch = f32::from(key);
            self.env = 1.0;
            self.loud = ((velocity - 0.75) * 4.0).clamp(0.0, 1.0) * pct(self.v[5]);
        }
        self.tune = 0.0;
        self.held.retain(|&k| k != key);
        self.held.push(key);
    }

    fn note_off(&mut self, key: u8) {
        self.held.retain(|&k| k != key);
    }

    fn tune(&mut self, key: u8, semitones: f32) {
        if self.held.last() == Some(&key) {
            self.tune = semitones;
        }
    }

    fn bend(&mut self, semitones: f32) {
        self.bend = semitones;
    }

    fn sounds(&self) -> bool {
        !self.held.is_empty() || self.amp.now > 1e-4
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let v = self.v;
        let square = pct(v[0]);
        let feedback = 3.9 * pct(v[2]);
        let decay = ratio(pct(v[4]), 0.06, 3.0) * (1.0 - 0.6 * self.loud);
        let fall = (-5.0 / (decay * self.rate)).exp();
        let glide = 1.0 - (-3.0 / (ratio(pct(v[6]), 0.005, 0.5) * self.rate)).exp();
        let drive = 1.0 + 6.0 * pct(v[8]);
        let level = 0.55 * db(v[9] as f32 / 10.0) * (1.0 + 0.6 * self.loud);
        let to = self.held.last().map(|&k| f32::from(k));
        for (l, r) in left.iter_mut().zip(right) {
            if let Some(to) = to {
                self.pitch += (to - self.pitch) * glide;
            }
            let key = self.pitch + self.tune + self.bend + v[7] as f32;
            let step = (440.0 * ((key - 69.0) / 12.0).exp2() / self.rate).min(0.45);
            self.phase = (self.phase + step).fract();
            let saw = 2.0 * self.phase - 1.0 - blep(self.phase, step);
            let half = (self.phase + 0.5).fract();
            let other = 2.0 * half - 1.0 - blep(half, step);
            let x = saw + (saw - other - saw) * square;
            self.env *= fall;
            let sweep = (pct(v[3]) * (5.0 + 1.5 * self.loud) * self.env).exp2();
            let cutoff = ratio(part(v[1], 1000), 40.0, 8000.0) * sweep;
            let cutoff = self.cutoff.next(cutoff.min(0.42 * self.rate));
            // Four poles round a loop that saturates.
            let g = 1.0 - (-TAU * cutoff / self.rate).exp();
            let mut y = soft(0.7 * x - feedback * self.poles[3]);
            for pole in &mut self.poles {
                *pole += (y - *pole) * g;
                y = *pole;
            }
            let amp = self.amp.next(if to.is_some() { 1.0 } else { 0.0 });
            let y = self.dc.next(y * (1.0 + 0.6 * feedback), Mode::High);
            let y = soft(y * drive) / drive.sqrt() * amp * level;
            (*l, *r) = (y, y);
        }
    }
}
