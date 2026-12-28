//! FL Studio's own plugins (WL Studio): what a channel or a mixer slot holding one becomes, with its settings. The
//! recreations among the WL Studio Plugins read FL's saved state itself; the others get ours with what of their
//! settings carries over, or ours switched off where a guess would change the sound for the worse. The layouts were read
//! off FL Studio 2026's own projects ("Render tests", the demo songs) and older projects' wrapped plugins.

use crate::params::{ParamSpec, module_spec};
use crate::song::plugin::PluginRef;
use honeydew_audio::lemon;
use lemon_small_fx::Spec;

/// What a mixer slot's plugin becomes.
#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    /// A WL Studio Plugin with FL's settings.
    Plugin(Box<PluginRef>),
    /// Module `.0` with these params (by index) over its defaults.
    Module(u16, Vec<(usize, f32)>),
    /// Module `.0`, switched off: ours is like it, but its settings are not read.
    Off(u16),
    /// It makes no sound of its own (a meter, a notepad, a controller) or none that is missed.
    Silent,
}

/// What a channel's plugin becomes, once its files are found ([`crate::project_files`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Generator {
    /// A WL Studio Plugin with FL's settings and, in its state, the samples it opens.
    Plugin(Box<PluginRef>),
    /// Slicex: its loop's path and, where the project holds the loop itself, its WAV with the slices as cues.
    Loop { path: String, wav: Option<Vec<u8>> },
    /// DirectWave: its program as a `.dwp`.
    Program(Vec<u8>),
    /// The SoundFont Player: the SoundFont's path, and the patch.
    Font { path: String, bank: u16, patch: u16 },
}

fn builtin(id: &str, state: Vec<u8>) -> Option<Box<PluginRef>> {
    let found = crate::plugins::builtin::find("clap", id)?;
    Some(Box::new(PluginRef {
        format: "clap".into(),
        id: found.clap_id().into(),
        name: found.name.into(),
        vendor: found.desc.vendor.clone(),
        state: state.into(),
        ..PluginRef::default()
    }))
}

fn int(state: &[u8], k: usize) -> i32 {
    let at = state.get(4 * k..4 * k + 4);
    at.map_or(0, |b| i32::from_le_bytes(b.try_into().expect("4 bytes")))
}

/// The params (0…1) of one of FL's own effects as FL 12 and older saved them, through the VST wrapper: `f7ffffff`, the
/// version, a zero, a byte, then their number and as many floats.
fn wrapped(state: &[u8]) -> Option<Vec<f32>> {
    if !state.starts_with(&[0xF7, 0xFF, 0xFF, 0xFF]) {
        return None;
    }
    let n = u32::from_le_bytes(state.get(13..17)?.try_into().ok()?) as usize;
    let floats = state.get(17..17usize.checked_add(n.checked_mul(4)?)?)?;
    let floats = floats.as_chunks::<4>().0.iter();
    Some(
        floats
            .map(|&b| f32::from_le_bytes(b).clamp(0.0, 1.0))
            .collect(),
    )
}

/// The number a param shows as, in Hz, ms, dB or its own unit.
fn shown(text: &str) -> f64 {
    let text = text.trim();
    let end = (text.char_indices().skip(1))
        .find(|(_, c)| !c.is_ascii_digit() && *c != '.')
        .map_or(text.len(), |(i, _)| i);
    let number = text[..end].trim_start_matches('+').parse::<f64>();
    let rest = text[end..].trim();
    match number {
        Ok(n) if rest.starts_with("kHz") => n * 1000.0,
        Ok(n) if rest == "s" => n * 1000.0,
        Ok(n) => n,
        Err(_) if text.starts_with('-') => -1e9,
        Err(_) => 1e9,
    }
}

/// The value of param `spec` whose text is nearest to `want`.
fn knob(spec: &ParamSpec, want: f64) -> f32 {
    let off = |i: &u16| (shown(&spec.display_text(f32::from(*i) / 1000.0)) - want).abs();
    let best = (0..=1000u16).min_by(|a, b| off(a).total_cmp(&off(b)));
    f32::from(best.unwrap_or(0)) / 1000.0
}

/// Module `id` with each param of `values` at what it shows.
fn module(id: u16, values: &[(usize, f64)]) -> Slot {
    let params = module_spec(id).map_or(&[][..], |m| m.params);
    let set = |&(i, want): &(usize, f64)| Some((i, knob(params.get(i)?, want)));
    Slot::Module(id, values.iter().filter_map(set).collect())
}

/// A small effect's recreation: FL's own state as it is, or a wrapped one's params as the ints it would hold.
fn small(id: &str, spec: &Spec, state: &[u8]) -> Option<Slot> {
    let state = match wrapped(state) {
        // The last setting can be newer than the wrapped version.
        Some(values) if (0..=1).contains(&(spec.settings.len() as i64 - values.len() as i64)) => {
            let mut ints = lemon_small_fx::params::default_state(spec);
            for (k, (v, s)) in values.iter().zip(spec.settings).enumerate() {
                let (lo, hi) = s.range;
                let int = f64::from(lo) + f64::from(*v) * f64::from(hi - lo);
                lemon_small_fx::params::set_setting(spec, &mut ints, k, int.round() as i32);
            }
            ints
        }
        Some(_) => return None,
        None => state.to_vec(),
    };
    let state = lemon_small_fx::params::plugin_state_from_fl(spec, &state);
    Some(Slot::Plugin(builtin(id, state)?))
}

const EQ: &str = "org.openstudio.open-parametric-eq-2";

/// Parametric EQ 2's state with these stored fields over a new one's.
fn eq(fields: impl IntoIterator<Item = (usize, i32)>) -> Option<Slot> {
    let mut state = lemon_parametric_eq_2::params::default_state();
    for (k, v) in fields {
        lemon_parametric_eq_2::params::set_field(&mut state, k, v);
    }
    let state = lemon_parametric_eq_2::params::plugin_state_from_fl(&state);
    Some(Slot::Plugin(builtin(EQ, state)?))
}

/// The mixer effect `name` of FL's own, with its saved `state`, in a song at `bpm`; `None` for one that is not FL's, or
/// that nothing here is like.
pub fn effect(name: &str, state: &[u8], bpm: f64) -> Option<Slot> {
    use lemon_small_fx as fx;
    let lower = name.trim().to_lowercase();
    let name = lower.strip_prefix("fruity ").unwrap_or(&lower);
    let small = |id: &str, spec: &Spec| small(&format!("org.openstudio.lemon-{id}"), spec, state);
    let old = wrapped(state);
    let tenth = |k: usize| f64::from(int(state, k)) / 10.0;
    match name {
        "balance" => small("balance", fx::balance::SPEC),
        "chorus" => small("chorus", fx::chorus::SPEC).or(Some(Slot::Module(11, Vec::new()))),
        "fast dist" => small("fast-distortion", fx::fast_distortion::SPEC),
        "filter" => small("filter", fx::filter::SPEC),
        "flanger" => small("flanger", fx::flanger::SPEC).or(Some(Slot::Module(13, Vec::new()))),
        "phaser" => small("phaser", fx::phaser::SPEC).or(Some(Slot::Module(14, Vec::new()))),
        "soft clipper" => small("soft-clipper", fx::soft_clipper::SPEC),
        "stereo enhancer" => small("stereo-enhancer", fx::stereo_enhancer::SPEC),
        "stereo shaper" => small("stereo-shaper", fx::stereo_shaper::SPEC),
        "transient processor" => small("transient-processor", fx::transient_processor::SPEC),
        "vocoder" => small("vocoder", fx::vocoder::SPEC),
        "parametric eq 2" => {
            let state = lemon_parametric_eq_2::params::plugin_state_from_fl(state);
            Some(Slot::Plugin(builtin(EQ, state)?))
        }
        // 7 gains, 7 frequencies, 7 widths and 7 kinds, as Parametric EQ 2 keeps them after its version.
        "parametric eq" if state.len() >= 28 * 4 => eq((0..28).map(|k| (k + 1, int(state, k)))),
        // A low shelf: the amount is up to 12 dB.
        "bass boost" => {
            let amount = old.as_ref().and_then(|p| p.get(1)).copied().unwrap_or(0.5);
            eq([(1, (amount * 1200.0) as i32), (8, 13_024), (22, 5)])
        }
        "delay 3" => {
            let state = lemon_delay::params::plugin_state_from_fl(state);
            Some(Slot::Plugin(builtin("org.openstudio.lemon-delay", state)?))
        }
        // Volume, the dry sound's volume, feedback and the time in 48ths of a step.
        "delay 2" if state.len() >= 20 => {
            let (wet, dry) = (f64::from(int(state, 1)), f64::from(int(state, 2)));
            let step = 60_000.0 / bpm.max(10.0) / 4.0;
            let time = (f64::from(int(state, 4)) / 48.0 * step).clamp(1.0, 1000.0);
            let feedback = (f64::from(int(state, 3)) / 1.28).clamp(0.0, 95.0);
            let mix = 100.0 * wet / (wet + dry).max(1.0);
            Some(module(18, &[(1, time), (2, feedback), (4, mix)]))
        }
        "maximus" => {
            let state = press::plugin_state_from_fl(state);
            Some(Slot::Plugin(builtin("org.openstudio.press", state)?))
        }
        "love philter" => {
            let state = pulp_filter::plugin_state_from_fl(state);
            Some(Slot::Plugin(builtin("org.openstudio.pulp-filter", state)?))
        }
        "reeverb 2" => Some(Slot::Module(
            lemon::REVERB,
            all(lemon::reverb_from_fl(state)),
        )),
        "limiter" => Some(Slot::Module(
            lemon::LIMITER,
            all((!state.is_empty()).then(|| lemon::limiter_from_fl(state))),
        )),
        // Low cut, high cut, predelay, room, diffusion, colour, decay, damping, dry, wet.
        "reeverb" => {
            let p = old.filter(|p| p.len() >= 10);
            let values = p.map_or_else(Vec::new, |p| {
                vec![
                    (4, p[3]),
                    (5, p[4]),
                    (6, p[6]),
                    (11, p[8] * 0.8),
                    (13, p[9] * 0.8),
                ]
            });
            Some(Slot::Module(lemon::REVERB, values))
        }
        "luxeverb" | "convolver" | "reverb" => Some(Slot::Module(lemon::REVERB, Vec::new())),
        // Threshold, ratio, gain and attack in tenths, release in ms.
        "compressor" => {
            let [threshold, ratio, gain, attack, release] = match &old {
                Some(p) if p.len() >= 5 => {
                    let p = |i: usize| f64::from(p[i]);
                    [
                        (p(0) - 1.0) * 60.0,
                        1.0 + p(1) * 29.0,
                        (p(2) - 0.5) * 60.0,
                        p(3) * 400.0,
                        1.0 + p(4) * 3999.0,
                    ]
                }
                _ if state.len() >= 24 => [tenth(1), tenth(2), tenth(3), tenth(4), 10.0 * tenth(5)],
                _ => return Some(Slot::Off(8)),
            };
            // Ours gives 0 to 40 dB with its auto gain off; on, which adds what it takes to bring the loudest back up,
            // -20 to 20.
            let auto = -threshold.clamp(-40.0, 0.0) * (1.0 - 1.0 / ratio.clamp(1.0, 20.0));
            let (level, auto_gain) = match gain {
                ..0.0 => ((gain - auto + 20.0) / 40.0, 1.0),
                _ => (gain / 40.0, 0.0),
            };
            let values = [(1, threshold), (2, ratio), (3, attack), (4, release)];
            let Slot::Module(id, mut set) = module(8, &values) else {
                return None;
            };
            set.extend([(5, level.clamp(0.0, 1.0) as f32), (7, auto_gain)]);
            Some(Slot::Module(id, set))
        }
        "fast lp" => {
            let p = old.filter(|p| p.len() >= 2)?;
            Some(Slot::Module(9, vec![(1, p[0]), (2, p[1])]))
        }
        "soundgoodizer" => {
            let amount = f64::from(int(state, 2)) / 10.0;
            Some(module(1024, &[(1, amount * 0.6)]))
        }
        "spreader" => {
            let width = (f64::from(int(state, 1)) - 5000.0) / 5000.0;
            Some(module(44, &[(1, width.clamp(0.0, 1.0))]))
        }
        // Theirs at rest does what ours does at its defaults.
        "multiband compressor" => Some(Slot::Module(36, Vec::new())),
        "equo" => Some(Slot::Module(7, Vec::new())),
        "emphasis" | "emphasis limiter" => Some(Slot::Module(28, Vec::new())),
        "flangus" => Some(Slot::Module(13, vec![(10, 0.5)])),
        "hyper chorus" | "vintage chorus" => Some(Slot::Module(11, Vec::new())),
        "vintage phaser" => Some(Slot::Module(14, vec![(5, 0.5)])),
        "blood overdrive" | "distructor" | "hardcore" => Some(Slot::Off(6)),
        "waveshaper" => Some(Slot::Off(41)),
        "squeeze" => Some(Slot::Off(1020)),
        "free filter" => Some(Slot::Off(9)),
        "delay bank" | "multiband delay" => Some(Slot::Off(18)),
        "panomatic" => Some(Slot::Off(46)),
        "frequency shifter" => Some(Slot::Off(1023)),
        "pitcher" | "pitch shifter" => Some(Slot::Off(25)),
        "tuner" => Some(Slot::Module(24, Vec::new())),
        "send"
        | "center"
        | "phase inverter"
        | "mute 2"
        | "notebook"
        | "notebook 2"
        | "html notebook"
        | "big clock"
        | "db meter"
        | "spectroman"
        | "wave candy"
        | "lsd"
        | "x-y controller"
        | "x-y-z controller"
        | "keyboard controller"
        | "envelope controller"
        | "peak controller"
        | "formula controller"
        | "video player"
        | "video player 2"
        | "zgameeditor visualizer"
        | "control surface"
        | "edison"
        | "midi out"
        | "newtime"
        | "newtone"
        | "bpm meter"
        | "stem extraction" => Some(Slot::Silent),
        _ => None,
    }
}

/// Params `1..` of a state read whole; none for one that was not.
fn all(params: Option<Vec<f32>>) -> Vec<(usize, f32)> {
    params.into_iter().flatten().enumerate().collect()
}

/// The channel plugin `name` of FL's own, with its saved `state`; `None` for any other, whose closest sound plays.
pub fn generator(name: &str, state: &[u8]) -> Option<Generator> {
    let name = name.trim().to_lowercase();
    if state.is_empty() {
        return None;
    }
    Some(match name.as_str() {
        "sytrus" => {
            let state = citrus::plugin_state_from_fl(state);
            Generator::Plugin(builtin("org.openstudio.citrus", state)?)
        }
        "fpc" => {
            use lemon_drum_sampler::params::{plugin_state_from_fl, stored_paths};
            let paths = stored_paths(state);
            if paths.iter().all(String::is_empty) {
                return None;
            }
            let state = plugin_state_from_fl(state, &paths);
            Generator::Plugin(builtin("org.openstudio.lemon-drum-sampler", state)?)
        }
        "fruity slicer" => {
            let read = lemon_slicer::state::State::parse(state)?;
            if read.path().is_empty() {
                return None;
            }
            let state = lemon_slicer::params::plugin_state_from_fl(state);
            Generator::Plugin(builtin("org.openstudio.lemon-slicer", state)?)
        }
        "slicex" => {
            let (path, wav) = slicex(state)?;
            Generator::Loop { path, wav }
        }
        // The state is what a `.dwp` holds after its magic.
        "directwave" | "directwave player" => {
            let program = [b"DwPr", state].concat();
            honeydew_audio::dwp::read(&program).filter(|zones| !zones.is_empty())?;
            Generator::Program(program)
        }
        "fruity soundfont player" | "soundfont player" => {
            let path = stored_path(state, &["sf2", "sfz"])?;
            Generator::Font {
                path,
                bank: u16::try_from(int(state, 2)).unwrap_or(0),
                patch: u16::try_from(int(state, 1) - 1).unwrap_or(0),
            }
        }
        _ => return None,
    })
}

/// The files an audio path in a state may name.
const AUDIO: [&str; 9] = [
    "wav", "mp3", "ogg", "flac", "aif", "aiff", "wv", "rx2", "rex",
];

/// The first path of a file of one of these types in `state`: a byte with its length, then as many bytes; or UTF-16.
fn stored_path(state: &[u8], exts: &[&str]) -> Option<String> {
    let ends = |at: usize| {
        exts.iter().any(|ext| {
            let from = at.checked_sub(ext.len() + 1);
            from.is_some_and(|from| {
                state[from] == b'.' && state[from + 1..at].eq_ignore_ascii_case(ext.as_bytes())
            })
        })
    };
    let end = (5..=state.len()).filter(|&at| ends(at)).find_map(|at| {
        let start = (at.saturating_sub(255)..at).find(|&s| {
            s > 0 && usize::from(state[s - 1]) == at - s && !state[s..at].contains(&0)
        })?;
        Some((start, at))
    });
    let (start, at) = end?;
    let bytes = &state[start..at];
    Some(String::from_utf8(bytes.to_vec()).unwrap_or_else(|_| {
        // Windows' own characters in an older project.
        bytes.iter().map(|&b| char::from(b)).collect()
    }))
}

/// Slicex's first deck: the loop's path, and the loop itself, a whole WAV after its length, where the state holds one with
/// any sound.
fn slicex(state: &[u8]) -> Option<(String, Option<Vec<u8>>)> {
    let path = stored_path(state, &AUDIO);
    let riff = (state.windows(12)).position(|w| w.starts_with(b"RIFF") && w.ends_with(b"WAVE"));
    let wav = riff.and_then(|at| {
        let size = u32::from_le_bytes(state[at + 4..at + 8].try_into().ok()?) as usize;
        let wav = state.get(at..at.checked_add(size)?.checked_add(8)?)?;
        // An empty deck is a WAV of no frames.
        let frames = honeydew_audio::sample::decode(wav).map_or(0, |s| s.frames());
        (frames > 16).then(|| wav.to_vec())
    });
    match (path, wav) {
        (None, None) => None,
        (path, wav) => Some((path.unwrap_or_else(|| "Slicex loop.wav".into()), wav)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ints(v: &[i32]) -> Vec<u8> {
        v.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn paths_are_read_out_of_a_state_by_their_length() {
        let mut state = ints(&[5, 1, 0, 128, 128, 0, -1]);
        let path = r"C:\Fonts\Piyano ğ.sf2";
        state.push(path.len() as u8);
        state.extend(path.as_bytes());
        state.extend([255; 9]);
        let font = generator("Fruity Soundfont Player", &state);
        let want = Generator::Font {
            path: path.into(),
            bank: 0,
            patch: 0,
        };
        assert_eq!(font, Some(want));
        assert_eq!(
            generator("Fruity Soundfont Player", &ints(&[2, 1, 0])),
            None
        );
        assert_eq!(generator("Harmor", &state), None);
    }

    #[test]
    fn effects_keep_their_settings_and_unread_ones_are_off() {
        // Fruity Compressor: -11.1 dB, 2.6:1, 5.8 dB, 15 ms, 200 ms.
        let state = ints(&[3, -111, 26, 58, 150, 200, 0, 1, 0]);
        let Some(Slot::Module(8, set)) = effect("Fruity Compressor", &state, 120.0) else {
            panic!("a compressor");
        };
        let params = module_spec(8).unwrap().params;
        let text = |i: usize| {
            let v = set.iter().find(|(k, _)| *k == i).unwrap().1;
            shown(&params[i].display_text(v))
        };
        for (i, want, near) in [
            (1, -11.1, 0.1),
            (2, 2.6, 0.2),
            (3, 15.0, 0.5),
            (4, 200.0, 2.0),
        ] {
            assert!((text(i) - want).abs() <= near, "{i}: {}", text(i));
        }
        assert!(set.contains(&(5, (5.8f64 / 40.0) as f32)) && set.contains(&(7, 0.0)));
        assert_eq!(
            effect("Fruity Blood Overdrive", &[], 120.0),
            Some(Slot::Off(6))
        );
        assert_eq!(effect("Wave Candy", &[], 120.0), Some(Slot::Silent));
        assert_eq!(effect("kHs Distortion", &[], 120.0), None);
        // An older project's, through the wrapper.
        let mut old = vec![
            0xF7, 0xFF, 0xFF, 0xFF, 5, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0,
        ];
        old.extend([0.5f32, 0.8].iter().flat_map(|v| v.to_le_bytes()));
        old.extend([1, 0, 0, 0]);
        let Some(Slot::Plugin(plugin)) = effect("Fruity Balance", &old, 120.0) else {
            panic!("a balance");
        };
        let spec = lemon_small_fx::balance::SPEC;
        let fl = lemon_small_fx::params::fl_from_plugin_state(spec, &plugin.state).unwrap();
        let (lo, hi) = spec.settings[1].range;
        let want = (f64::from(lo) + 0.8 * f64::from(hi - lo)).round() as i32;
        assert_eq!(lemon_small_fx::params::setting(spec, &fl, 1), want);
    }
}
