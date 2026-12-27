//! WL Studio's own effects, one processor for all six module types ([`IDS`]). Each has Enable and four params, normalized:
//!
//! - **Rind Crusher** ([`CRUSH`]): Bits `16 − 14v`, Rate a hold of `1 + 39v²` frames, Drive `36v` dB into a soft clip, Mix.
//! - **Seed Stutter** ([`STUTTER`]): the last `v` of each cycle of Every (1, 2, 4 or 8 beats) repeats its first Slice
//!   (1/4 to 1/32 note), Mix.
//! - **Slice Pump** ([`PUMP`]): the volume dips by Depth at each step of Rate (1/2 to 1/16 note) and comes back along Curve
//!   within Length of the step.
//! - **Vine Ring** ([`RING`]): ring modulation at `20·200^v` Hz, Spread detunes the right channel, Shape fades the carrier from a
//!   sine to a square, Mix.
//! - **Juicer** ([`JUICE`]): the lows, mids and highs saturated apart: Amount, Bass and Air tilt it, Mix.
//! - **Backspin** ([`REVERSE`]): plays each Length (1/4 note to 1 bar) of its input backwards, Smooth fades its ends, Feedback
//!   sends it round again, Mix.
//!
//! On the song's beat grid while the transport plays; stopped, the beat runs on by itself. Nothing allocates while it
//! runs.

use std::f32::consts::{PI, TAU};

use crate::ProcessContext;

pub const CRUSH: u16 = 1020;
pub const STUTTER: u16 = 1021;
pub const PUMP: u16 = 1022;
pub const RING: u16 = 1023;
pub const JUICE: u16 = 1024;
pub const REVERSE: u16 = 1025;
pub const IDS: [u16; 6] = [CRUSH, STUTTER, PUMP, RING, JUICE, REVERSE];

/// Enable and four.
pub const PARAMS: usize = 5;

/// Slice of Seed Stutter and Rate of Slice Pump, in beats, with their names.
pub const SLICES: [(f64, &str); 4] = [(1.0, "1/4"), (0.5, "1/8"), (0.25, "1/16"), (0.125, "1/32")];
pub const RATES: [(f64, &str); 4] = [(2.0, "1/2"), (1.0, "1/4"), (0.5, "1/8"), (0.25, "1/16")];
pub const EVERY: [(f64, &str); 4] = [
    (1.0, "1 beat"),
    (2.0, "2 beats"),
    (4.0, "1 bar"),
    (8.0, "2 bars"),
];
pub const LENGTHS: [(f64, &str); 4] = [(1.0, "1/4"), (2.0, "1/2"), (4.0, "1 bar"), (0.5, "1/8")];

/// The most audio the ring holds, s.
const RING_SECONDS: f32 = 12.0;

pub fn name(id: u16) -> Option<&'static str> {
    Some(match id {
        CRUSH => "Rind Crusher",
        STUTTER => "Seed Stutter",
        PUMP => "Slice Pump",
        RING => "Vine Ring",
        JUICE => "Juicer",
        REVERSE => "Backspin",
        _ => return None,
    })
}

/// A new module's params.
pub fn defaults(id: u16) -> [f32; PARAMS] {
    match id {
        CRUSH => [1.0, 0.5, 0.3, 0.1, 1.0],
        STUTTER => [1.0, 2.0 / 3.0, 2.0 / 3.0, 0.25, 1.0],
        PUMP => [1.0, 1.0 / 3.0, 0.8, 0.5, 0.75],
        RING => [1.0, 0.5, 0.1, 0.0, 0.5],
        JUICE => [1.0, 0.4, 0.5, 0.5, 1.0],
        _ => [1.0, 0.0, 0.3, 0.0, 1.0],
    }
}

/// The item of a four-item table `v` picks.
fn pick(table: [(f64, &str); 4], v: f32) -> f64 {
    table[((v.clamp(0.0, 1.0) * 3.0).round() as usize).min(3)].0
}

pub struct MelonState {
    id: u16,
    p: [f32; PARAMS],
    sample_rate: f32,
    beat: f64,
    beat_step: f64,
    /// The input ring (the stutter's and Backspin's; empty for the others), and the next frame's index.
    ring: Vec<(f32, f32)>,
    at: usize,
    /// Frames since the cycle (stutter) or the block (Backspin) began.
    since: usize,
    /// Rind Crusher's held frame and how long it still holds.
    held: (f32, f32),
    hold: f32,
    /// Vine Ring's two carriers' phases, 0..1.
    phase: [f32; 2],
    /// Juicer's two low passes, a pair a channel.
    low: [[f32; 2]; 2],
    /// Slice Pump's smoothed gain.
    gain: f32,
}

impl MelonState {
    pub fn new(id: u16, sample_rate: f32) -> Self {
        let frames = match id {
            STUTTER | REVERSE => (RING_SECONDS * sample_rate) as usize + 1,
            _ => 0,
        };
        Self {
            id,
            p: defaults(id),
            sample_rate,
            beat: 0.0,
            beat_step: 2.0 / f64::from(sample_rate),
            ring: vec![(0.0, 0.0); frames],
            at: 0,
            since: 0,
            held: (0.0, 0.0),
            hold: 0.0,
            phase: [0.0; 2],
            low: [[0.0; 2]; 2],
            gain: 1.0,
        }
    }

    pub fn refresh(&mut self, params: &[f32], sample_rate: f32) {
        if sample_rate != self.sample_rate {
            *self = Self::new(self.id, sample_rate);
        }
        for (own, v) in self.p.iter_mut().zip(params) {
            *own = v.clamp(0.0, 1.0);
        }
    }

    pub fn reset(&mut self) {
        self.ring.fill((0.0, 0.0));
        (self.at, self.since, self.hold) = (0, 0, 0.0);
        (self.held, self.phase, self.low) = ((0.0, 0.0), [0.0; 2], [[0.0; 2]; 2]);
        (self.beat, self.gain) = (0.0, 1.0);
    }

    /// The frames its ring may still play from after the input went silent.
    pub fn ring_len(&self) -> usize {
        self.ring.len()
    }

    pub fn prepare_block(&mut self, context: ProcessContext) {
        self.beat_step = f64::from(context.tempo_bpm) / (60.0 * f64::from(context.sample_rate));
        if context.start_beat >= 0.0 {
            self.beat = context.start_beat;
        }
    }

    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (wet, mix) = match self.id {
            CRUSH => (self.crush(l, r), self.p[4]),
            STUTTER => (self.stutter(l, r), self.p[4]),
            PUMP => (self.pump(l, r), 1.0),
            RING => (self.ring_mod(l, r), self.p[4]),
            JUICE => ((self.juice(0, l), self.juice(1, r)), self.p[4]),
            _ => (self.reverse(l, r), self.p[4]),
        };
        self.beat += self.beat_step;
        (l + mix * (wet.0 - l), r + mix * (wet.1 - r))
    }

    fn crush(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.hold -= 1.0;
        if self.hold <= 0.0 {
            self.hold += 1.0 + 39.0 * self.p[2] * self.p[2];
            let steps = (15.0 - 14.0 * self.p[1]).exp2();
            let drive = 10f32.powf(36.0 * self.p[3] / 20.0);
            let one = |x: f32| {
                // A soft clip only once driven, so that Drive 0 leaves the level.
                let x = if self.p[3] > 0.0 {
                    (x * drive).tanh()
                } else {
                    x
                };
                (x * steps).round() / steps
            };
            self.held = (one(l), one(r));
        }
        self.held
    }

    fn write(&mut self, l: f32, r: f32) {
        self.ring[self.at] = (l, r);
        self.at = (self.at + 1) % self.ring.len();
    }

    /// The ring's frame `back` frames before the last one written.
    fn behind(&self, back: usize) -> (f32, f32) {
        let len = self.ring.len();
        self.ring[(self.at + 2 * len - 1 - back.min(len - 1)) % len]
    }

    fn stutter(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.write(l, r);
        let every = pick(EVERY, self.p[2]);
        let place = self.beat.rem_euclid(every);
        let begins = every * (1.0 - f64::from(self.p[3]));
        if place < begins || self.p[3] <= 0.0 {
            self.since = 0;
            return (l, r);
        }
        let slice = ((pick(SLICES, self.p[1]) / self.beat_step) as usize).max(1);
        let n = self.since;
        self.since += 1;
        // The first pass is the input itself; later ones go back to it. Each starts and ends in a 2 ms fade.
        let back = (n / slice) * slice;
        let (a, b) = self.behind(back);
        if back == 0 {
            return (a, b);
        }
        let fade = (0.002 * self.sample_rate).max(1.0);
        let edge = (n % slice).min(slice - 1 - n % slice) as f32;
        let g = ((edge + 1.0) / fade).min(1.0);
        (a * g, b * g)
    }

    fn pump(&mut self, l: f32, r: f32) -> (f32, f32) {
        let rate = pick(RATES, self.p[1]);
        let place = (self.beat.rem_euclid(rate) / rate) as f32;
        let along = (place / (0.05 + 0.95 * self.p[4])).min(1.0);
        let shape = along.powf(0.3 + 3.0 * self.p[3]);
        let target = 1.0 - self.p[2] * (1.0 - shape);
        // 2 ms of smoothing, so that the dip does not click.
        self.gain += (target - self.gain) / (0.002 * self.sample_rate).max(1.0);
        (l * self.gain, r * self.gain)
    }

    fn ring_mod(&mut self, l: f32, r: f32) -> (f32, f32) {
        let hz = 20.0 * 200f32.powf(self.p[1]);
        let shape = self.p[3];
        let mut carrier = |i: usize, hz: f32| {
            let s = (TAU * self.phase[i]).sin();
            self.phase[i] = (self.phase[i] + hz / self.sample_rate).fract();
            s + shape * ((s * 20.0).tanh() - s)
        };
        (
            l * carrier(0, hz),
            r * carrier(1, hz * (1.0 + 0.1 * self.p[2])),
        )
    }

    fn juice(&mut self, channel: usize, x: f32) -> f32 {
        let pole = |hz: f32| 1.0 - (-2.0 * PI * hz / self.sample_rate).exp();
        let (a, b) = (pole(180.0), pole(3200.0));
        let low = &mut self.low[channel];
        low[0] += a * (x - low[0]);
        low[1] += b * (x - low[1]);
        // A tail dying away ends at 0, not in subnormals, which are slow.
        for state in low.iter_mut().filter(|x| x.abs() < 1e-15) {
            *state = 0.0;
        }
        let bands = [low[0], low[1] - low[0], x - low[1]];
        let amount = self.p[1];
        let tilt = [self.p[2] * 2.0, 1.0, self.p[3] * 2.0];
        let drive = 1.0 + 7.0 * amount;
        // Quiet parts come up by up to `drive / makeup`, loud ones round off below 1.
        let makeup = 1.0 + 2.0 * amount;
        let sum: f32 = (bands.iter().zip(tilt))
            .map(|(&band, t)| {
                let t = 1.0 + amount * (t - 1.0);
                (band * drive).tanh() / makeup * t
            })
            .sum();
        sum.clamp(-4.0, 4.0)
    }

    fn reverse(&mut self, l: f32, r: f32) -> (f32, f32) {
        // Two blocks at most fit the ring: the one that plays and the one being taken in.
        let most = self.ring.len() / 2 - 1;
        let block = ((pick(LENGTHS, self.p[1]) / self.beat_step) as usize).clamp(2, most);
        let beats = block as f64 * self.beat_step;
        let n = ((self.beat.rem_euclid(beats) / self.beat_step) as usize).min(block - 1);
        // Frame n of a block plays frame −1 − n before it: 2n + 1 behind this one, which is written next.
        let (a, b) = self.behind(2 * n);
        let fade = (1.0 + 0.05 * self.p[2] * self.sample_rate).min(block as f32 / 2.0);
        let edge = n.min(block - 1 - n) as f32;
        let g = ((edge + 1.0) / fade).min(1.0);
        let wet = (a * g, b * g);
        let back = 0.9 * self.p[3];
        self.write(
            (l + back * wet.0).clamp(-4.0, 4.0),
            (r + back * wet.1).clamp(-4.0, 4.0),
        );
        wet
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn run(id: u16, params: [f32; PARAMS], input: &[f32]) -> Vec<f32> {
        let mut state = MelonState::new(id, RATE);
        state.refresh(&params, RATE);
        let mut out = Vec::new();
        for (i, block) in input.chunks(256).enumerate() {
            state.prepare_block(ProcessContext {
                sample_rate: RATE,
                tempo_bpm: 120.0,
                start_beat: (i * 256) as f64 / 24_000.0,
                playing: true,
            });
            out.extend(block.iter().map(|&x| state.process_frame(x, x).0));
        }
        out
    }

    fn sine(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (TAU * 220.0 * i as f32 / RATE).sin() * 0.8)
            .collect()
    }

    #[test]
    fn every_effect_stays_finite_and_bounded_at_any_setting() {
        let input = sine(100_000);
        for id in IDS {
            for k in 0..32 {
                let bit = |n: u32| if k >> n & 1 == 1 { 1.0 } else { 0.0 };
                let out = run(
                    id,
                    [1.0, bit(0), bit(1), bit(2), bit(3).max(bit(4))],
                    &input,
                );
                assert!(
                    out.iter().all(|x| x.is_finite() && x.abs() < 16.0),
                    "{id} {k}"
                );
            }
        }
    }

    #[test]
    fn mix_0_is_the_input() {
        let input = sine(10_000);
        for id in [CRUSH, STUTTER, RING, JUICE, REVERSE] {
            let mut p = defaults(id);
            p[4] = 0.0;
            assert_eq!(run(id, p, &input), input, "{id}");
        }
    }

    #[test]
    fn the_stutter_repeats_the_slice() {
        // Every beat (24 000 frames), its last half in 1/16 slices of 6000.
        let input: Vec<f32> = (0..24_000).map(|i| i as f32 / 24_000.0).collect();
        let out = run(STUTTER, [1.0, 2.0 / 3.0, 0.0, 0.5, 1.0], &input);
        assert_eq!(out[..18_000], input[..18_000]);
        assert!(
            (out[21_000] - input[15_000]).abs() < 1e-3,
            "{}",
            out[21_000]
        );
    }

    #[test]
    fn backspin_plays_a_beat_backwards() {
        let input: Vec<f32> = (0..48_000).map(|i| i as f32 / 48_000.0).collect();
        let out = run(REVERSE, [1.0, 0.0, 0.0, 0.0, 1.0], &input);
        assert!((out[24_000 + 6_000] - input[24_000 - 6_000]).abs() < 1e-3);
    }

    #[test]
    fn the_pump_dips_on_the_beat() {
        let out = run(PUMP, [1.0, 1.0 / 3.0, 1.0, 0.5, 1.0], &vec![1.0; 48_000]);
        assert!(out[24_500] < 0.1 && out[47_900] > 0.9);
    }
}
