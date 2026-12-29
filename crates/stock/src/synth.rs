//! The instruments: a virtual analog, a two-operator FM, a plucked string, an additive one and a drum synthesizer. Every
//! instrument is a [`Bank`] of voices of its own kind.

use std::f32::consts::TAU;

use lemon_small_fx::Display;
use os_ui::{Canvas, Rect};

use crate::dsp::{
    Adsr, Chorus, Line, Mode, Noise, Svf, Times, db, hz, ratio, semitones, soft, wave,
};
use crate::plugin::{Engine, Song, param};
use crate::unit::Unit;

/// The voices an instrument plays at once.
const VOICES: usize = 16;

/// One note's sound under the settings `C` worked out from the knobs.
trait Voice<C>: Send {
    fn new(rate: f32) -> Self;
    fn start(&mut self, c: &C, key: u8, velocity: f32);
    fn stop(&mut self, c: &C);
    /// Adds to the sides, at `pitch` (a key with its fraction); `false` once the note is over.
    fn play(&mut self, c: &C, pitch: f32, left: &mut [f32], right: &mut [f32]) -> bool;
}

struct Slot<V> {
    voice: V,
    key: u8,
    held: bool,
    on: bool,
    tune: f32,
    age: u64,
}

/// The voices, the settings, and what comes after the voices.
struct Bank<C, V> {
    c: C,
    make: fn(&[i32], f32) -> C,
    after: fn(&C) -> (f32, f32),
    slots: Vec<Slot<V>>,
    chorus: Chorus,
    bend: f32,
    age: u64,
    rate: f32,
}

impl<C: Send, V: Voice<C>> Bank<C, V> {
    /// `make` works the settings out, `after` gives the level and the chorus.
    fn new(
        rate: f32,
        start: &[i32],
        make: fn(&[i32], f32) -> C,
        after: fn(&C) -> (f32, f32),
    ) -> Self {
        let slot = |_| Slot {
            voice: V::new(rate),
            key: 0,
            held: false,
            on: false,
            tune: 0.0,
            age: 0,
        };
        Self {
            c: make(start, rate),
            make,
            after,
            slots: (0..VOICES).map(slot).collect(),
            chorus: Chorus::new(rate),
            bend: 0.0,
            age: 0,
            rate,
        }
    }
}

impl<C: Send, V: Voice<C>> Engine for Bank<C, V> {
    fn set(&mut self, v: &[i32]) {
        self.c = (self.make)(v, self.rate);
    }

    fn reset(&mut self) {
        self.slots
            .iter_mut()
            .for_each(|s| (s.on, s.held) = (false, false));
        self.chorus.clear();
    }

    fn note_on(&mut self, key: u8, velocity: f32) {
        self.age += 1;
        // A free voice, then the oldest let go, then the oldest.
        let slot = (self.slots.iter_mut()).min_by_key(|s| (s.on, s.held, s.age));
        let slot = slot.expect("a bank has voices");
        (slot.key, slot.held, slot.on, slot.tune, slot.age) = (key, true, true, 0.0, self.age);
        slot.voice.start(&self.c, key, velocity);
    }

    fn note_off(&mut self, key: u8) {
        let held = self
            .slots
            .iter_mut()
            .filter(|s| s.on && s.held && s.key == key);
        if let Some(slot) = held.min_by_key(|s| s.age) {
            slot.held = false;
            slot.voice.stop(&self.c);
        }
    }

    fn tune(&mut self, key: u8, semitones: f32) {
        for slot in self.slots.iter_mut().filter(|s| s.key == key) {
            slot.tune = semitones;
        }
    }

    fn bend(&mut self, semitones: f32) {
        self.bend = semitones;
    }

    fn sounds(&self) -> bool {
        self.slots.iter().any(|s| s.on)
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], _: Song) {
        left.fill(0.0);
        right.fill(0.0);
        for slot in self.slots.iter_mut().filter(|s| s.on) {
            let pitch = f32::from(slot.key) + slot.tune + self.bend;
            slot.on = slot.voice.play(&self.c, pitch, left, right);
        }
        let (level, chorus) = (self.after)(&self.c);
        for (l, r) in left.iter_mut().zip(right) {
            if chorus > 0.0 {
                (*l, *r) = self.chorus.next(*l, *r, chorus, self.rate);
            }
            (*l, *r) = (*l * level, *r * level);
        }
    }
}

fn pct(v: i32) -> f32 {
    v as f32 / 100.0
}

const PCT: (i32, i32) = (0, 100);
const TWO: (i32, i32) = (-100, 100);
const LEVEL: (i32, i32) = (-300, 120);
const TENTH: Unit = Unit::Over(10.0, "dB");

/// Seconds of a 0…100 knob whose text says the same.
fn seconds(v: i32, lo: f32, hi: f32) -> f32 {
    ratio(pct(v), lo, hi) / 1000.0
}

const ATTACK: Unit = Unit::Ms(1.0, 5000.0);
const FALL: Unit = Unit::Ms(5.0, 10_000.0);

/// Two envelopes, volume's and filter's, over two seconds.
fn envelope(c: &mut Canvas, r: Rect, v: &[i32]) {
    use lemon_small_fx::view;
    // The settings from the attack on: attack, decay, sustain, release.
    let at = 11;
    let (a, d) = (
        seconds(v[at], 1.0, 5000.0),
        seconds(v[at + 1], 5.0, 10_000.0),
    );
    let (s, rel) = (pct(v[at + 2]), seconds(v[at + 3], 5.0, 10_000.0));
    let two = |x: f32| x + 1.0;
    view::transfer(c, r, 1.0, 1.05, |x| {
        let t = two(x);
        let on = |t: f32| match t < a {
            true => t / a,
            false => s + (1.0 - s) * (-5.0 * (t - a) / d).exp(),
        };
        let y = if t < 1.2 {
            on(t)
        } else {
            on(1.2) * (-5.0 * (t - 1.2) / rel).exp()
        };
        2.0 * y - 1.0
    });
}

// ---------------------------------------------------------------------------------------------------------------------
// Analog

const WAVES: &[&str] = &["Sine", "Triangle", "Saw", "Square", "Pulse"];

crate::stock! {
    analog, "WL Analog", "ANALOG", "org.wlstudio.analog",
    "WL Studio: virtual analog synthesizer with two oscillators, a stack, a filter and an LFO",
    instrument: true, columns: 5, top: 96.0,
    version: Some(1), fields: &[], tail: &[], blank: None,
    display: Some(Display { r: Rect::new(8.0, 8.0, 724.0, 88.0), draw: envelope }),
    table: [
        param("wave1", "Oscillator 1", "OSC 1", (0, 4), 2, Unit::Names(WAVES)),
        param("wave2", "Oscillator 2", "OSC 2", (0, 4), 2, Unit::Names(WAVES)),
        param("semi2", "Oscillator 2's pitch", "OSC 2 PITCH", (-24, 24), 0, Unit::Int(" semi")),
        param("detune", "Detune", "DETUNE", PCT, 20, Unit::Percent),
        param("mix2", "Oscillator 2's level", "OSC 2 LEVEL", PCT, 50, Unit::Percent),
        param("low", "Sub (left) or noise (right)", "SUB | NOISE", TWO, 0, Unit::Int("%")),
        param("stack", "Stacked voices", "STACK", (1, 7), 1, Unit::Int("")),
        param("cutoff", "Cutoff", "CUTOFF", (0, 1000), 800, Unit::Hz(30.0, 18_000.0)),
        param("resonance", "Resonance", "RESO", PCT, 15, Unit::Percent),
        param("env", "Envelope on the cutoff", "FILTER ENV", TWO, 20, Unit::Int("%")),
        param("env_decay", "Cutoff envelope's decay", "FILTER DEC", PCT, 55, FALL),
        param("attack", "Attack", "ATTACK", PCT, 5, ATTACK),
        param("decay", "Decay", "DECAY", PCT, 55, FALL),
        param("sustain", "Sustain", "SUSTAIN", PCT, 80, Unit::Percent),
        param("release", "Release", "RELEASE", PCT, 40, FALL),
        param("lfo", "LFO speed", "LFO", PCT, 50, Unit::Hz(0.05, 20.0)),
        param("vibrato", "LFO on the pitch", "VIBRATO", PCT, 0, Unit::Percent),
        param("wobble", "LFO on the cutoff", "WOBBLE", PCT, 0, Unit::Percent),
        param("chorus", "Chorus", "CHORUS", PCT, 0, Unit::Percent),
        param("level", "Level", "LEVEL", LEVEL, 0, TENTH),
    ],
    engine: |rate| Box::new(Bank::<_, AnalogVoice>::new(
        rate, &SPEC.start(), Analog::new, |c| (c.level, c.chorus))),
}

struct Analog {
    rate: f32,
    waves: [i32; 2],
    semi2: f32,
    detune: f32,
    mix2: f32,
    sub: f32,
    noise: f32,
    stack: usize,
    cutoff: f32,
    resonance: f32,
    env: f32,
    env_times: Times,
    times: Times,
    lfo: f32,
    vibrato: f32,
    wobble: f32,
    chorus: f32,
    level: f32,
}

impl Analog {
    fn new(v: &[i32], rate: f32) -> Self {
        let decay = seconds(v[10], 5.0, 10_000.0);
        Self {
            rate,
            waves: [v[0], v[1]],
            semi2: v[2] as f32,
            detune: pct(v[3]),
            mix2: pct(v[4]),
            sub: pct(-v[5]).max(0.0),
            noise: pct(v[5]).max(0.0),
            stack: v[6].clamp(1, 7) as usize,
            cutoff: v[7] as f32 / 1000.0,
            resonance: 0.97 * pct(v[8]),
            env: pct(v[9]),
            env_times: Times {
                attack: 0.001,
                decay,
                sustain: 0.0,
                release: decay,
            },
            times: Times {
                attack: seconds(v[11], 1.0, 5000.0),
                decay: seconds(v[12], 5.0, 10_000.0),
                sustain: pct(v[13]),
                release: seconds(v[14], 5.0, 10_000.0),
            },
            lfo: ratio(pct(v[15]), 0.05, 20.0),
            vibrato: pct(v[16]).powi(2),
            wobble: pct(v[17]),
            chorus: pct(v[18]),
            level: 0.22 * db(v[19] as f32 / 10.0),
        }
    }
}

struct AnalogVoice {
    phases: [[f32; 7]; 2],
    sub: f32,
    lfo: f32,
    filters: [[Svf; 2]; 2],
    amp: Adsr,
    env: Adsr,
    velocity: f32,
    noise: Noise,
}

impl Voice<Analog> for AnalogVoice {
    fn new(_: f32) -> Self {
        Self {
            phases: [[0.0; 7]; 2],
            sub: 0.0,
            lfo: 0.0,
            filters: Default::default(),
            amp: Adsr::default(),
            env: Adsr::default(),
            velocity: 0.0,
            noise: Noise::default(),
        }
    }

    fn start(&mut self, _: &Analog, _: u8, velocity: f32) {
        if self.amp.done() {
            // A stack starts apart, one voice alone at its start.
            for (k, p) in self.phases.iter_mut().flatten().enumerate() {
                *p = if k % 7 == 0 {
                    0.0
                } else {
                    0.5 + 0.5 * self.noise.next()
                };
            }
            self.filters = Default::default();
            (self.sub, self.lfo) = (0.0, 0.0);
        }
        self.velocity = velocity;
        self.env.level = 0.0;
        self.env.on();
        self.amp.on();
    }

    fn stop(&mut self, _: &Analog) {
        self.amp.off();
        self.env.off();
    }

    fn play(&mut self, c: &Analog, pitch: f32, left: &mut [f32], right: &mut [f32]) -> bool {
        let n = c.stack;
        let each = 1.0 / (n as f32).sqrt();
        for (left, right) in left.chunks_mut(16).zip(right.chunks_mut(16)) {
            self.lfo = (self.lfo + c.lfo * left.len() as f32 / c.rate).fract();
            let lfo = (TAU * self.lfo).sin();
            let base = pitch + 2.0 * c.vibrato * lfo;
            // Where each copy sits: -1…1.
            let place = |k: usize| {
                if n == 1 {
                    0.0
                } else {
                    2.0 * k as f32 / (n - 1) as f32 - 1.0
                }
            };
            let mut steps = [[0.0; 7]; 2];
            for (osc, steps) in steps.iter_mut().enumerate() {
                let own = if osc == 0 {
                    0.0
                } else {
                    c.semi2 + 0.25 * c.detune
                };
                for (k, step) in steps.iter_mut().enumerate().take(n) {
                    *step = hz(base + own + 0.6 * c.detune * place(k)) / c.rate;
                }
            }
            let env = self.env.level;
            let at = c.cutoff + 0.6 * c.env * env + 0.3 * c.wobble * lfo + (pitch - 60.0) / 400.0;
            let freq = ratio(at, 30.0, 18_000.0);
            (self.filters.iter_mut().flatten()).for_each(|f| f.set(freq, c.resonance, 0.0, c.rate));
            for (l, r) in left.iter_mut().zip(right) {
                self.env.next(&c.env_times, c.rate);
                let amp = self.amp.next(&c.times, c.rate) * self.velocity;
                let mut s = [0.0; 2];
                for osc in 0..2 {
                    let level = if osc == 0 { 1.0 - 0.5 * c.mix2 } else { c.mix2 } * each;
                    if level == 0.0 {
                        continue;
                    }
                    for k in 0..n {
                        let p = &mut self.phases[osc][k];
                        let x = wave(c.waves[osc], *p, steps[osc][k], 0.25) * level;
                        *p = (*p + steps[osc][k]).fract();
                        let pan = 0.7 * place(k) * if osc == 0 { 1.0 } else { -1.0 };
                        s[0] += x * (1.0 - pan).min(1.0);
                        s[1] += x * (1.0 + pan).min(1.0);
                    }
                }
                self.sub = (self.sub + 0.5 * steps[0][0]).fract();
                let more =
                    c.sub * wave(3, self.sub, 0.5 * steps[0][0], 0.5) + c.noise * self.noise.next();
                for (s, f) in s.iter_mut().zip(&mut self.filters) {
                    let y = f[0].next(*s + more, Mode::Low);
                    *s = f[1].next(soft(0.7 * y) / 0.7, Mode::Low);
                }
                *l += s[0] * amp;
                *r += s[1] * amp;
            }
        }
        !self.amp.done()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// FM

const WHOLE: (i32, i32) = (0, 65536);

crate::stock! {
    fm, "WL FM", "FM", "org.wlstudio.fm",
    "WL Studio: two-operator FM synthesizer",
    instrument: true, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("attack", "Attack", "ATTACK", WHOLE, 0, Unit::Percent),
        param("decay", "Decay", "DECAY", WHOLE, 42598, Unit::Percent),
        param("release", "Release", "RELEASE", WHOLE, 26000, Unit::Percent),
        param("coarse", "Modulator's ratio", "COARSE", WHOLE, 19000, Unit::Percent),
        param("fine", "Modulator's ratio, fine", "FINE", WHOLE, 0, Unit::Percent),
        param("mod_init", "Modulation at the start", "MOD INIT", WHOLE, 16000, Unit::Percent),
        param("mod_decay", "Modulation's decay", "MOD DEC", WHOLE, 40000, Unit::Percent),
        param("mod_sustain", "Modulation's sustain", "MOD SUS", WHOLE, 5000, Unit::Percent),
        param("mod_release", "Modulation's release", "MOD REL", WHOLE, 30000, Unit::Percent),
        param("mod_velocity", "Velocity on the modulation", "MOD VEL", WHOLE, 40000, Unit::Percent),
        param("vibrato", "Vibrato", "VIBRATO", WHOLE, 0, Unit::Percent),
        param("waveform", "Waveform", "WAVE", WHOLE, 29295, Unit::Percent),
        param("thru", "Modulator heard", "MOD THRU", WHOLE, 0, Unit::Percent),
        param("lfo", "LFO speed", "LFO", WHOLE, 27132, Unit::Percent),
    ],
    engine: |rate| Box::new(Bank::<_, FmVoice>::new(rate, &SPEC.start(), Fm::new, |_| (0.35, 0.0))),
}

struct Fm {
    rate: f32,
    attack: f32,
    decay: f32,
    release: f32,
    ratio: f32,
    init: f32,
    mod_decay: f32,
    sustain: f32,
    mod_release: f32,
    velocity: f32,
    vibrato: f32,
    rich: f32,
    thru: f32,
    lfo: f32,
}

impl Fm {
    fn new(v: &[i32], rate: f32) -> Self {
        let p = |k: usize| (v[k] as f32 / 65536.0).clamp(0.0, 1.0);
        let whole = (40.1 * p(3) * p(3)).floor();
        let fine = match p(4) {
            f if f < 0.5 => 0.2 * f * f,
            f => match (8.9 * f) as i32 {
                4 => 0.25,
                5 => 1.0 / 3.0,
                6 => 0.5,
                7 => 2.0 / 3.0,
                _ => 0.75,
            },
        };
        let to = |a: f32| 1.0 - (-(a.exp()) / rate).exp();
        Self {
            rate,
            attack: to(8.0 - 8.0 * p(0)),
            decay: if p(1) > 0.98 {
                0.0
            } else {
                to(5.0 - 8.0 * p(1))
            },
            release: to(5.0 - 5.0 * p(2)),
            ratio: whole + fine,
            init: p(5) * p(5),
            mod_decay: to(6.0 - 7.0 * p(6)),
            sustain: p(7) * p(7),
            mod_release: to(5.0 - 8.0 * p(8)),
            velocity: p(9),
            vibrato: 0.5 * p(10) * p(10),
            rich: 0.5 - 3.0 * p(11) * p(11),
            thru: 0.25 * p(12) * p(12),
            lfo: 25.0 * p(13) * p(13),
        }
    }
}

struct FmVoice {
    carrier: f32,
    modulator: f32,
    lfo: f32,
    rise: f32,
    amp: f32,
    depth: f32,
    held: bool,
    last: f32,
}

impl Voice<Fm> for FmVoice {
    fn new(_: f32) -> Self {
        Self {
            carrier: 0.0,
            modulator: 0.0,
            lfo: 0.0,
            rise: 0.0,
            amp: 0.0,
            depth: 0.0,
            held: false,
            last: 0.0,
        }
    }

    fn start(&mut self, c: &Fm, _: u8, velocity: f32) {
        // Louder keys sound brighter.
        self.depth = c.init * (1.0 - c.velocity + c.velocity * 1.4 * velocity);
        (self.carrier, self.modulator, self.rise) = (0.0, 0.0, 0.0);
        self.amp = 0.3 + 0.7 * velocity * velocity;
        (self.held, self.last) = (true, 1.0);
    }

    fn stop(&mut self, _: &Fm) {
        self.held = false;
    }

    fn play(&mut self, c: &Fm, pitch: f32, left: &mut [f32], right: &mut [f32]) -> bool {
        for (l, r) in left.iter_mut().zip(right) {
            self.lfo = (self.lfo + c.lfo / c.rate).fract();
            let step = hz(pitch + c.vibrato * (TAU * self.lfo).sin()) / c.rate;
            self.modulator = (self.modulator + step * c.ratio).fract();
            self.carrier = (self.carrier + step).fract();
            self.rise += (1.0 - self.rise) * c.attack;
            if self.held {
                self.amp -= self.amp * c.decay;
                self.depth += (c.sustain - self.depth) * c.mod_decay;
            } else {
                self.amp -= self.amp * c.release;
                self.depth -= self.depth * c.mod_release;
            }
            let m = (TAU * self.modulator).sin();
            let x = (TAU * (self.carrier + 1.6 * self.depth * m)).sin();
            let y = x + x * x * x * c.rich * 0.8;
            let y = (y + c.thru * m * 4.0) * self.amp * self.rise;
            *l += y;
            *r += y;
        }
        self.amp > 1e-4
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// String

crate::stock! {
    string, "WL String", "STRING", "org.wlstudio.string",
    "WL Studio: a string plucked, picked or bowed, on a body, with an amplifier",
    instrument: true, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("touch", "Played with", "TOUCH", (0, 3), 0, Unit::Names(&["Finger", "Pick", "Hammer", "Bow"])),
        param("decay", "Rings for", "DECAY", PCT, 60, Unit::Ms(80.0, 20_000.0)),
        param("color", "Brightness", "COLOR", PCT, 55, Unit::Percent),
        param("position", "Where it is played", "POSITION", (2, 50), 15, Unit::Int("%")),
        param("release", "Damping at the end", "RELEASE", PCT, 40, Unit::Ms(10.0, 5000.0)),
        param("second", "Second string", "2ND STRING", PCT, 30, Unit::Percent),
        param("detune", "Second string's detune", "DETUNE", PCT, 20, Unit::Percent),
        param("bass", "Bass", "BASS", (-150, 150), 0, TENTH),
        param("middle", "Middle", "MIDDLE", (-150, 150), 0, TENTH),
        param("treble", "Treble", "TREBLE", (-150, 150), 0, TENTH),
        param("drive", "Amplifier's drive", "DRIVE", PCT, 0, Unit::Percent),
        param("level", "Level", "LEVEL", LEVEL, 0, TENTH),
    ],
    engine: |rate| Box::new(Strings {
        bank: Bank::new(rate, &SPEC.start(), StringSet::new, |_| (1.0, 0.0)),
        tone: Default::default(),
        cab: Default::default(),
    }),
}

struct StringSet {
    rate: f32,
    touch: i32,
    decay: f32,
    color: f32,
    position: f32,
    release: f32,
    second: f32,
    detune: f32,
    eq: [f32; 3],
    drive: f32,
    level: f32,
}

impl StringSet {
    fn new(v: &[i32], rate: f32) -> Self {
        Self {
            rate,
            touch: v[0],
            decay: seconds(v[1], 80.0, 20_000.0),
            color: pct(v[2]),
            position: pct(v[3]),
            release: seconds(v[4], 10.0, 5000.0),
            second: pct(v[5]),
            detune: 0.25 * pct(v[6]),
            eq: [v[7], v[8], v[9]].map(|g| g as f32 / 10.0),
            drive: pct(v[10]),
            level: db(v[11] as f32 / 10.0),
        }
    }
}

/// The strings' sound through the amplifier: it hears them all together.
struct Strings {
    bank: Bank<StringSet, StringVoice>,
    tone: [[Svf; 3]; 2],
    cab: [Svf; 2],
}

impl Engine for Strings {
    fn set(&mut self, v: &[i32]) {
        self.bank.set(v);
        let c = &self.bank.c;
        for tone in &mut self.tone {
            for (f, (freq, gain)) in tone.iter_mut().zip([(180.0, 0), (800.0, 1), (2800.0, 2)]) {
                f.set(freq, 0.3, c.eq[gain], c.rate);
            }
        }
        self.cab
            .iter_mut()
            .for_each(|f| f.set(4200.0, 0.4, 0.0, c.rate));
    }
    fn reset(&mut self) {
        self.bank.reset();
        (self.tone.iter_mut().flatten().chain(&mut self.cab)).for_each(Svf::clear);
    }
    fn note_on(&mut self, key: u8, velocity: f32) {
        self.bank.note_on(key, velocity);
    }
    fn note_off(&mut self, key: u8) {
        self.bank.note_off(key);
    }
    fn tune(&mut self, key: u8, semitones: f32) {
        self.bank.tune(key, semitones);
    }
    fn bend(&mut self, semitones: f32) {
        self.bank.bend(semitones);
    }
    fn sounds(&self) -> bool {
        self.bank.sounds()
    }
    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song) {
        self.bank.process(left, right, song);
        let c = &self.bank.c;
        let drive = ratio(c.drive, 1.0, 120.0);
        for (l, r) in left.iter_mut().zip(right) {
            for (k, x) in [l, r].into_iter().enumerate() {
                let mut y = *x;
                for (f, mode) in
                    self.tone[k]
                        .iter_mut()
                        .zip([Mode::LowShelf, Mode::Peak, Mode::HighShelf])
                {
                    y = f.next(y, mode);
                }
                if c.drive > 0.0 {
                    y = soft(y * drive) / drive.powf(0.45);
                    y = self.cab[k].next(y, Mode::Low);
                }
                *x = y * c.level;
            }
        }
    }
}

struct StringVoice {
    lines: [Line; 2],
    last: [f32; 2],
    dc: [(f32, f32); 2],
    noise: Noise,
    /// The frames played, and the frames the touch lasts.
    age: usize,
    low: f32,
    velocity: f32,
    held: bool,
    quiet: f32,
}

impl Voice<StringSet> for StringVoice {
    fn new(rate: f32) -> Self {
        // Down to 16 Hz.
        let line = Line::new((rate / 16.0) as usize + 8);
        Self {
            lines: [line.clone(), line],
            last: [0.0; 2],
            dc: Default::default(),
            noise: Noise::default(),
            age: 0,
            low: 0.0,
            velocity: 0.0,
            held: false,
            quiet: 0.0,
        }
    }

    fn start(&mut self, _: &StringSet, _: u8, velocity: f32) {
        self.lines.iter_mut().for_each(Line::clear);
        (self.last, self.dc) = Default::default();
        (self.age, self.low, self.velocity) = (0, 0.0, velocity);
        (self.held, self.quiet) = (true, 1.0);
    }

    fn stop(&mut self, _: &StringSet) {
        self.held = false;
    }

    fn play(&mut self, c: &StringSet, pitch: f32, left: &mut [f32], right: &mut [f32]) -> bool {
        let ring = if self.held {
            c.decay
        } else {
            c.decay.min(c.release)
        };
        // How bright the string stays, and the frames its filter holds the sound back.
        let bright = 0.35 + 0.64 * c.color;
        let periods = [0.0, c.detune].map(|d| c.rate / hz(pitch + d));
        let keeps = periods.map(|p| 0.001f32.powf(p / (ring * c.rate)));
        let lag = (1.0 - bright) / bright;
        let edge =
            [0.25, 0.6, 0.12, 0.35][c.touch.clamp(0, 3) as usize] * (0.5 + 0.5 * self.velocity);
        for (l, r) in left.iter_mut().zip(right) {
            let first = periods[0];
            // A burst of noise as long as the string, less where it is touched.
            let burst = if c.touch == 3 {
                let on = if self.held { 1.0 } else { 0.0 };
                0.08 * on * self.noise.next()
            } else if (self.age as f32) < first {
                self.noise.next()
            } else {
                0.0
            };
            self.low += (burst - self.low) * edge;
            let input = self.low * self.velocity;
            let mut out = [0.0; 2];
            for k in 0..2 {
                let line = &mut self.lines[k];
                // One frame goes by between a push and the next read.
                let back = line.read((periods[k] - 1.0 - lag).max(1.0));
                self.last[k] += (back - self.last[k]) * bright;
                line.push(input + self.last[k] * keeps[k]);
                let y = back - line.read(periods[k] * (1.0 + c.position) - 1.0);
                let (x, z) = &mut self.dc[k];
                *z = y - *x + 0.998 * *z;
                *x = y;
                out[k] = *z;
            }
            self.age += 1;
            let main = out[0];
            let other = out[1] * c.second;
            *l += main + 0.4 * other;
            *r += 0.6 * main + 0.4 * main * (1.0 - c.second) + other;
            self.quiet += ((main.abs() + other.abs()) - self.quiet) * 0.0005;
        }
        self.quiet > 1e-5 || self.age < (0.2 * c.rate) as usize
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Additive

/// The partials of a voice.
const PARTIALS: usize = 48;

crate::stock! {
    additive, "WL Additive", "ADDITIVE", "org.wlstudio.additive",
    "WL Studio: additive synthesizer, every partial its own sine",
    instrument: true, columns: 5, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("timbre", "Saw to square", "TIMBRE", PCT, 0, Unit::Percent),
        param("bright", "Brightness", "BRIGHT", PCT, 65, Unit::Percent),
        param("every", "Partials taken out", "COMB", (0, 7), 0, Unit::Names(
            &["None", "Every 2nd", "Every 3rd", "Every 4th", "Every 5th", "Every 6th", "Every 7th", "Every 8th"])),
        param("stretch", "Partials stretched", "STRETCH", PCT, 0, Unit::Percent),
        param("cutoff", "Cutoff", "CUTOFF", PCT, 80, Unit::Hz(60.0, 18_000.0)),
        param("slope", "Filter's slope", "SLOPE", PCT, 50, Unit::Percent),
        param("env", "Envelope on the cutoff", "FILTER ENV", TWO, 20, Unit::Int("%")),
        param("env_decay", "Cutoff envelope's decay", "FILTER DEC", PCT, 55, FALL),
        param("pluck", "High partials die first", "PLUCK", PCT, 0, Unit::Percent),
        param("phaser", "Phaser", "PHASER", PCT, 0, Unit::Percent),
        param("speed", "Phaser's speed", "PH. SPEED", PCT, 30, Unit::Hz(0.02, 8.0)),
        param("unison", "Unison", "UNISON", PCT, 25, Unit::Percent),
        param("attack", "Attack", "ATTACK", PCT, 5, ATTACK),
        param("decay", "Decay", "DECAY", PCT, 60, FALL),
        param("sustain", "Sustain", "SUSTAIN", PCT, 80, Unit::Percent),
        param("release", "Release", "RELEASE", PCT, 40, FALL),
        param("vibrato", "Vibrato", "VIBRATO", PCT, 0, Unit::Percent),
        param("chorus", "Chorus", "CHORUS", PCT, 20, Unit::Percent),
        param("level", "Level", "LEVEL", LEVEL, 0, TENTH),
    ],
    engine: |rate| Box::new(Bank::<_, AdditiveVoice>::new(
        rate, &SPEC.start(), Additive::new, |c| (c.level, c.chorus))),
}

struct Additive {
    rate: f32,
    /// Each partial's level before the filter.
    levels: [f32; PARTIALS],
    stretch: f32,
    cutoff: f32,
    slope: f32,
    env: f32,
    env_times: Times,
    pluck: f32,
    phaser: f32,
    speed: f32,
    unison: f32,
    times: Times,
    vibrato: f32,
    chorus: f32,
    level: f32,
}

impl Additive {
    fn new(v: &[i32], rate: f32) -> Self {
        let roll = 2.6 - 2.0 * pct(v[1]);
        let decay = seconds(v[7], 5.0, 10_000.0);
        Self {
            rate,
            levels: std::array::from_fn(|k| {
                let n = k as i32 + 1;
                let out = v[2] > 0 && n % (v[2] + 1) == 0;
                let even = if n % 2 == 0 { 1.0 - pct(v[0]) } else { 1.0 };
                if out {
                    0.0
                } else {
                    even * (n as f32).powf(-roll)
                }
            }),
            stretch: 0.0008 * pct(v[3]).powi(2),
            cutoff: pct(v[4]),
            slope: 1.0 + 7.0 * pct(v[5]),
            env: pct(v[6]),
            env_times: Times {
                attack: 0.001,
                decay,
                sustain: 0.0,
                release: decay,
            },
            pluck: 3.0 * pct(v[8]).powi(2),
            phaser: pct(v[9]),
            speed: ratio(pct(v[10]), 0.02, 8.0),
            unison: pct(v[11]),
            times: Times {
                attack: seconds(v[12], 1.0, 5000.0),
                decay: seconds(v[13], 5.0, 10_000.0),
                sustain: pct(v[14]),
                release: seconds(v[15], 5.0, 10_000.0),
            },
            vibrato: 0.5 * pct(v[16]),
            chorus: pct(v[17]),
            level: 0.3 * db(v[18] as f32 / 10.0),
        }
    }
}

/// The frames a partial's level is held for.
const HOP: usize = 32;

struct AdditiveVoice {
    /// Each partial as a turning point, its two copies.
    turn: [[(f32, f32); PARTIALS]; 2],
    now: [f32; PARTIALS],
    time: f32,
    amp: Adsr,
    env: Adsr,
    velocity: f32,
}

impl Voice<Additive> for AdditiveVoice {
    fn new(_: f32) -> Self {
        Self {
            turn: [[(0.0, 1.0); PARTIALS]; 2],
            now: [0.0; PARTIALS],
            time: 0.0,
            amp: Adsr::default(),
            env: Adsr::default(),
            velocity: 0.0,
        }
    }

    fn start(&mut self, _: &Additive, _: u8, velocity: f32) {
        self.turn = [[(0.0, 1.0); PARTIALS]; 2];
        self.now = [0.0; PARTIALS];
        (self.time, self.velocity, self.env.level) = (0.0, velocity, 0.0);
        self.amp.on();
        self.env.on();
    }

    fn stop(&mut self, _: &Additive) {
        self.amp.off();
        self.env.off();
    }

    fn play(&mut self, c: &Additive, pitch: f32, left: &mut [f32], right: &mut [f32]) -> bool {
        for (left, right) in left.chunks_mut(HOP).zip(right.chunks_mut(HOP)) {
            let frames = left.len() as f32;
            self.time += frames / c.rate;
            let wave = (TAU * 5.5 * self.time).sin() * (3.0 * self.time).min(1.0);
            let base = hz(pitch + c.vibrato * wave);
            let at = c.cutoff + 0.6 * c.env * self.env.level;
            let cutoff = ratio(at, 60.0, 18_000.0);
            let (mut l, mut r) = ([0.0; HOP], [0.0; HOP]);
            let copies = if c.unison > 0.0 { 2 } else { 1 };
            for k in 0..PARTIALS {
                let n = (k + 1) as f32;
                let freq = base * n * (1.0 + c.stretch * n * n);
                if freq > 0.45 * c.rate {
                    break;
                }
                let mut to = c.levels[k] * (-c.pluck * n * self.time).exp();
                if freq > cutoff {
                    to *= (cutoff / freq).powf(c.slope);
                }
                if c.phaser > 0.0 {
                    let phase = freq.log2() * 1.5 - c.speed * self.time;
                    to *= 1.0 - c.phaser * (0.5 + 0.5 * (TAU * phase).sin());
                }
                let from = std::mem::replace(&mut self.now[k], to);
                if from + to < 2e-5 {
                    continue;
                }
                let step = (to - from) / frames;
                for (copy, turn) in self.turn.iter_mut().enumerate().take(copies) {
                    let off = 0.12 * c.unison * if copy == 0 { -1.0 } else { 1.0 };
                    let off = if copies == 1 { 0.0 } else { off };
                    let (ds, dc) = (TAU * freq * semitones(off) / c.rate).sin_cos();
                    let (mut s, mut co) = turn[k];
                    let (a, b) = if copy == 0 { (1.0, 0.45) } else { (0.45, 1.0) };
                    let (a, b) = if copies == 1 {
                        (1.0, 1.0)
                    } else {
                        (0.7 * a, 0.7 * b)
                    };
                    let mut level = from;
                    for i in 0..left.len() {
                        level += step;
                        let x = s * level;
                        l[i] += x * a;
                        r[i] += x * b;
                        (s, co) = (s * dc + co * ds, co * dc - s * ds);
                    }
                    // The point stays on its circle.
                    let size = 1.5 - 0.5 * (s * s + co * co);
                    turn[k] = (s * size, co * size);
                }
            }
            for (i, (left, right)) in left.iter_mut().zip(right).enumerate() {
                self.env.next(&c.env_times, c.rate);
                let amp = self.amp.next(&c.times, c.rate) * self.velocity;
                *left += l[i] * amp;
                *right += r[i] * amp;
            }
        }
        !self.amp.done()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Drum Synth

const CENTS: Unit = Unit::Hz(20.0, 4000.0);

crate::stock! {
    drum_synth, "WL Drum Synth", "DRUM SYNTH", "org.wlstudio.drum-synth",
    "WL Studio: drums from a falling tone, noise and a click",
    instrument: true, columns: 4, top: 0.0,
    version: Some(1), fields: &[], tail: &[], blank: None, display: None,
    table: [
        param("high", "Pitch at the start", "START", PCT, 50, CENTS),
        param("low", "Pitch at the end", "END", PCT, 17, CENTS),
        param("sweep", "Time of the fall", "SWEEP", PCT, 35, Unit::Ms(2.0, 1000.0)),
        param("decay", "Decay", "DECAY", PCT, 60, Unit::Ms(20.0, 4000.0)),
        param("shape", "Tone's shape", "SHAPE", (0, 3), 0, Unit::Names(&["Sine", "Triangle", "Saw", "Square"])),
        param("tone", "Tone's level", "TONE", PCT, 100, Unit::Percent),
        param("click", "Click", "CLICK", PCT, 25, Unit::Percent),
        param("noise", "Noise's level", "NOISE", PCT, 0, Unit::Percent),
        param("color", "Noise's pitch", "NOISE FREQ", PCT, 60, Unit::Hz(200.0, 14_000.0)),
        param("focus", "Noise's focus", "FOCUS", PCT, 30, Unit::Percent),
        param("noise_decay", "Noise's decay", "NOISE DEC", PCT, 45, Unit::Ms(5.0, 3000.0)),
        param("drive", "Drive", "DRIVE", PCT, 10, Unit::Percent),
        param("follow", "Follows the keys", "KEYS", PCT, 100, Unit::Percent),
        param("level", "Level", "LEVEL", LEVEL, 0, TENTH),
    ],
    engine: |rate| Box::new(Bank::<_, DrumVoice>::new(rate, &SPEC.start(), Drum::new, |c| (c.level, 0.0))),
}

struct Drum {
    rate: f32,
    high: f32,
    low: f32,
    sweep: f32,
    decay: f32,
    shape: i32,
    tone: f32,
    click: f32,
    noise: f32,
    color: f32,
    focus: f32,
    noise_decay: f32,
    drive: f32,
    follow: f32,
    level: f32,
}

impl Drum {
    fn new(v: &[i32], rate: f32) -> Self {
        // The part left after a frame of a fall of so many ms.
        let fall = |v: i32, lo: f32, hi: f32| (-5.0 / (seconds(v, lo, hi) * rate)).exp();
        Self {
            rate,
            high: ratio(pct(v[0]), 20.0, 4000.0),
            low: ratio(pct(v[1]), 20.0, 4000.0),
            sweep: fall(v[2], 2.0, 1000.0),
            decay: fall(v[3], 20.0, 4000.0),
            shape: v[4],
            tone: pct(v[5]),
            click: pct(v[6]),
            noise: pct(v[7]),
            color: ratio(pct(v[8]), 200.0, 14_000.0),
            focus: 0.95 * pct(v[9]),
            noise_decay: fall(v[10], 5.0, 3000.0),
            drive: ratio(pct(v[11]), 1.0, 30.0),
            follow: pct(v[12]),
            level: 0.8 * db(v[13] as f32 / 10.0),
        }
    }
}

struct DrumVoice {
    phase: f32,
    fall: f32,
    amp: f32,
    hiss: f32,
    click: f32,
    velocity: f32,
    noise: Noise,
    filter: Svf,
    held: bool,
}

impl Voice<Drum> for DrumVoice {
    fn new(_: f32) -> Self {
        Self {
            phase: 0.0,
            fall: 0.0,
            amp: 0.0,
            hiss: 0.0,
            click: 0.0,
            velocity: 0.0,
            noise: Noise::default(),
            filter: Svf::default(),
            held: false,
        }
    }

    fn start(&mut self, c: &Drum, _: u8, velocity: f32) {
        // The click is the wave starting off its zero.
        (self.phase, self.fall, self.amp, self.hiss) = (0.25 * c.click, 1.0, 1.0, 1.0);
        (self.click, self.velocity, self.held) = (c.click, velocity, true);
        self.filter.clear();
    }

    fn stop(&mut self, _: &Drum) {
        // A drum rings out.
        self.held = false;
    }

    fn play(&mut self, c: &Drum, pitch: f32, left: &mut [f32], right: &mut [f32]) -> bool {
        let keys = semitones((pitch - 60.0) * c.follow);
        self.filter.set(c.color, c.focus, 0.0, c.rate);
        let norm = 1.0 / soft(c.drive);
        let quick = (-1.0 / (0.0015 * c.rate)).exp();
        for (l, r) in left.iter_mut().zip(right) {
            let freq = (c.low + (c.high - c.low) * self.fall) * keys;
            let step = (freq / c.rate).min(0.45);
            let tone = wave(c.shape, self.phase, step, 0.5) * self.amp * c.tone;
            let noise = self.noise.next();
            let hiss = 2.0 * self.filter.next(noise, Mode::Band) * self.hiss * c.noise;
            let click = noise * self.click * 0.5;
            self.phase = (self.phase + step).fract();
            self.fall *= c.sweep;
            self.amp *= c.decay;
            self.hiss *= c.noise_decay;
            self.click *= quick;
            let y = soft((tone + hiss + click) * c.drive) * norm * self.velocity;
            *l += y;
            *r += y;
        }
        self.amp.max(self.hiss) > 1e-4
    }
}
