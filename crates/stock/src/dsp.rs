//! What the sounds are made of: oscillators, filters, envelopes, delay lines.

use std::f32::consts::{PI, TAU};

/// A knob's position 0…1 as this many times between `lo` and `hi`, by ratio.
pub fn ratio(x: f32, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf(x.clamp(0.0, 1.0))
}

pub fn semitones(s: f32) -> f32 {
    (s / 12.0).exp2()
}

pub fn hz(key: f32) -> f32 {
    440.0 * semitones(key - 69.0)
}

pub fn db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}

/// Follows a value over a few milliseconds.
#[derive(Clone, Copy, Default)]
pub struct Smooth {
    pub now: f32,
    k: f32,
}

impl Smooth {
    pub fn new(now: f32, ms: f32, rate: f32) -> Self {
        Self {
            now,
            k: 1.0 - (-1000.0 / (ms * rate)).exp(),
        }
    }

    pub fn next(&mut self, to: f32) -> f32 {
        self.now += (to - self.now) * self.k;
        self.now
    }
}

/// xorshift32.
#[derive(Clone, Copy)]
pub struct Noise(pub u32);

impl Default for Noise {
    fn default() -> Self {
        Self(0x9E37_79B9)
    }
}

impl Noise {
    /// -1…1.
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
    }
}

/// The rounding of a step of 1 at phase `t` (0…1) for a step of `dt` a sample.
pub fn blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

/// Wave `kind` (sine, triangle, saw, square, pulse of width `pw`) at phase `t`.
pub fn wave(kind: i32, t: f32, dt: f32, pw: f32) -> f32 {
    let dt = dt.min(0.49);
    match kind {
        0 => (TAU * t).sin(),
        1 => 1.0 - 4.0 * (t - 0.5).abs(),
        2 => 2.0 * t - 1.0 - blep(t, dt),
        _ => {
            let pw = if kind == 3 { 0.5 } else { pw.clamp(0.05, 0.95) };
            let up = if t < pw { 1.0 } else { -1.0 };
            up + blep(t, dt) - blep((t + 1.0 - pw).fract(), dt)
        }
    }
}

/// A state variable filter (trapezoidal).
#[derive(Clone, Copy, Default)]
pub struct Svf {
    a: f32,
    b: f32,
    g: f32,
    k: f32,
    gain: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Low,
    Band,
    High,
    Notch,
    Peak,
    LowShelf,
    HighShelf,
}

impl Svf {
    /// `resonance` 0…1; `gain` in dB for the shelves and the peak.
    pub fn set(&mut self, freq: f32, resonance: f32, gain: f32, rate: f32) {
        self.g = (PI * (freq / rate).clamp(1e-5, 0.49)).tan();
        self.k = 2.0 - 1.96 * resonance.clamp(0.0, 1.0);
        self.gain = db(gain);
    }

    pub fn next(&mut self, x: f32, mode: Mode) -> f32 {
        let d = 1.0 / (1.0 + self.g * (self.g + self.k));
        let high = (x - (self.g + self.k) * self.a - self.b) * d;
        let band = self.g * high + self.a;
        let low = self.g * band + self.b;
        self.a = self.g * high + band;
        self.b = self.g * band + low;
        match mode {
            Mode::Low => low,
            Mode::Band => band * self.k,
            Mode::High => high,
            Mode::Notch => low + high,
            Mode::Peak => x + (self.gain - 1.0) * self.k * band,
            Mode::LowShelf => x + (self.gain - 1.0) * low,
            Mode::HighShelf => x + (self.gain - 1.0) * high,
        }
    }

    pub fn clear(&mut self) {
        (self.a, self.b) = (0.0, 0.0);
    }
}

/// A delay line read between its samples.
#[derive(Clone, Default)]
pub struct Line {
    data: Vec<f32>,
    at: usize,
}

impl Line {
    pub fn new(frames: usize) -> Self {
        Self {
            data: vec![0.0; frames.next_power_of_two()],
            at: 0,
        }
    }

    pub fn push(&mut self, x: f32) {
        self.at = (self.at + 1) & (self.data.len() - 1);
        self.data[self.at] = x;
    }

    /// The sound `delay` frames ago (0: the last one pushed).
    pub fn read(&self, delay: f32) -> f32 {
        let delay = delay.clamp(0.0, self.data.len() as f32 - 3.0);
        let (whole, part) = (delay as usize, delay.fract());
        let mask = self.data.len() - 1;
        let a = self.data[self.at.wrapping_sub(whole) & mask];
        let b = self.data[self.at.wrapping_sub(whole + 1) & mask];
        a + (b - a) * part
    }

    pub fn clear(&mut self) {
        self.data.fill(0.0);
    }
}

/// An envelope: attack, decay, sustain, release in seconds, each curve but the attack's falling by ratio.
#[derive(Clone, Copy, Default)]
pub struct Adsr {
    pub level: f32,
    stage: u8,
}

#[derive(Clone, Copy, Default)]
pub struct Times {
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

impl Adsr {
    pub fn on(&mut self) {
        self.stage = 1;
    }

    pub fn off(&mut self) {
        if self.stage != 0 {
            self.stage = 3;
        }
    }

    pub fn done(&self) -> bool {
        self.stage == 0
    }

    pub fn next(&mut self, t: &Times, rate: f32) -> f32 {
        let fall = |s: f32| 1.0 - (-5.0 / (s.max(0.001) * rate)).exp();
        match self.stage {
            1 => {
                self.level += 1.0 / (t.attack.max(0.0008) * rate);
                if self.level >= 1.0 {
                    (self.level, self.stage) = (1.0, 2);
                }
            }
            2 => self.level += (t.sustain - self.level) * fall(t.decay),
            3 => {
                self.level -= self.level * fall(t.release);
                if self.level < 1e-4 {
                    (self.level, self.stage) = (0.0, 0);
                }
            }
            _ => {}
        }
        self.level
    }
}

/// Two copies that sweep round the sound: the width of a pad.
pub struct Chorus {
    lines: [Line; 2],
    phase: f32,
}

impl Chorus {
    pub fn new(rate: f32) -> Self {
        let frames = (0.05 * rate) as usize;
        Self {
            lines: [Line::new(frames), Line::new(frames)],
            phase: 0.0,
        }
    }

    pub fn next(&mut self, l: f32, r: f32, mix: f32, rate: f32) -> (f32, f32) {
        self.phase = (self.phase + 0.6 / rate).fract();
        let at = |turn: f32| (0.012 + 0.004 * (TAU * (self.phase + turn)).sin()) * rate;
        self.lines[0].push(l);
        self.lines[1].push(r);
        let (a, b) = (self.lines[0].read(at(0.0)), self.lines[1].read(at(0.25)));
        (l + mix * (a - 0.3 * l), r + mix * (b - 0.3 * r))
    }

    pub fn clear(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
    }
}

/// Soft saturation that leaves quiet sound alone.
pub fn soft(x: f32) -> f32 {
    x.tanh()
}

/// A small reverb: four delay lines into each other.
pub struct Reverb {
    lines: [Line; 4],
    damp: [f32; 4],
    size: [f32; 4],
}

impl Reverb {
    pub fn new(rate: f32) -> Self {
        let size = [0.0297, 0.0371, 0.0411, 0.0437].map(|s| s * rate);
        Self {
            lines: size.map(|s| Line::new(2 * s as usize + 8)),
            damp: [0.0; 4],
            size,
        }
    }

    /// `feedback` 0…1, `damp` 0 (bright) … 1.
    pub fn next(&mut self, l: f32, r: f32, feedback: f32, damp: f32) -> (f32, f32) {
        let mut out = [0.0; 4];
        for (k, out) in out.iter_mut().enumerate() {
            let x = self.lines[k].read(self.size[k] * 1.7);
            self.damp[k] += (x - self.damp[k]) * (1.0 - 0.9 * damp);
            *out = self.damp[k];
        }
        let half = 0.5 * out.iter().sum::<f32>();
        for (k, line) in self.lines.iter_mut().enumerate() {
            let input = if k % 2 == 0 { l } else { r };
            line.push(input + (out[k] - half) * feedback.min(0.98));
        }
        (out[0] + out[2], out[1] + out[3])
    }

    pub fn clear(&mut self) {
        self.lines.iter_mut().for_each(Line::clear);
        self.damp = [0.0; 4];
    }
}

/// Splits a sound in two that add up to it again: the part under `freq` (fourth order) and the rest.
#[derive(Clone, Copy, Default)]
pub struct Split([Svf; 2]);

impl Split {
    pub fn set(&mut self, freq: f32, rate: f32) {
        self.0.iter_mut().for_each(|f| f.set(freq, 0.3, 0.0, rate));
    }

    pub fn next(&mut self, x: f32) -> (f32, f32) {
        let low = self.0[0].next(x, Mode::Low);
        let low = self.0[1].next(low, Mode::Low);
        (low, x - low)
    }
}

/// Moves pitch: two heads run through a short piece of the past, each faded out where it jumps.
pub struct Shifter {
    line: Line,
    at: f32,
}

impl Shifter {
    pub fn new(rate: f32) -> Self {
        Self {
            line: Line::new((0.25 * rate) as usize),
            at: 0.0,
        }
    }

    /// `ratio` times the pitch, in pieces of `window` frames.
    pub fn next(&mut self, x: f32, ratio: f32, window: f32) -> f32 {
        self.line.push(x);
        if (ratio - 1.0).abs() < 1e-5 {
            return x;
        }
        self.at = (self.at + (1.0 - ratio) / window).rem_euclid(1.0);
        let other = (self.at + 0.5).fract();
        let weight = |t: f32| (PI * t).sin().powi(2);
        self.line.read(self.at * window) * weight(self.at)
            + self.line.read(other * window) * weight(other)
    }

    pub fn clear(&mut self) {
        self.line.clear();
        self.at = 0.0;
    }
}
