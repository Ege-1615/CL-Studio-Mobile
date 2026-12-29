//! The effects: drive, wave shaping, moving pan, flanging, crushing, filtering, frequency and pitch shifting, band tools,
//! an XY pad's worth of effects, a guitar rig and a utility.

use std::f32::consts::{PI, TAU};

use lemon_small_fx::{Display, view};
use os_dsp::curve::{Curve, MAP, map_table};
use os_dsp::num::Reader;
use os_ui::{Canvas, Rect};

use crate::dsp::{
    Chorus, Line, Mode, Noise, Reverb, Shifter, Smooth, Split, Svf, db, ratio, soft, wave,
};
use crate::plugin::{Engine, Song, param};
use crate::unit::Unit;

/// Setting value `v` of `0..=top` as 0…1.
fn part(v: i32, top: i32) -> f32 {
    v as f32 / top as f32
}

/// A percent setting.
fn pct(v: i32) -> f32 {
    v as f32 / 100.0
}

const PCT: (i32, i32) = (0, 100);
const TWO: (i32, i32) = (-100, 100);
const OFF_ON: Unit = Unit::Names(&["Off", "On"]);

// ---------------------------------------------------------------------------------------------------------------------
// Red Drive

crate::stock! {
    red_drive, "WL Red Drive", "RED DRIVE", "org.wlstudio.red-drive",
    "WL Studio: overdrive with a band before it and a filter after it",
    instrument: false, columns: 3, top: 0.0,
    version: Some(3), fields: &[], tail: &[0; 8], blank: None, display: None,
    table: [
        param("pre_band", "Band before", "PRE BAND", (0, 10000), 0, Unit::Percent),
        param("color", "Color", "COLOR", (0, 10000), 5000, Unit::Hz(60.0, 8000.0)),
        param("pre_amp", "Drive", "DRIVE", (0, 10000), 2500, Unit::Percent),
        param("boost", "Drive x100", "x 100", (0, 1), 0, OFF_ON),
        param("post_filter", "Filter after", "POST FILTER", (0, 10000), 0, Unit::Percent),
        param("post_gain", "Gain after", "POST GAIN", (0, 10000), 10000, Unit::Percent),
    ],
    engine: |rate| Box::new(RedDrive { rate, ..Default::default() }),
}

#[derive(Default)]
struct RedDrive {
    rate: f32,
    v: [f32; 6],
    band: [Svf; 2],
    post: [Svf; 2],
    drive: Smooth,
    gain: Smooth,
}

impl Engine for RedDrive {
    fn set(&mut self, v: &[i32]) {
        self.v = std::array::from_fn(|k| part(v[k], if k == 3 { 1 } else { 10000 }));
        let [_, color, _, _, post, _] = self.v;
        for f in &mut self.band {
            f.set(ratio(color, 60.0, 8000.0), 0.3, 0.0, self.rate);
        }
        for f in &mut self.post {
            f.set(ratio(1.0 - post, 500.0, 20_000.0), 0.3, 0.0, self.rate);
        }
        self.drive = Smooth::new(self.drive.now, 10.0, self.rate);
        self.gain = Smooth::new(self.gain.now, 10.0, self.rate);
    }

    fn reset(&mut self) {
        self.band
            .iter_mut()
            .chain(&mut self.post)
            .for_each(Svf::clear);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let [pre, _, amp, boost, post, gain] = self.v;
        // Drive 0 leaves quiet sound as loud as it was.
        let drive = (1.0 + 15.0 * amp * amp) * if boost > 0.5 { 100.0 } else { 1.0 };
        for (l, r) in left.iter_mut().zip(right) {
            let (drive, gain) = (self.drive.next(drive), self.gain.next(gain));
            for (k, x) in [l, r].into_iter().enumerate() {
                let band = self.band[k].next(*x, Mode::Band);
                let y = (*x + (band - *x) * pre) * drive;
                let y = y.atan() * (2.0 / PI) * 1.2;
                let low = self.post[k].next(y, Mode::Low);
                *x = if post > 0.0 { low } else { y } * gain;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Shaper

const SHAPES: &[&str] = &[
    "Project", "Soft", "Hard", "Fold", "Sine", "Steps", "Square", "Rectify",
];

/// Shape `kind` at `x`, before the level after it.
fn shape(kind: i32, x: f32) -> f32 {
    match kind {
        1 => soft(x),
        2 => x.clamp(-1.0, 1.0),
        3 => 1.0 - 4.0 * ((x / 4.0 + 0.25).rem_euclid(1.0) - 0.5).abs(),
        4 => (x * PI / 2.0).sin(),
        5 => (x.clamp(-1.0, 1.0) * 6.0).round() / 6.0,
        6 => (x * 60.0).clamp(-1.0, 1.0) * x.abs().min(1.0).sqrt(),
        7 => x.abs().min(1.0) * 2.0 - 1.0 + (-20.0 * x.abs()).exp(),
        _ => x,
    }
}

fn shaped(c: &mut Canvas, r: Rect, v: &[i32]) {
    view::transfer(c, r, 1.0, 1.05, |x| shape(v[3], x));
}

/// An amount of 0…256 around 128: ±24 dB.
fn around(v: i32) -> f32 {
    db(24.0 * (v - 128) as f32 / 128.0)
}

crate::stock! {
    shaper, "WL Shaper", "SHAPER", "org.wlstudio.shaper",
    "WL Studio: wave shaper",
    instrument: false, columns: 2, top: 120.0,
    // The version is two halves, 3 and 4; the curve comes after two more bytes.
    version: Some(0x40003), fields: &[], tail: &[], blank: None,
    display: Some(Display { r: Rect::new(8.0, 8.0, 285.0, 112.0), draw: shaped }),
    table: [
        param("pre", "Level before", "PRE", (0, 256), 128, Unit::Db(-24.0, 24.0)),
        param("mix", "Mix", "MIX", (0, 128), 128, Unit::Percent),
        param("post", "Level after", "POST", (0, 256), 128, Unit::Db(-24.0, 24.0)),
        param("shape", "Shape", "SHAPE", (0, 7), 1, Unit::Names(SHAPES)),
    ],
    engine: |_| Box::new(Shaper::default()),
}

#[derive(Default)]
struct Shaper {
    v: [i32; 4],
    curve: Vec<f32>,
}

impl Engine for Shaper {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
    }

    fn state(&mut self, state: &[u8]) {
        let curve = state
            .get(22..)
            .and_then(|b| Curve::read(&mut Reader::new(b), MAP));
        let curve = curve.filter(|c| c.points.len() > 1);
        self.curve = curve.map_or_else(Vec::new, |mut c| {
            c.keep_love_philter();
            map_table(&c, 0.0, 1.0 / 512.0, 512)
        });
    }

    fn reset(&mut self) {}

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let [pre, mix, post, kind] = self.v;
        let (pre, mix, post) = (around(pre), part(mix, 128), around(post));
        for x in left.iter_mut().chain(right) {
            let input = *x * pre;
            let y = if kind == 0 && !self.curve.is_empty() {
                // The curve is the way of one half, the other its mirror.
                let at = input.abs().min(1.0) * 512.0;
                let i = (at as usize).min(511);
                let y = self.curve[i] + (self.curve[i + 1] - self.curve[i]) * (at - i as f32);
                y.copysign(input)
            } else {
                shape(kind, input)
            };
            *x += (y * post - *x) * mix;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Auto Pan

crate::stock! {
    auto_pan, "WL Auto Pan", "AUTO PAN", "org.wlstudio.auto-pan",
    "WL Studio: pan and volume, moved by an LFO",
    instrument: false, columns: 3, top: 0.0,
    version: None, fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("pan", "Pan", "PAN", (0, 256), 128, Unit::Balance),
        param("volume", "Volume", "VOLUME", (0, 256), 256, Unit::Percent),
        param("target", "LFO moves", "MOVES", (0, 1), 0, Unit::Names(&["Pan", "Volume"])),
        param("shape", "LFO shape", "SHAPE", (0, 3), 0, Unit::Names(&["Sine", "Triangle", "Square", "Off"])),
        param("amount", "LFO amount", "AMOUNT", (0, 256), 100, Unit::Percent),
        param("speed", "LFO time", "TIME", (0, 65536), 44140, Unit::Ms(20.0, 20_000.0)),
    ],
    engine: |rate| Box::new(AutoPan { rate, ..Default::default() }),
}

#[derive(Default)]
struct AutoPan {
    rate: f32,
    v: [i32; 6],
    phase: f32,
    gains: [Smooth; 2],
}

impl Engine for AutoPan {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        self.gains = self.gains.map(|g| Smooth::new(g.now, 5.0, self.rate));
    }

    fn reset(&mut self) {
        self.phase = 0.0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let [pan, volume, target, shape, amount, speed] = self.v;
        let step = 1000.0 / ratio(part(speed, 65536), 20.0, 20_000.0) / self.rate;
        let amount = part(amount, 256);
        for (l, r) in left.iter_mut().zip(right) {
            self.phase = (self.phase + step).fract();
            let turn = (self.phase + 0.25).fract();
            let lfo = match shape {
                0 => (TAU * self.phase).sin(),
                1 => wave(1, turn, 0.0, 0.5),
                2 => 1f32.copysign(0.5 - self.phase),
                _ => 0.0,
            };
            let on = if shape < 3 { amount } else { 0.0 };
            let (mut pan, mut volume) = (part(pan - 128, 128), part(volume, 256));
            match target {
                0 => pan = (pan + lfo * on).clamp(-1.0, 1.0),
                _ => volume *= 1.0 - on * (0.5 - 0.5 * lfo),
            }
            *l *= self.gains[0].next(volume * (1.0 - pan).min(1.0));
            *r *= self.gains[1].next(volume * (1.0 + pan).min(1.0));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Deep Flanger

crate::stock! {
    deep_flanger, "WL Deep Flanger", "DEEP FLANGER", "org.wlstudio.deep-flanger",
    "WL Studio: flanger of up to eight voices",
    instrument: false, columns: 4, top: 0.0,
    version: None, fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("voices", "Voices", "VOICES", (1, 8), 4, Unit::Int("")),
        param("depth", "Depth", "DEPTH", (0, 1024), 512, Unit::Percent),
        param("speed", "Speed", "SPEED", (0, 1024), 768, Unit::Hz(0.01, 5.0)),
        param("delay", "Delay", "DELAY", (0, 256), 8, Unit::Over(10.0, "ms")),
        param("spread", "Spread", "SPREAD", (0, 128), 128, Unit::Percent),
        param("cross", "Cross", "CROSS", (-128, 128), -32, Unit::Balance),
        param("dry", "Dry", "DRY", (0, 128), 96, Unit::Percent),
        param("wet", "Wet", "WET", (-128, 128), 96, Unit::Balance),
    ],
    engine: |rate| Box::new(DeepFlanger {
        rate,
        v: [0; 8],
        lines: [Line::new((0.05 * rate) as usize), Line::new((0.05 * rate) as usize)],
        phase: 0.0,
    }),
}

struct DeepFlanger {
    rate: f32,
    v: [i32; 8],
    lines: [Line; 2],
    phase: f32,
}

impl Engine for DeepFlanger {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        self.phase = 0.0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let voices = self.v[0].clamp(1, 8);
        let depth = part(self.v[1], 1024) * 0.008 * self.rate;
        let step = ratio(part(self.v[2], 1024), 0.01, 5.0) / self.rate;
        let base = (0.0002 + 0.0001 * self.v[3] as f32) * self.rate;
        let [spread, cross, dry, wet] = [4, 5, 6, 7].map(|k| part(self.v[k], 128));
        let wet = wet / (voices as f32).sqrt();
        for (l, r) in left.iter_mut().zip(right) {
            self.phase = (self.phase + step).fract();
            let input = [*l, *r];
            self.lines[0].push(input[0]);
            self.lines[1].push(input[1]);
            let mut sum = [0.0; 2];
            for k in 0..voices {
                let turn = k as f32 / voices as f32;
                for (side, sum) in sum.iter_mut().enumerate() {
                    let phase = self.phase + turn + 0.25 * spread * side as f32;
                    let sweep = 0.5 + 0.5 * (TAU * phase).sin();
                    *sum += self.lines[side].read(base + depth * sweep);
                }
            }
            *l = input[0] * dry + (sum[0] + sum[1] * cross) * wet;
            *r = input[1] * dry + (sum[1] + sum[0] * cross) * wet;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Crusher

crate::stock! {
    crusher, "WL Crusher", "CRUSHER", "org.wlstudio.crusher",
    "WL Studio: fewer bits, fewer samples and a filter",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("bits", "Bits", "BITS", (10, 160), 80, Unit::Over(10.0, " bit")),
        param("rate", "Sample rate", "RATE", PCT, 100, Unit::Hz(500.0, 48_000.0)),
        param("keep", "Samples kept", "KEEP", (1, 400), 100, Unit::Int(" smp")),
        param("punch", "Samples punched out", "PUNCH", (0, 400), 0, Unit::Int(" smp")),
        param("cutoff", "Low pass", "CUTOFF", PCT, 100, Unit::Hz(40.0, 20_000.0)),
        param("resonance", "Resonance", "RESO", PCT, 0, Unit::Percent),
        param("mix", "Mix", "MIX", PCT, 100, Unit::Percent),
        param("gain", "Gain", "GAIN", (-240, 240), 0, Unit::Over(10.0, "dB")),
    ],
    engine: |rate| Box::new(Crusher { rate, ..Default::default() }),
}

#[derive(Default)]
struct Crusher {
    rate: f32,
    v: [i32; 8],
    held: [f32; 2],
    phase: f32,
    count: i32,
    filter: [Svf; 2],
}

impl Engine for Crusher {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        let cutoff = ratio(pct(v[4]), 40.0, 20_000.0);
        (self.filter.iter_mut()).for_each(|f| f.set(cutoff, pct(v[5]) * 0.95, 0.0, self.rate));
    }

    fn reset(&mut self) {
        (self.held, self.phase, self.count) = ([0.0; 2], 1.0, 0);
        self.filter.iter_mut().for_each(Svf::clear);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let steps = (self.v[0] as f32 / 10.0 - 1.0).exp2();
        let every = ratio(pct(self.v[1]), 500.0, 48_000.0) / self.rate;
        let whole = self.v[1] >= 100;
        let (keep, punch) = (self.v[2], self.v[3]);
        let (mix, gain) = (pct(self.v[6]), db(self.v[7] as f32 / 10.0));
        for (l, r) in left.iter_mut().zip(right) {
            self.phase += every;
            let take = whole || self.phase >= 1.0;
            self.phase = if take { self.phase.fract() } else { self.phase };
            self.count = (self.count + 1) % (keep + punch).max(1);
            for (k, x) in [l, r].into_iter().enumerate() {
                if take {
                    self.held[k] = (*x * steps).round() / steps;
                }
                let y = if self.count < keep { self.held[k] } else { 0.0 };
                let low = self.filter[k].next(y, Mode::Low);
                let y = if self.v[4] < 100 || self.v[5] > 0 {
                    low
                } else {
                    y
                };
                *x = (*x + (y - *x) * mix) * gain;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Multi Filter

const KINDS: [Mode; 7] = [
    Mode::Low,
    Mode::Band,
    Mode::High,
    Mode::Notch,
    Mode::LowShelf,
    Mode::Peak,
    Mode::HighShelf,
];

crate::stock! {
    multi_filter, "WL Multi Filter", "MULTI FILTER", "org.wlstudio.multi-filter",
    "WL Studio: one filter of seven kinds, with an LFO",
    instrument: false, columns: 3, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("kind", "Kind", "KIND", (0, 6), 0, Unit::Names(
            &["Low pass", "Band pass", "High pass", "Notch", "Low shelf", "Peak", "High shelf"])),
        param("freq", "Frequency", "FREQ", (0, 1000), 1000, Unit::Hz(20.0, 20_000.0)),
        param("resonance", "Resonance", "RESO", PCT, 0, Unit::Percent),
        param("gain", "Gain", "GAIN", (-240, 240), 0, Unit::Over(10.0, "dB")),
        param("lfo", "LFO amount", "LFO", TWO, 0, Unit::Int("%")),
        param("speed", "LFO speed", "SPEED", PCT, 30, Unit::Hz(0.05, 20.0)),
        param("slope", "Steeper", "24 dB", (0, 1), 0, OFF_ON),
        param("mix", "Mix", "MIX", PCT, 100, Unit::Percent),
    ],
    engine: |rate| Box::new(MultiFilter { rate, ..Default::default() }),
}

#[derive(Default)]
struct MultiFilter {
    rate: f32,
    v: [i32; 8],
    freq: Smooth,
    phase: f32,
    filters: [[Svf; 2]; 2],
}

impl Engine for MultiFilter {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        // The filter is set anew every 16 frames.
        self.freq = Smooth::new(self.freq.now, 10.0, self.rate / 16.0);
    }

    fn reset(&mut self) {
        self.filters = Default::default();
        self.phase = 0.0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let mode = KINDS[self.v[0].clamp(0, 6) as usize];
        let step = ratio(pct(self.v[5]), 0.05, 20.0) / self.rate;
        let (mix, stages) = (pct(self.v[7]), 1 + self.v[6].clamp(0, 1) as usize);
        for (l, r) in left.chunks_mut(16).zip(right.chunks_mut(16)) {
            self.phase = (self.phase + step * l.len() as f32).fract();
            let at = part(self.v[1], 1000) + 0.5 * pct(self.v[4]) * (TAU * self.phase).sin();
            let at = self.freq.next(at);
            let freq = ratio(at, 20.0, 20_000.0);
            for f in self.filters.iter_mut().flatten() {
                f.set(
                    freq,
                    pct(self.v[2]) * 0.97,
                    self.v[3] as f32 / 10.0,
                    self.rate,
                );
            }
            // A filter wide open is out of the way.
            let open = mode == Mode::Low && at > 0.999;
            for (k, side) in [l, r].into_iter().enumerate() {
                for x in side {
                    let y = (self.filters[k][..stages].iter_mut()).fold(*x, |y, f| f.next(y, mode));
                    *x += if open { 0.0 } else { (y - *x) * mix };
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Frequency Shifter

crate::stock! {
    frequency_shifter, "WL Frequency Shifter", "FREQUENCY SHIFTER", "org.wlstudio.frequency-shifter",
    "WL Studio: moves every frequency by the same number of hertz",
    instrument: false, columns: 3, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("shift", "Shift", "SHIFT", (-20000, 20000), 0, Unit::Over(10.0, "Hz")),
        param("range", "Range", "RANGE", (0, 2), 0, Unit::Names(&["x 1", "x 1/10", "x 1/100"])),
        param("kind", "Kind", "KIND", (0, 1), 0, Unit::Names(&["Shift", "Ring"])),
        param("stereo", "Right side the other way", "STEREO", (0, 1), 0, OFF_ON),
        param("feedback", "Feedback", "FEEDBACK", PCT, 0, Unit::Percent),
        param("mix", "Mix", "MIX", PCT, 100, Unit::Percent),
    ],
    engine: |rate| Box::new(FrequencyShifter { rate, ..Default::default() }),
}

/// Two chains of all-passes whose outputs are a quarter turn apart.
#[derive(Clone, Copy, Default)]
struct Quarter {
    x: [[f32; 2]; 8],
    y: [[f32; 2]; 8],
    last: f32,
}

impl Quarter {
    const A: [f32; 8] = [
        0.692_387_8,
        0.936_065_4,
        0.988_229_5,
        0.998_748_8,
        0.402_192_1,
        0.856_171_1,
        0.972_291,
        0.995_288_5,
    ];

    fn next(&mut self, input: f32) -> (f32, f32) {
        let mut run = |from: usize, mut s: f32| {
            for k in from..from + 4 {
                let a = Self::A[k] * Self::A[k];
                let y = a * (s + self.y[k][1]) - self.x[k][1];
                self.x[k] = [s, self.x[k][0]];
                self.y[k] = [y, self.y[k][0]];
                s = y;
            }
            s
        };
        let (i, q) = (run(0, input), run(4, input));
        // The first chain is a frame late.
        (std::mem::replace(&mut self.last, i), q)
    }
}

#[derive(Default)]
struct FrequencyShifter {
    rate: f32,
    v: [i32; 6],
    phase: f32,
    quarters: [Quarter; 2],
    back: [f32; 2],
}

impl Engine for FrequencyShifter {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
    }

    fn reset(&mut self) {
        (self.phase, self.quarters, self.back) = Default::default();
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let range = [1.0, 0.1, 0.01][self.v[1].clamp(0, 2) as usize];
        let hz = self.v[0] as f32 / 10.0 * range;
        let (feedback, mix) = (0.9 * pct(self.v[4]), pct(self.v[5]));
        for (l, r) in left.iter_mut().zip(right) {
            self.phase = (self.phase + hz / self.rate).rem_euclid(1.0);
            let (sin, cos) = (TAU * self.phase).sin_cos();
            for (k, x) in [l, r].into_iter().enumerate() {
                let input = *x + self.back[k] * feedback;
                let (i, q) = self.quarters[k].next(input);
                let sin = if k == 1 && self.v[3] == 1 { -sin } else { sin };
                let y = match self.v[2] {
                    _ if self.v[0] == 0 => input,
                    0 => i * cos + q * sin,
                    _ => input * cos,
                };
                self.back[k] = soft(y);
                *x += (y - *x) * mix;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Pitch Shifter

crate::stock! {
    pitch_shifter, "WL Pitch Shifter", "PITCH SHIFTER", "org.wlstudio.pitch-shifter",
    "WL Studio: moves the pitch, with a second voice",
    instrument: false, columns: 3, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("pitch", "Pitch", "PITCH", (-2400, 2400), 0, Unit::Int(" cents")),
        param("second", "Second voice", "SECOND", (-2400, 2400), 0, Unit::Int(" cents")),
        param("second_mix", "Second voice's level", "2ND LEVEL", PCT, 0, Unit::Percent),
        param("window", "Window", "WINDOW", (15, 120), 50, Unit::Int("ms")),
        param("feedback", "Feedback", "FEEDBACK", PCT, 0, Unit::Percent),
        param("mix", "Mix", "MIX", PCT, 100, Unit::Percent),
    ],
    engine: |rate| Box::new(PitchShifter {
        rate,
        v: [0; 6],
        voices: [(); 4].map(|()| Shifter::new(rate)),
        back: [0.0; 2],
    }),
}

struct PitchShifter {
    rate: f32,
    v: [i32; 6],
    voices: [Shifter; 4],
    back: [f32; 2],
}

impl Engine for PitchShifter {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
    }

    fn reset(&mut self) {
        self.voices.iter_mut().for_each(Shifter::clear);
        self.back = [0.0; 2];
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let times = |cents: i32| (cents as f32 / 1200.0).exp2();
        let (first, second) = (times(self.v[0]), times(self.v[1]));
        let window = self.v[3] as f32 / 1000.0 * self.rate;
        let (level, feedback, mix) = (pct(self.v[2]), 0.85 * pct(self.v[4]), pct(self.v[5]));
        for (l, r) in left.iter_mut().zip(right) {
            for (k, x) in [l, r].into_iter().enumerate() {
                let input = *x + self.back[k] * feedback;
                let mut y = self.voices[k].next(input, first, window);
                if level > 0.0 {
                    y += self.voices[2 + k].next(input, second, window) * level;
                }
                self.back[k] = soft(y);
                *x += (y - *x) * mix;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Band Splitter

crate::stock! {
    band_splitter, "WL Band Splitter", "BAND SPLITTER", "org.wlstudio.band-splitter",
    "WL Studio: three bands, each with its level, width and switch",
    instrument: false, columns: 3, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("low_freq", "Low to mid", "LOW | MID", PCT, 35, Unit::Hz(30.0, 2000.0)),
        param("high_freq", "Mid to high", "MID | HIGH", PCT, 50, Unit::Hz(500.0, 16_000.0)),
        param("listen", "Listen to", "LISTEN", (0, 3), 0, Unit::Names(&["All", "Low", "Mid", "High"])),
        param("low", "Low level", "LOW", (-600, 180), 0, Unit::Over(10.0, "dB")),
        param("mid", "Mid level", "MID", (-600, 180), 0, Unit::Over(10.0, "dB")),
        param("high", "High level", "HIGH", (-600, 180), 0, Unit::Over(10.0, "dB")),
        param("low_width", "Low width", "LOW WIDTH", (0, 200), 100, Unit::Int("%")),
        param("mid_width", "Mid width", "MID WIDTH", (0, 200), 100, Unit::Int("%")),
        param("high_width", "High width", "HIGH WIDTH", (0, 200), 100, Unit::Int("%")),
    ],
    engine: |rate| Box::new(BandSplitter { rate, ..Default::default() }),
}

#[derive(Default)]
struct BandSplitter {
    rate: f32,
    v: [i32; 9],
    splits: [[Split; 2]; 2],
}

impl Engine for BandSplitter {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        let low = ratio(pct(v[0]), 30.0, 2000.0);
        let high = ratio(pct(v[1]), 500.0, 16_000.0).max(low);
        for side in &mut self.splits {
            side[0].set(low, self.rate);
            side[1].set(high, self.rate);
        }
    }

    fn reset(&mut self) {
        self.splits = Default::default();
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let gains: [f32; 3] = std::array::from_fn(|k| match self.v[2] {
            n if n != 0 && n != k as i32 + 1 => 0.0,
            _ if self.v[3 + k] <= -600 => 0.0,
            _ => db(self.v[3 + k] as f32 / 10.0),
        });
        for (l, r) in left.iter_mut().zip(right) {
            let mut split = |k: usize, x: f32| {
                let (low, rest) = self.splits[k][0].next(x);
                let (mid, high) = self.splits[k][1].next(rest);
                [low, mid, high]
            };
            let (a, b) = (split(0, *l), split(1, *r));
            (*l, *r) = (0.0, 0.0);
            for k in 0..3 {
                let side = 0.5 * (a[k] - b[k]) * pct(self.v[6 + k]);
                let mid = 0.5 * (a[k] + b[k]);
                *l += (mid + side) * gains[k];
                *r += (mid - side) * gains[k];
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Bass Lifter

crate::stock! {
    bass_lifter, "WL Bass Lifter", "BASS LIFTER", "org.wlstudio.bass-lifter",
    "WL Studio: adds overtones to the bass, so that small speakers play it",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("cutoff", "Bass up to", "CUTOFF", PCT, 45, Unit::Hz(40.0, 400.0)),
        param("harmonics", "Overtones", "HARMONICS", PCT, 40, Unit::Percent),
        param("slope", "Overtones' brightness", "SLOPE", PCT, 40, Unit::Hz(200.0, 5000.0)),
        param("low", "Bass level", "LOW", (-240, 120), 0, Unit::Over(10.0, "dB")),
        param("high", "Level of the rest", "HIGH", (-240, 120), 0, Unit::Over(10.0, "dB")),
        param("low_cut", "Low cut", "LOW CUT", PCT, 0, Unit::Hz(10.0, 200.0)),
        param("invert", "Turn the bass over", "INVERT", (0, 1), 0, OFF_ON),
        param("mix", "Mix", "MIX", PCT, 100, Unit::Percent),
    ],
    engine: |rate| Box::new(BassLifter { rate, ..Default::default() }),
}

#[derive(Default)]
struct BassLifter {
    rate: f32,
    v: [i32; 8],
    split: [Split; 2],
    tone: [Svf; 2],
    clean: [Svf; 2],
    cut: [Svf; 2],
    level: [f32; 2],
}

impl Engine for BassLifter {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        let cutoff = ratio(pct(v[0]), 40.0, 400.0);
        for k in 0..2 {
            self.split[k].set(cutoff, self.rate);
            self.clean[k].set(cutoff, 0.3, 0.0, self.rate);
            self.tone[k].set(ratio(pct(v[2]), 200.0, 5000.0), 0.3, 0.0, self.rate);
            self.cut[k].set(ratio(pct(v[5]), 10.0, 200.0), 0.3, 0.0, self.rate);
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
        let (low, high) = (db(self.v[3] as f32 / 10.0), db(self.v[4] as f32 / 10.0));
        let low = if self.v[6] == 1 { -low } else { low };
        let (amount, mix) = (2.0 * pct(self.v[1]), pct(self.v[7]));
        let fall = (-1.0 / (0.05 * self.rate)).exp();
        for (l, r) in left.iter_mut().zip(right) {
            for (k, x) in [l, r].into_iter().enumerate() {
                let (bass, rest) = self.split[k].next(*x);
                // The overtones are as loud as the bass, however loud that is.
                self.level[k] = bass.abs().max(self.level[k] * fall);
                let level = self.level[k].max(1e-4);
                let n = bass / level;
                let over = (soft(3.0 * n) + 0.5 * (n * n - 0.5)) * level;
                let over = self.clean[k].next(over, Mode::High);
                let over = self.tone[k].next(over, Mode::Low);
                let mut y = (bass + over * amount) * low + rest * high;
                if self.v[5] > 0 {
                    y = self.cut[k].next(y, Mode::High);
                }
                *x += (y - *x) * mix;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Band Delay

/// Its bands.
const BANDS: usize = 8;

crate::stock! {
    band_delay, "WL Band Delay", "BAND DELAY", "org.wlstudio.band-delay",
    "WL Studio: an echo whose time differs from band to band",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("time", "Time", "TIME", (1, 32), 6, Unit::Int("/8 step")),
        param("slant", "High bands later", "SLANT", TWO, 40, Unit::Int("%")),
        param("order", "Order of the bands", "ORDER", (0, 3), 0, Unit::Names(&["Slope", "Zigzag", "Mixed", "Middle"])),
        param("feedback", "Feedback", "FEEDBACK", PCT, 35, Unit::Percent),
        param("spread", "Bands apart in pan", "SPREAD", PCT, 60, Unit::Percent),
        param("tilt", "Tone", "TONE", TWO, 0, Unit::Int("%")),
        param("dry", "Dry", "DRY", PCT, 100, Unit::Percent),
        param("wet", "Wet", "WET", PCT, 50, Unit::Percent),
    ],
    engine: |rate| Box::new(BandDelay {
        rate,
        v: [0; 8],
        splits: Default::default(),
        lines: (0..BANDS).map(|_| Line::new((2.0 * rate) as usize)).collect(),
        times: [Smooth::default(); BANDS],
    }),
}

struct BandDelay {
    rate: f32,
    v: [i32; 8],
    splits: [Split; BANDS - 1],
    lines: Vec<Line>,
    times: [Smooth; BANDS],
}

impl Engine for BandDelay {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        for (k, split) in self.splits.iter_mut().enumerate() {
            split.set(120.0 * 2f32.powi(k as i32), self.rate);
        }
        self.times = self.times.map(|t| Smooth::new(t.now, 60.0, self.rate));
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        self.splits = Default::default();
        let v = self.v;
        self.set(&v);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song) {
        let step = 15.0 / song.tempo as f32 * self.rate;
        let base = self.v[0] as f32 / 2.0 * step / 2.0;
        let slant = pct(self.v[1]);
        let place = |k: usize| match self.v[2] {
            0 => k as f32 / 7.0,
            1 => [0.0, 0.6, 0.2, 0.8, 0.4, 1.0, 0.5, 0.9][k],
            2 => [0.5, 0.1, 0.9, 0.3, 0.7, 0.0, 1.0, 0.4][k],
            _ => (k as f32 - 3.5).abs() / 3.5,
        };
        let times: [f32; BANDS] = std::array::from_fn(|k| base * (1.0 + slant * place(k)));
        let gains: [f32; BANDS] =
            std::array::from_fn(|k| db(12.0 * pct(self.v[5]) * (k as f32 / 3.5 - 1.0)));
        let (feedback, spread) = (0.95 * pct(self.v[3]), pct(self.v[4]));
        let (dry, wet) = (pct(self.v[6]), pct(self.v[7]));
        for (l, r) in left.iter_mut().zip(right) {
            let mut rest = 0.5 * (*l + *r);
            let mut out = [0.0; 2];
            for k in 0..BANDS {
                let band = match self.splits.get_mut(k) {
                    Some(split) => {
                        let (low, high) = split.next(rest);
                        rest = high;
                        low
                    }
                    None => rest,
                };
                let echo = self.lines[k].read(self.times[k].next(times[k]));
                self.lines[k].push(band + echo * feedback);
                let pan = spread * if k % 2 == 0 { -1.0 } else { 1.0 };
                out[0] += echo * gains[k] * (1.0 - pan).min(1.0);
                out[1] += echo * gains[k] * (1.0 + pan).min(1.0);
            }
            *l = *l * dry + out[0] * wet;
            *r = *r * dry + out[1] * wet;
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// XY Effects

crate::stock! {
    xy_effects, "WL XY Effects", "XY EFFECTS", "org.wlstudio.xy-effects",
    "WL Studio: twelve effects on two knobs, moved by an LFO on the beat",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("effect", "Effect", "EFFECT", (0, 11), 4, Unit::Names(&[
            "Distort", "Lo-fi", "Flanger", "Phaser", "Filter", "Delay", "Reverb", "Stereo", "Gate",
            "Grain", "Vowels", "Ring"])),
        param("x", "X", "X", (0, 1000), 500, Unit::Percent),
        param("y", "Y", "Y", (0, 1000), 300, Unit::Percent),
        param("wet", "Mix", "MIX", PCT, 100, Unit::Percent),
        param("rate", "Beats a cycle", "TEMPO", (0, 6), 3, Unit::Names(&["8", "4", "2", "1", "1/2", "1/4", "1/8"])),
        param("shape", "LFO shape", "SHAPE", (0, 2), 0, Unit::Names(&["Sine", "Saw", "Square"])),
        param("x_mod", "LFO on X", "X MOD", TWO, 0, Unit::Int("%")),
        param("y_mod", "LFO on Y", "Y MOD", TWO, 0, Unit::Int("%")),
        param("gain_in", "Gain before", "GAIN IN", (-240, 240), 0, Unit::Over(10.0, "dB")),
        param("gain_out", "Gain after", "GAIN OUT", (-240, 240), 0, Unit::Over(10.0, "dB")),
    ],
    engine: |rate| Box::new(XyEffects::new(rate)),
}

struct XyEffects {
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

impl XyEffects {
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
                    *out = self.filters[k][0].next(hot, Mode::Low);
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
                let (l, r) = self.reverb.next(input[0], input[1], 0.6 + 0.38 * x, 0.4);
                [input[0] + l * y, input[1] + r * y]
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

impl Engine for XyEffects {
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
// Guitar Rig

crate::stock! {
    amp_rack, "WL Amp Rack", "AMP RACK", "org.wlstudio.amp-rack",
    "WL Studio: gate, drive, amplifier, cabinet, chorus, echo and reverb in a row",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("gate", "Noise gate", "GATE", PCT, 0, Unit::Percent),
        param("drive", "Drive", "DRIVE", PCT, 40, Unit::Percent),
        param("model", "Drive kind", "MODEL", (0, 3), 0, Unit::Names(&["Tube", "Crunch", "Metal", "Fuzz"])),
        param("bass", "Bass", "BASS", (-120, 120), 0, Unit::Over(10.0, "dB")),
        param("middle", "Middle", "MIDDLE", (-120, 120), 0, Unit::Over(10.0, "dB")),
        param("treble", "Treble", "TREBLE", (-120, 120), 0, Unit::Over(10.0, "dB")),
        param("cabinet", "Cabinet", "CABINET", (0, 3), 1, Unit::Names(&["None", "Small", "Large", "Bright"])),
        param("chorus", "Chorus", "CHORUS", PCT, 0, Unit::Percent),
        param("echo", "Echo", "ECHO", PCT, 0, Unit::Percent),
        param("time", "Echo time", "TIME", (1, 16), 6, Unit::Int(" half steps")),
        param("reverb", "Reverb", "REVERB", PCT, 10, Unit::Percent),
        param("level", "Level", "LEVEL", (-240, 120), 0, Unit::Over(10.0, "dB")),
    ],
    engine: |rate| Box::new(AmpRack {
        rate,
        v: [0; 12],
        tone: Default::default(),
        cab: Default::default(),
        level: 0.0,
        chorus: Chorus::new(rate),
        echo: [Line::new((3.0 * rate) as usize), Line::new((3.0 * rate) as usize)],
        reverb: Reverb::new(rate),
    }),
}

struct AmpRack {
    rate: f32,
    v: [i32; 12],
    tone: [[Svf; 3]; 2],
    cab: [[Svf; 3]; 2],
    level: f32,
    chorus: Chorus,
    echo: [Line; 2],
    reverb: Reverb,
}

impl Engine for AmpRack {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        let gain = |k: usize| v[k] as f32 / 10.0;
        // Low cut, body, high cut.
        let cab = [
            (0.0, 0.0, 0.0),
            (110.0, 900.0, 4500.0),
            (65.0, 400.0, 3600.0),
            (90.0, 2200.0, 6500.0),
        ];
        let cab = cab[v[6].clamp(0, 3) as usize];
        for k in 0..2 {
            self.tone[k][0].set(150.0, 0.3, gain(3), self.rate);
            self.tone[k][1].set(700.0, 0.4, gain(4), self.rate);
            self.tone[k][2].set(3000.0, 0.3, gain(5), self.rate);
            self.cab[k][0].set(cab.0, 0.35, 0.0, self.rate);
            self.cab[k][1].set(cab.1, 0.4, 4.0, self.rate);
            self.cab[k][2].set(cab.2, 0.45, 0.0, self.rate);
        }
    }

    fn reset(&mut self) {
        (self.tone.iter_mut().chain(&mut self.cab).flatten()).for_each(Svf::clear);
        self.chorus.clear();
        self.echo.iter_mut().for_each(Line::clear);
        self.reverb.clear();
        self.level = 0.0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song) {
        let drive = ratio(
            pct(self.v[1]),
            1.0,
            [30.0, 80.0, 300.0, 800.0][self.v[2].clamp(0, 3) as usize],
        );
        let makeup = 1.0 / drive.powf(0.4);
        let floor = if self.v[0] == 0 {
            0.0
        } else {
            db(-80.0 + 0.6 * self.v[0] as f32)
        };
        let time = (7.5 / song.tempo as f32 * self.v[9] as f32 * self.rate).min(2.9 * self.rate);
        let [chorus, echo, reverb] = [7, 8, 10].map(|k| pct(self.v[k]));
        let level = db(self.v[11] as f32 / 10.0);
        let fall = (-1.0 / (0.08 * self.rate)).exp();
        for (l, r) in left.iter_mut().zip(right) {
            self.level = l.abs().max(r.abs()).max(self.level * fall);
            let open = if floor == 0.0 {
                1.0
            } else {
                (self.level / floor).powi(3).min(1.0)
            };
            let mut s = [*l * open, *r * open];
            for (k, s) in s.iter_mut().enumerate() {
                let hot = *s * drive;
                let mut y = match self.v[2] {
                    // A valve bends one half more than the other.
                    0 => soft(hot + 0.15) - soft(0.15),
                    1 => hot / (1.0 + hot.abs()),
                    2 => soft(1.5 * soft(hot)),
                    _ => hot.clamp(-0.8, 1.0),
                } * makeup
                    * 1.5;
                for (f, mode) in
                    self.tone[k]
                        .iter_mut()
                        .zip([Mode::LowShelf, Mode::Peak, Mode::HighShelf])
                {
                    y = f.next(y, mode);
                }
                if self.v[6] > 0 {
                    for (f, mode) in self.cab[k]
                        .iter_mut()
                        .zip([Mode::High, Mode::Peak, Mode::Low])
                    {
                        y = f.next(y, mode);
                    }
                }
                *s = y;
            }
            if chorus > 0.0 {
                s = self.chorus.next(s[0], s[1], chorus, self.rate).into();
            }
            for (k, s) in s.iter_mut().enumerate() {
                let back = self.echo[k].read(time);
                self.echo[k].push(*s + 0.4 * back);
                *s += back * echo;
            }
            if reverb > 0.0 {
                let (a, b) = self.reverb.next(s[0], s[1], 0.85, 0.5);
                s = [s[0] + 0.5 * a * reverb, s[1] + 0.5 * b * reverb];
            }
            (*l, *r) = (s[0] * level, s[1] * level);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Utility

crate::stock! {
    utility, "WL Utility", "UTILITY", "org.wlstudio.utility",
    "WL Studio: level, polarity, mono, swapped sides, DC out, mute and a tone of noise",
    instrument: false, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("gain", "Gain", "GAIN", (-600, 240), 0, Unit::Over(10.0, "dB")),
        param("invert_left", "Turn the left over", "INVERT L", (0, 1), 0, OFF_ON),
        param("invert_right", "Turn the right over", "INVERT R", (0, 1), 0, OFF_ON),
        param("width", "Width", "WIDTH", (0, 200), 100, Unit::Int("%")),
        param("swap", "Swap the sides", "SWAP", (0, 1), 0, OFF_ON),
        param("center", "Take DC out", "DC OUT", (0, 1), 0, OFF_ON),
        param("mute", "Mute", "MUTE", (0, 3), 0, Unit::Names(&["Off", "Left", "Right", "Both"])),
        param("noise", "Noise", "NOISE", PCT, 0, Unit::Percent),
    ],
    engine: |rate| Box::new(Utility { rate, ..Default::default() }),
}

#[derive(Default)]
struct Utility {
    rate: f32,
    v: [i32; 8],
    dc: [(f32, f32); 2],
    noise: Noise,
    gains: [Smooth; 2],
}

impl Engine for Utility {
    fn set(&mut self, v: &[i32]) {
        self.v.copy_from_slice(v);
        self.gains = self.gains.map(|g| Smooth::new(g.now, 3.0, self.rate));
    }

    fn reset(&mut self) {
        self.dc = Default::default();
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        let [gain, il, ir, width, swap, center, mute, noise] = self.v;
        let gain = if gain <= -600 {
            0.0
        } else {
            db(gain as f32 / 10.0)
        };
        let side = |inverted: i32, muted: bool| match (inverted, muted) {
            (_, true) => 0.0,
            (1, _) => -gain,
            _ => gain,
        };
        let to = [side(il, mute & 1 != 0), side(ir, mute & 2 != 0)];
        let k = 1.0 - TAU * 5.0 / self.rate;
        for (l, r) in left.iter_mut().zip(right) {
            let (a, b) = if swap == 1 { (*r, *l) } else { (*l, *r) };
            let (mid, wide) = (0.5 * (a + b), 0.5 * (a - b) * pct(width));
            let mut s = if width == 100 {
                [a, b]
            } else {
                [mid + wide, mid - wide]
            };
            if center == 1 {
                for (s, (x, y)) in s.iter_mut().zip(&mut self.dc) {
                    *y = *s - *x + k * *y;
                    *x = *s;
                    *s = *y;
                }
            }
            let hiss = if noise > 0 {
                0.25 * pct(noise) * self.noise.next()
            } else {
                0.0
            };
            *l = (s[0] + hiss) * self.gains[0].next(to[0]);
            *r = (s[1] + hiss) * self.gains[1].next(to[1]);
        }
    }
}
