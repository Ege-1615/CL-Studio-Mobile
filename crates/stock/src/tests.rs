use crate::plugin::{Engine, Song, StockKind};
use crate::{fx, more, pattern, synth};

const RATE: f32 = 48_000.0;

fn sine(freq: f32, frames: usize) -> Vec<f32> {
    let step = std::f32::consts::TAU * freq / RATE;
    (0..frames).map(|i| 0.5 * (i as f32 * step).sin()).collect()
}

fn song(beat: Option<f64>) -> Song {
    Song { tempo: 120.0, beat }
}

/// `engine` over `input` in blocks of 480, the song playing from beat 0.
fn run(engine: &mut dyn Engine, input: &[f32], playing: bool) -> Vec<f32> {
    let mut out = Vec::new();
    for (k, block) in input.chunks(480).enumerate() {
        let (mut l, mut r) = (block.to_vec(), block.to_vec());
        let beat = playing.then_some(k as f64 * 480.0 / f64::from(RATE) * 2.0);
        engine.process(&mut l, &mut r, song(beat));
        assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 8.0));
        out.extend(l);
    }
    out
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt()
}

/// How much of `freq` is in `x`: its amplitude.
fn tone(x: &[f32], freq: f32) -> f32 {
    let step = std::f64::consts::TAU * f64::from(freq) / f64::from(RATE);
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let (a, b) = (step * i as f64).sin_cos();
        (s, c) = (s + f64::from(x) * a, c + f64::from(x) * b);
    }
    (2.0 * (s * s + c * c).sqrt() / x.len() as f64) as f32
}

fn with<K: StockKind>(values: &[(&str, i32)]) -> Box<dyn Engine> {
    let mut v = K::SPEC.start();
    for (id, value) in values {
        v[K::SPEC.index(id).unwrap()] = *value;
    }
    let mut engine = K::engine(RATE);
    engine.state(&lemon_small_fx::params::default_state(K::SPEC));
    engine.set(&v);
    engine
}

macro_rules! each {
    ($f:ident: $($kind:ty),+ $(,)?) => { $($f::<$kind>();)+ };
}

macro_rules! effects {
    ($f:ident) => {
        each!($f: pattern::beat_bender::Kind, fx::red_drive::Kind, fx::shaper::Kind,
            fx::auto_pan::Kind, fx::deep_flanger::Kind, fx::crusher::Kind, fx::multi_filter::Kind,
            fx::frequency_shifter::Kind, fx::pitch_shifter::Kind, fx::band_splitter::Kind,
            fx::bass_lifter::Kind, fx::band_delay::Kind, fx::amp_rack::Kind,
            fx::utility::Kind,
            more::ott::Kind, more::stage_fx::Kind, more::seven_bands::Kind, more::hyper_chorus::Kind,
            more::exciter::Kind, more::retrigger::Kind)
    };
}

macro_rules! instruments {
    ($f:ident) => {
        each!($f: synth::analog::Kind, synth::fm::Kind, synth::string::Kind, synth::additive::Kind,
            synth::drum_synth::Kind, more::acid_bass::Kind)
    };
}

/// Every setting at its ends, on loud sound: finite, not wild, and silent after silence where nothing feeds back.
#[test]
fn effects_stay_whole_at_any_setting() {
    fn check<K: StockKind>() {
        let input = sine(220.0, 4800);
        for (k, s) in K::SPEC.settings.iter().enumerate() {
            let mut choices = vec![s.range.0, s.range.1];
            if s.range.1 - s.range.0 < 12 {
                choices = (s.range.0..=s.range.1).collect();
            }
            for v in choices {
                let mut settings = K::SPEC.start();
                settings[k] = v;
                let mut engine = K::engine(RATE);
                engine.set(&settings);
                for (n, block) in input.chunks(480).enumerate() {
                    let (mut l, mut r) = (block.to_vec(), block.to_vec());
                    engine.process(&mut l, &mut r, song(Some(n as f64 * 0.02)));
                    let peak = l.iter().chain(&r).fold(0f32, |m, x| m.max(x.abs()));
                    assert!(
                        l.iter().chain(&r).all(|x| x.is_finite()) && peak < 20.0,
                        "{} {} = {v}: {peak}",
                        K::SPEC.name,
                        s.id
                    );
                }
            }
        }
    }
    effects!(check);
}

/// A note of every instrument: it sounds, in tune, and ends.
#[test]
fn instruments_play_and_end() {
    fn check<K: StockKind>() {
        let mut engine = with::<K>(&[]);
        engine.note_on(69, 0.8);
        let on = run(&mut *engine, &vec![0.0; 24_000], true);
        let level = rms(&on);
        assert!((0.02..0.7).contains(&level), "{}: {level}", K::SPEC.name);
        if K::SPEC.name != "WL Drum Synth" {
            let (at, off) = (tone(&on[2400..], 440.0), tone(&on[2400..], 466.2));
            assert!(
                at > 3.0 * off,
                "{}: {at} at 440, {off} beside it",
                K::SPEC.name
            );
        }
        engine.note_off(69);
        for _ in 0..2000 {
            run(&mut *engine, &[0.0; 480], true);
            if !engine.sounds() {
                return;
            }
        }
        panic!("{} never ends", K::SPEC.name);
    }
    instruments!(check);
}

/// What a key is tuned by moves the pitch.
#[test]
fn notes_slide() {
    fn check<K: StockKind>() {
        let mut engine = with::<K>(&[]);
        engine.note_on(57, 0.8);
        engine.tune(57, 7.0);
        let on = run(&mut *engine, &vec![0.0; 24_000], true);
        let (at, off) = (tone(&on[4800..], 329.6), tone(&on[4800..], 220.0));
        assert!(at > 3.0 * off, "{}: {at} {off}", K::SPEC.name);
    }
    each!(check: synth::analog::Kind, synth::fm::Kind, synth::string::Kind, synth::additive::Kind);
}

#[test]
fn a_frequency_moves_by_hertz_and_a_pitch_by_ratio() {
    let input = sine(1000.0, 48_000);
    let mut shift = with::<fx::frequency_shifter::Kind>(&[("shift", 2000)]);
    let out = run(&mut *shift, &input, true);
    let (up, down) = (tone(&out[4800..], 1200.0), tone(&out[4800..], 800.0));
    assert!(up > 0.4 && down < 0.02, "{up} {down}");
    let mut pitch = with::<fx::pitch_shifter::Kind>(&[("pitch", 1200)]);
    let out = run(&mut *pitch, &input, true);
    let near: f32 = (-40..=40)
        .map(|k| tone(&out[4800..], 2000.0 + k as f32))
        .fold(0.0, f32::max);
    assert!(near > 0.2, "{near}");
}

/// What does nothing leaves the sound as it was.
#[test]
fn neutral_effects_change_nothing() {
    fn check<K: StockKind>() {
        let input = sine(500.0, 9600);
        let out = run(&mut *with::<K>(&[]), &input, true);
        let off = input[4800..].iter().zip(&out[4800..]);
        let off = off.fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(off < 0.02, "{}: {off}", K::SPEC.name);
    }
    each!(check: pattern::beat_bender::Kind, fx::multi_filter::Kind, fx::frequency_shifter::Kind,
        fx::pitch_shifter::Kind, fx::utility::Kind);
    // Three bands add up to the whole.
    let input = sine(500.0, 9600);
    let out = run(&mut *with::<fx::band_splitter::Kind>(&[]), &input, true);
    assert!((rms(&out[4800..]) - rms(&input[4800..])).abs() < 0.02);
}

/// The bank's patterns over a counted sound: frame i of the song is heard where the pattern says.
#[test]
fn patterns_bend_time_and_volume() {
    // One frame counts up by a millionth; a beat is 24000 frames.
    let count: Vec<f32> = (0..96_000).map(|i| i as f32 * 1e-6).collect();
    let slot = |name: &str| {
        let unit = &pattern::beat_bender::TABLE[0].unit;
        unit.parse(name, (0, 71)).unwrap()
    };
    let play = |name: &str| {
        let mut b = with::<pattern::beat_bender::Kind>(&[("time_slot", slot(name))]);
        run(&mut *b, &count, true)
    };
    let at = |out: &[f32], beat: f64| f64::from(out[(beat * 24_000.0) as usize]) * 1e6 / 24_000.0;
    let half = play("Half speed, bar");
    for b in [0.5, 1.9, 3.7] {
        assert!(
            (at(&half, b) - b / 2.0).abs() < 0.01,
            "{b}: {}",
            at(&half, b)
        );
    }
    let back = play("Reverse, beat");
    assert!((at(&back, 2.25) - 1.75).abs() < 0.01, "{}", at(&back, 2.25));
    let again = play("Repeat 1/4 beat");
    assert!((at(&again, 2.6) - 2.1).abs() < 0.01, "{}", at(&again, 2.6));

    let gate = pattern::beat_bender::TABLE[1]
        .unit
        .parse("Gate 1 beat", (0, 71))
        .unwrap();
    let mut b = with::<pattern::beat_bender::Kind>(&[("volume_slot", gate), ("release", 0)]);
    let out = run(&mut *b, &vec![0.5; 96_000], true);
    assert!(out[24_000 + 6000] > 0.45 && out[24_000 + 18_000] < 0.01);

    // Without the song playing the sound goes straight through.
    let mut b = with::<pattern::beat_bender::Kind>(&[("time_slot", slot("Reverse, bar"))]);
    assert_eq!(run(&mut *b, &count, false)[50_000], count[50_000]);
}

/// A project's state: 72 slots, each a name, its settings and a curve; the slots chosen are the project's.
#[test]
fn a_projects_patterns_come_along() {
    let mut state = Vec::new();
    for v in [8, 2, 1, 256, 256, 10, 10, 0, 0, 65536] {
        state.extend_from_slice(&i32::to_le_bytes(v));
    }
    state.resize(49, 0);
    for k in 0..72 {
        state.push(3);
        state.extend(b"abc");
        state.extend([0; 14]);
        for v in [3, 3, 2] {
            state.extend_from_slice(&i32::to_le_bytes(v));
        }
        // Time slot 2 falls from 1 to 0.5 over the bar; volume slot 1 stays at 0.25; the others rest at 1.
        let (from, to) = match k {
            2 => (1.0, 0.5),
            37 => (0.25, 0.25),
            _ => (1.0, 1.0),
        };
        for (x, y) in [(0.0, from), (4.0, to)] {
            state.extend_from_slice(&f64::to_le_bytes(x));
            state.extend_from_slice(&f64::to_le_bytes(y));
            state.extend([0; 8]);
        }
        state.extend([255; 20]);
    }
    let tables = pattern::read(&state);
    assert_eq!(tables.len(), 72);
    assert!((tables[2][2048] - 0.75).abs() < 0.01, "{}", tables[2][2048]);
    assert!((tables[37][100] - 0.25).abs() < 0.001);
    assert!(pattern::from_project(&state).is_some());
    assert!(pattern::from_project(&state[..500]).is_none());

    let mut bender = pattern::beat_bender::Kind::engine(RATE);
    bender.state(&state);
    bender.set(&[38, 36, 256, 256, 0, 0, 0, 0]);
    let count: Vec<f32> = (0..96_000).map(|i| i as f32 * 1e-6).collect();
    let out = run(&mut *bender, &count, true);
    // Beat 2: y 0.75, two beats behind: the start of the song.
    let heard = out[48_000] * 4.0 / 0.024;
    assert!(heard.abs() < 0.05, "{heard}");
    bender.set(&[38, 37, 0, 256, 0, 0, 0, 0]);
    let out = run(&mut *bender, &vec![0.4; 9600], true);
    assert!((out[9000] - 0.1).abs() < 0.001, "{}", out[9000]);
}

/// The settings' texts give their values back.
#[test]
fn texts_read_back() {
    fn check<K: StockKind>() {
        let spec = K::SPEC;
        assert!(spec.settings.len() <= lemon_small_fx::MAX);
        for (k, s) in spec.settings.iter().enumerate() {
            for v in [s.range.0, s.start, s.range.1] {
                let text = (spec.text)(k, v);
                let read = (spec.parse)(k, &text)
                    .unwrap_or_else(|| panic!("{} {}: {text}", spec.name, s.id));
                assert_eq!((spec.text)(k, read), text, "{} {}", spec.name, s.id);
            }
        }
    }
    effects!(check);
    instruments!(check);
}

/// Quiet sound comes up, loud sound goes down against it, and Depth 0 leaves both.
#[test]
fn ott_brings_loud_and_quiet_together() {
    let level = |amp: f32, depth: i32| {
        let input: Vec<f32> = sine(1000.0, 96_000).iter().map(|x| x * 2.0 * amp).collect();
        let mut ott = with::<more::ott::Kind>(&[("depth", depth)]);
        20.0 * (rms(&run(&mut *ott, &input, true)[72_000..]) * 2f32.sqrt()).log10()
    };
    assert!((level(0.5, 0) + 6.0).abs() < 0.3, "{}", level(0.5, 0));
    let (loud, quiet) = (level(0.5, 1000), level(0.003, 1000));
    assert!(loud < -14.0 && quiet > -40.0, "{loud} {quiet}");
    // Silence stays silence.
    let mut ott = with::<more::ott::Kind>(&[("depth", 1000)]);
    assert!(rms(&run(&mut *ott, &vec![1e-7; 48_000], true)) < 1e-6);
}

/// The room of the stage effect stays under the sound at every X.
#[test]
fn a_stage_room_is_no_louder_than_the_sound() {
    for x in [0, 460, 1000] {
        let mut noise = crate::dsp::Noise::default();
        let input: Vec<f32> = (0..96_000).map(|_| 0.3 * noise.next()).collect();
        let mut room = with::<more::stage_fx::Kind>(&[("effect", 6), ("x", x), ("y", 1000)]);
        let out = run(&mut *room, &input, true);
        let more = 20.0 * (rms(&out[48_000..]) / rms(&input[48_000..])).log10();
        assert!((0.0..2.5).contains(&more), "X {x}: {more} dB");
    }
}

#[test]
fn a_retrigger_plays_the_piece_again() {
    // A beat is 24000 frames; the last four steps are the bar's last beat, in pieces of a step.
    let count: Vec<f32> = (0..96_000).map(|i| i as f32 * 1e-6).collect();
    let out = run(&mut *with::<more::retrigger::Kind>(&[]), &count, true);
    let near = |at: usize, from: usize| (out[at] - count[from]).abs() < 2e-5;
    assert!(near(40_000, 40_000) && near(75_000, 75_000));
    assert!(
        near(81_000, 75_000) && near(93_000, 75_000),
        "{} {}",
        out[81_000],
        out[93_000]
    );
}
