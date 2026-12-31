//! FL Studio's own plugins (WL Studio): what a channel or a mixer slot holding one becomes, with its settings. The
//! recreations among the WL Studio Plugins read FL's saved state itself; the others get ours with what of their
//! settings carries over, or ours switched off where a guess would change the sound for the worse. The layouts were read
//! off FL Studio 2026's own projects ("Render tests", the demo songs) and older projects' wrapped plugins.

use crate::params::{ParamSpec, module_spec};
use crate::song::plugin::PluginRef;
use honeydew_audio::lemon;
use lemon_small_fx::Spec;
use wl_stock::fx::{
    amp_rack, auto_pan, band_delay, band_splitter, bass_lifter, crusher, deep_flanger,
    frequency_shifter, multi_filter, pitch_shifter, red_drive, shaper, utility,
};
use wl_stock::more::{acid_bass, exciter, hyper_chorus, ott, seven_bands, stage_fx};
use wl_stock::pattern::beat_bender;
use wl_stock::synth::{additive, analog, drum_synth, fm, string};

/// What a mixer slot's plugin becomes.
#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    /// A WL Studio Plugin with FL's settings.
    Plugin(Box<PluginRef>),
    /// Module `.0` with these params (by index) over its defaults.
    Module(u16, Vec<(usize, f32)>),
    /// A WL Studio Plugin that stands in for it at settings of its own: ours is like it, but its settings are not read.
    Like(Box<PluginRef>),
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

/// One of WL Studio's own plugins ([`wl_stock`]) in `state`.
fn stock<K: wl_stock::StockKind>(state: Vec<u8>) -> Option<Box<PluginRef>> {
    builtin(K::CLAP_ID, state)
}

/// What a mixer slot with Effector becomes: its effect, X and Y, the LFO's way to each and the mix are floats 67 on of
/// its state. Many projects have one on every insert that does nothing (Lo-fi at X and Y 0): it is left out.
fn effector(state: &[u8]) -> Option<Slot> {
    let float = |k: usize| {
        let at = state.get(4 * k..4 * k + 4)?;
        let v = f32::from_le_bytes(at.try_into().ok()?);
        (0.0..=1.0).contains(&v).then_some(v)
    };
    let thousand = |k| Some((float(k)? * 1000.0).round() as i32);
    let around = |k| Some((float(k)? * 200.0).round() as i32 - 100);
    let effect = (float(67)? * 11.0).round() as i32;
    let (x, y) = (thousand(70)?, thousand(71)?);
    let moves = [around(74)?, around(75)?];
    if effect == 1 && moves == [0, 0] && x < 20 && y < 20 {
        return Some(Slot::Silent);
    }
    let state = stage_fx::state(&[
        ("effect", effect),
        ("x", x),
        ("y", y),
        ("x_mod", moves[0]),
        ("y_mod", moves[1]),
        ("wet", (float(77)? * 100.0).round() as i32),
    ]);
    Some(Slot::Plugin(stock::<stage_fx::Kind>(state)?))
}

/// The floats a third-party plugin's saved state holds, and whether they are its params 0 to 1: a VST3 one's state in FL's
/// frame, a VST2 one's params in FL's list of them.
fn floats(state: &[u8]) -> Option<(Vec<f32>, bool)> {
    let int = |b: &[u8], at: usize| {
        let word = b.get(at..at + 4)?;
        Some(u32::from_le_bytes(word.try_into().ok()?) as usize)
    };
    let read = |b: &[u8], n: usize| {
        let words = b.get(..n.checked_mul(4)?)?.as_chunks::<4>().0.iter();
        Some(words.map(|&w| f32::from_le_bytes(w)).collect::<Vec<f32>>())
    };
    if state.starts_with(&[0xF7, 0xFF, 0xFF, 0xFF, 5]) {
        return Some((read(state.get(25..)?, int(state, 21)?)?, true));
    }
    if !state.starts_with(&[1, 0, 0, 0]) {
        return None;
    }
    let part = state.get(92..)?.get(..int(state, 84)?)?;
    let values = match part.get(..4)? {
        // FabFilter's: a number, how many, and as many floats; an older one has the preset's name before them.
        b"FFBS" => read(part.get(12..)?, int(part, 8)?)?,
        b"FabF" => {
            let rest = part.get(12usize.checked_add(int(part, 8)?)?..)?;
            read(rest.get(8..)?, int(rest, 4)?)?
        }
        _ => read(part, part.len() / 4)?,
    };
    values
        .iter()
        .all(|v| v.is_finite())
        .then_some((values, false))
}

/// What stands in for a third-party effect that is not installed here, where its settings are read: the compressor OTT,
/// and FabFilter's equalizers and limiter. Others keep their place and let the sound pass.
pub fn theirs(plugin: &PluginRef) -> Option<Slot> {
    let name = plugin.name.trim().to_lowercase();
    let name = name.strip_prefix("fabfilter ").unwrap_or(&name);
    if !matches!(name, "ott" | "pro-q 4" | "pro-q 3" | "pro-l 2") {
        return None;
    }
    let (v, normal) = floats(&plugin.state)?;
    match name {
        "ott" if v.len() >= 19 && v.iter().all(|v| (0.0..=1.0).contains(v)) => {
            let at = |k: usize| (v[k] * 1000.0).round() as i32;
            let on = |k: usize| i32::from(v[k] < 0.5);
            if v.get(19).is_some_and(|&off| off >= 0.5) {
                return Some(Slot::Silent);
            }
            Some(Slot::Plugin(stock::<ott::Kind>(ott::state(&[
                ("depth", at(0)),
                ("time", at(1)),
                ("in_gain", at(2)),
                ("out_gain", at(3)),
                ("thresh_l", at(5)),
                ("thresh_m", at(6)),
                ("thresh_h", at(7)),
                ("gain_l", at(8)),
                ("gain_m", at(9)),
                ("gain_h", at(10)),
                ("up_l", on(11)),
                ("up_m", on(12)),
                ("up_h", on(13)),
                ("down_l", on(14)),
                ("down_m", on(15)),
                ("down_h", on(16)),
                ("upward", at(17)),
                ("downward", at(18)),
            ]))?))
        }
        "pro-q 4" if !normal && v.len() >= 24 * 23 => bands(v[..24 * 23].chunks(23)),
        "pro-q 3" if !normal && v.len() >= 24 * 13 => bands(v[..24 * 13].chunks(13)),
        // Its gain, and the level after it.
        "pro-l 2" if !normal && v.len() >= 19 && v[0] >= 0.0 => {
            use lemon::dynamics::{CEILING, GAIN, level};
            let out = f64::from(v[18]).clamp(-24.0, 0.0);
            let values = [(GAIN, f64::from(v[0]) + out, 7.0), (CEILING, out, 3.0)];
            let set = values.map(|(k, db, base)| {
                let off = |v: &i32| (20.0 * f64::from(level(*v, base)).log10() - db).abs();
                let best = (1..=2000).min_by(|a, b| off(a).total_cmp(&off(b)));
                (k + 1, best.unwrap_or(1000) as f32 / 2000.0)
            });
            Some(Slot::Module(lemon::LIMITER, set.to_vec()))
        }
        _ => None,
    }
}

/// Pro-Q's bands (used, on, the frequency as a power of 2, dB, Q 0 to 1, shape, slope) on Parametric EQ 2's seven: the
/// cuts first, then what moves most.
fn bands<'a>(bands: impl Iterator<Item = &'a [f32]>) -> Option<Slot> {
    let shape = |b: &[f32]| b[5] as i32;
    let leveled = |b: &[f32]| matches!(shape(b), 0 | 1 | 3);
    // Neither an all-pass nor a tilt has a like here.
    let mut used: Vec<&[f32]> = bands
        .filter(|b| b[0] >= 0.5 && b[1] >= 0.5 && (0..=6).contains(&shape(b)))
        .filter(|b| !leveled(b) || b[3].abs() > 0.05)
        .collect();
    let weight = |b: &[f32]| if leveled(b) { b[3].abs() } else { 100.0 };
    used.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    used.truncate(7);
    let mut fields = Vec::new();
    for k in 0..7 {
        let Some(b) = used.get(k) else {
            fields.push((22 + k, 0));
            continue;
        };
        let kind = [6, 5, 3, 7, 1, 4, 2][shape(b) as usize];
        let place = ((f64::from(b[2]).exp2() / 20.0).ln() / 1000f64.ln()).clamp(0.0, 1.0);
        let steep = match b[6] as i32 {
            _ if !matches!(kind, 1 | 3) => 0,
            ..=2 => 0,
            3 | 4 => -1,
            5 | 6 => -2,
            _ => -3,
        };
        fields.extend([
            (1 + k, (b[3].clamp(-18.0, 18.0) * 100.0) as i32),
            (8 + k, (place * 65_536.0) as i32),
            (22 + k, kind),
            (29 + k, steep),
        ]);
        if matches!(kind, 2 | 4 | 6) {
            let q = 0.025 * 1600f64.powf(f64::from(b[4].clamp(0.0, 1.0)));
            let octaves = 2.0 * (0.5 / q).asinh() / std::f64::consts::LN_2;
            let width = ((octaves - 0.1) / 4.9).clamp(0.0, 1.0);
            fields.push((15 + k, (width * 65_536.0) as i32));
        }
    }
    eq(fields)
}

/// The FL Studio plugins our built-in plugin or module called `name` stands in for: what a search for one of them by its
/// name finds.
pub fn stands_in_for(name: &str) -> &'static str {
    match name {
        "Trio" => "3x osc",
        "Citrus" => "sytrus",
        "Drum Sampler" => "fpc",
        "WL Library Player" => "kontakt nki directwave",
        "WL Slicer" => "fruity slicer slicex",
        "Press" => "maximus",
        "Pulp Filter" => "fruity love philter",
        "Transient Processor" => "transient processor transmitter",
        "Vocoder" => "fruity vocoder vocodex",
        "WL Chorus" => "fruity chorus hyper chorus vintage chorus",
        "WL Phaser" => "fruity phaser vintage phaser",
        "Fast Distortion" => "fruity fast dist",
        "WL Beat Bender" => "gross beat scratcher",
        "WL Red Drive" => "fruity blood overdrive",
        "WL Shaper" => "fruity waveshaper",
        "WL Auto Pan" => "fruity panomatic",
        "WL Deep Flanger" => "fruity flangus",
        "WL Crusher" => "fruity squeeze",
        "WL Multi Filter" => "fruity free filter fruity fast lp",
        "WL Pitch Shifter" => "pitcher",
        "WL Band Splitter" => "frequency splitter",
        "WL Bass Lifter" => "low lifter fruity bass boost",
        "WL Band Delay" => "multiband delay fruity delay bank",
        "WL Stage FX" => "effector",
        "WL OTT" => "ott multiband compressor",
        "WL Seven Band EQ" => "fruity 7 band eq equo",
        "WL Hyper Chorus" => "hyper chorus vintage chorus",
        "WL Exciter" => "emphasizer",
        "WL Retrigger" => "transporter",
        "WL Acid Bass" => "transistor bass",
        "WL Amp Rack" => "hardcore distructor",
        "WL Utility" => "fruity center fruity phase inverter fruity mute 2",
        "WL Analog" => "simsynth poizone sawer kepler exo autogun minisynth",
        "WL FM" => "fruity dx10 toxic biohazard",
        "WL String" => "plucked! boobass sakura fl slayer",
        "WL Additive" => "harmless harmor morphine ogun",
        "WL Drum Synth" => "fruit kick bassdrum drumaxx drumpad fruity drumsynth live",
        "DirectWave Sampler" | "DW Sampler" => "directwave",
        "SoundFont Player" => "sflt fruity soundfont player",
        _ => "",
    }
}

/// The param (our module's index) that param `p` of FL's effect `name` is, and what 0 and 1 of FL's are on it; `None`
/// where ours has none like it.
pub fn driven(name: &str, p: u16) -> Option<(usize, f64, f64)> {
    let lower = name.trim().to_lowercase();
    let name = lower.strip_prefix("fruity ").unwrap_or(&lower);
    let same = Some((usize::from(p) + 1, 0.0, 1.0));
    match name {
        // Their 36 slots are the last half of ours.
        "gross beat" if p < 2 => Some((usize::from(p) + 1, 36.0 / 71.0, 1.0)),
        "gross beat" if p < 8 => same,
        "balance"
        | "chorus"
        | "fast dist"
        | "filter"
        | "flanger"
        | "phaser"
        | "soft clipper"
        | "stereo enhancer"
        | "stereo shaper"
        | "transient processor"
        | "vocoder"
        | "parametric eq 2"
        | "parametric eq"
        | "delay 3"
        | "maximus"
        | "love philter"
        | "reeverb 2"
        | "limiter"
        | "blood overdrive"
        | "waveshaper"
        | "panomatic"
        | "flangus" => same,
        // Its frequency; and the pitch.
        "free filter" if p == 1 => same,
        "pitch shifter" if p == 0 => same,
        _ => None,
    }
}

/// [`driven`] for a third-party effect that [`theirs`] stands in for.
pub fn driven_theirs(name: &str, p: u16) -> Option<(usize, f64, f64)> {
    let p = usize::from(p);
    let at = match (name.trim().to_lowercase().as_str(), p) {
        ("ott", 0..=3) => p,
        ("ott", 5..=7) => p + 4,
        ("ott", 8..=10) => p - 2,
        ("ott", 17 | 18) => p - 13,
        _ => return None,
    };
    Some((at + 1, 0.0, 1.0))
}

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
        "gross beat" => {
            let read = wl_stock::pattern::from_project(state);
            Some(match read {
                Some(state) => Slot::Plugin(stock::<beat_bender::Kind>(state)?),
                None => Slot::Like(stock::<beat_bender::Kind>(beat_bender::state(&[]))?),
            })
        }
        "blood overdrive" => {
            let state = match (old.as_deref(), state.len()) {
                // The band, the color, the drive, its switch, the filter and the gain, each 0 to 1.
                (Some([a, b, c, d, e, f, ..]), _) => {
                    let v = |x: &f32| (x * 10_000.0).round() as i32;
                    red_drive::state(&[
                        ("pre_band", v(a)),
                        ("color", v(b)),
                        ("pre_amp", v(c)),
                        ("boost", i32::from(*d >= 0.5)),
                        ("post_filter", v(e)),
                        ("post_gain", v(f)),
                    ])
                }
                (None, 28..) => red_drive::state_from_fl(state),
                _ => return Some(Slot::Like(stock::<red_drive::Kind>(red_drive::state(&[]))?)),
            };
            Some(Slot::Plugin(stock::<red_drive::Kind>(state)?))
        }
        "waveshaper" if state.len() >= 60 => Some(Slot::Plugin(stock::<shaper::Kind>(
            shaper::state_from_fl(state),
        )?)),
        "waveshaper" => Some(Slot::Like(stock::<shaper::Kind>(shaper::state(&[]))?)),
        "panomatic" if state.len() >= 24 => Some(Slot::Plugin(stock::<auto_pan::Kind>(
            auto_pan::state_from_fl(state),
        )?)),
        "panomatic" => Some(Slot::Like(stock::<auto_pan::Kind>(auto_pan::state(&[(
            "amount", 0,
        )]))?)),
        "flangus" if state.len() >= 32 => Some(Slot::Plugin(stock::<deep_flanger::Kind>(
            deep_flanger::state_from_fl(state),
        )?)),
        "flangus" => Some(Slot::Like(stock::<deep_flanger::Kind>(
            deep_flanger::state(&[]),
        )?)),
        // Its settings unread, it is left out: a guess on every insert that has one spoils a song.
        "effector" => Some(effector(state).unwrap_or(Slot::Silent)),
        "7 band eq" => Some(Slot::Like(stock::<seven_bands::Kind>(seven_bands::state(
            &[],
        ))?)),
        "emphasizer" => Some(Slot::Like(stock::<exciter::Kind>(exciter::state(&[(
            "air", 0,
        )]))?)),
        "hyper chorus" => Some(Slot::Like(stock::<hyper_chorus::Kind>(
            hyper_chorus::state(&[]),
        )?)),
        // Its pitch in cents comes first.
        "pitch shifter" if state.len() >= 8 && int(state, 0) == 7 => {
            let pitch = [("pitch", int(state, 1))];
            Some(Slot::Plugin(stock::<pitch_shifter::Kind>(
                pitch_shifter::state(&pitch),
            )?))
        }
        // The others start where they change little or nothing.
        "pitch shifter" | "pitcher" => Some(Slot::Like(stock::<pitch_shifter::Kind>(
            pitch_shifter::state(&[]),
        )?)),
        "squeeze" => Some(Slot::Like(stock::<crusher::Kind>(crusher::state(&[(
            "bits", 160,
        )]))?)),
        "free filter" => Some(Slot::Like(stock::<multi_filter::Kind>(
            multi_filter::state(&[]),
        )?)),
        "frequency shifter" => Some(Slot::Like(stock::<frequency_shifter::Kind>(
            frequency_shifter::state(&[]),
        )?)),
        "frequency splitter" => Some(Slot::Like(stock::<band_splitter::Kind>(
            band_splitter::state(&[]),
        )?)),
        "low lifter" => Some(Slot::Like(stock::<bass_lifter::Kind>(bass_lifter::state(
            &[],
        ))?)),
        "delay bank" | "multiband delay" => Some(Slot::Like(stock::<band_delay::Kind>(
            band_delay::state(&[]),
        )?)),
        "hardcore" => Some(Slot::Like(stock::<amp_rack::Kind>(amp_rack::state(&[]))?)),
        "distructor" => Some(Slot::Like(stock::<amp_rack::Kind>(amp_rack::state(&[
            ("drive", 20),
            ("cabinet", 0),
            ("reverb", 0),
        ]))?)),
        "center" => Some(Slot::Plugin(stock::<utility::Kind>(utility::state(&[(
            "center", 1,
        )]))?)),
        "phase inverter" | "mute 2" => {
            Some(Slot::Like(stock::<utility::Kind>(utility::state(&[]))?))
        }
        "vintage chorus" => Some(Slot::Module(11, Vec::new())),
        "vintage phaser" => Some(Slot::Module(14, vec![(5, 0.5)])),
        "tuner" => Some(Slot::Module(24, Vec::new())),
        "send"
        | "scratcher"
        | "transporter"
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
        // The SoundFont it plays; the patch, by the channel's name.
        "sflt" => Generator::Font {
            path: stored_path(state, &["sf2", "sf3", "sfz"])?,
            bank: u16::MAX,
            patch: 0,
        },
        "fruity slicer 2" => Generator::Loop {
            path: stored_path(state, &AUDIO)?,
            wav: None,
        },
        _ => return None,
    })
}

/// The sample a channel of FL's Granulizer or Wave Traveller plays: ours plays it as a Sampler does.
pub fn sample(name: &str, state: &[u8]) -> Option<String> {
    let name = name.trim().to_lowercase();
    let plays = ["fruity granulizer", "wave traveller", "beepmap"].contains(&name.as_str());
    plays.then(|| stored_path(state, &AUDIO))?
}

/// The name of the preset a FLEX or FL Keys channel plays, which says how it sounds.
pub fn preset(name: &str, state: &[u8]) -> Option<String> {
    let at = match name.trim().to_lowercase().as_str() {
        "flex" => 16,
        "fl keys" => 4,
        _ => return None,
    };
    let text = state.get(at..)?.split(|&b| b == 0).next()?;
    let text = std::str::from_utf8(text).ok()?;
    let printable = text.chars().all(|c| !c.is_control());
    (printable && (2..64).contains(&text.len())).then(|| text.to_owned())
}

/// The sounds of WL Analog and WL Additive by a word of a channel's name: what a synthesizer whose settings are not
/// read plays there. Attack, decay, sustain, release, cutoff (0 to 100), its envelope, and the stack.
const VOICINGS: &[(&[&str], [i32; 7])] = &[
    (&["sub", "808"], [3, 60, 90, 30, 35, 0, 1]),
    (&["bass", "reese"], [3, 50, 75, 30, 50, 35, 2]),
    (
        &["pad", "atmo", "ambient", "strings", "string", "choir"],
        [70, 60, 90, 70, 60, 0, 5],
    ),
    (
        &["pluck", "arp", "pizz", "harp", "guitar"],
        [2, 42, 0, 40, 55, 55, 3],
    ),
    (
        &["bell", "bells", "keys", "key", "piano", "rhodes", "mallet"],
        [2, 68, 0, 50, 70, 25, 1],
    ),
    (&["brass", "horn", "stab"], [20, 45, 60, 35, 60, 40, 3]),
    (
        &["lead", "saw", "super", "hyper", "chord", "chords"],
        [3, 55, 85, 38, 85, 10, 5],
    ),
    (&["organ"], [5, 50, 100, 15, 75, 0, 1]),
];

/// WL Studio's instrument that stands in for FL's synthesizer `plugin` on a channel called `channel`, with what of its
/// `state` is read, and whether that is all there is to it.
pub fn synth(plugin: &str, channel: &str, state: &[u8]) -> Option<(Box<PluginRef>, bool)> {
    let lower = channel.to_lowercase();
    let words: Vec<&str> = (lower.split(|c: char| !c.is_alphanumeric())).collect();
    let voicing = VOICINGS
        .iter()
        .find(|(list, _)| words.iter().any(|w| list.contains(w)));
    let [attack, decay, sustain, release, cutoff, env, stack] =
        voicing.map_or([5, 55, 80, 40, 78, 15, 2], |v| v.1);
    let shape = [
        ("attack", attack),
        ("decay", decay),
        ("sustain", sustain),
        ("release", release),
        ("env", env),
    ];
    let on = |more: &[(&'static str, i32)]| [&shape[..], more].concat();
    Some(match plugin.trim().to_lowercase().as_str() {
        "simsynth" | "poizone" | "sawer" | "kepler" | "kepler exo" | "autogun" => {
            let state = analog::state(&on(&[("cutoff", 10 * cutoff), ("stack", stack)]));
            (stock::<analog::Kind>(state)?, false)
        }
        "harmless" | "harmor" | "morphine" | "ogun" => {
            let state = additive::state(&on(&[("cutoff", cutoff), ("unison", 0)]));
            (stock::<additive::Kind>(state)?, false)
        }
        // Fourteen settings of 0 to 65536 after the version, in the order of ours.
        "fruity dx10" if state.len() >= 60 => (stock::<fm::Kind>(fm::state_from_fl(state))?, true),
        "fruity dx10" | "toxic biohazard" => (stock::<fm::Kind>(fm::state(&[]))?, false),
        // Bass, middle and treble, each around 32767.
        "boobass" => {
            let gain = |k: usize| match state.len() {
                16.. => ((int(state, k) - 32_767) / 220).clamp(-150, 150),
                _ => 0,
            };
            let state = string::state(&[
                ("color", 30),
                ("decay", 55),
                ("position", 25),
                ("second", 0),
                ("bass", 40 + gain(1)),
                ("middle", gain(2)),
                ("treble", gain(3)),
            ]);
            (stock::<string::Kind>(state)?, false)
        }
        "plucked!" => (stock::<string::Kind>(string::state(&[]))?, false),
        "sakura" => {
            let state = string::state(&[("touch", 3), ("decay", 45), ("second", 50)]);
            (stock::<string::Kind>(state)?, false)
        }
        "fl slayer" => {
            let state = string::state(&[("touch", 1), ("color", 75), ("drive", 70), ("decay", 70)]);
            (stock::<string::Kind>(state)?, false)
        }
        "transistor bass" => (stock::<acid_bass::Kind>(acid_bass::state(&[]))?, false),
        "fruit kick" | "bassdrum" => (stock::<drum_synth::Kind>(drum_synth::state(&[]))?, false),
        "drumaxx" | "drumpad" | "fruity drumsynth live" => {
            let is = |list: &[&str]| words.iter().any(|w| list.contains(w));
            let hat = is(&[
                "hat", "hats", "hihat", "hh", "ride", "crash", "cymbal", "shaker",
            ]);
            let snare = is(&["snare", "clap", "snr", "rim"]);
            let state = drum_synth::state(match (hat, snare) {
                (true, _) => &[
                    ("tone", 0),
                    ("noise", 90),
                    ("color", 90),
                    ("noise_decay", 45),
                ],
                (_, true) => &[
                    ("low", 42),
                    ("decay", 35),
                    ("noise", 80),
                    ("noise_decay", 55),
                ],
                _ => &[],
            });
            (stock::<drum_synth::Kind>(state)?, false)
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
        // Ours stands in for each, with its settings where they are read.
        for (name, state, want, whole) in [
            ("Gross Beat", vec![], "WL Beat Bender", false),
            ("Fruity Blood Overdrive", vec![], "WL Red Drive", false),
            (
                "Fruity Blood Overdrive",
                ints(&[3, 4000, 5000, 2653, 0, 2500, 10_000, 0, 0]),
                "WL Red Drive",
                true,
            ),
            (
                "Fruity PanOMatic",
                ints(&[121, 188, 1, 0, 60, 46_040]),
                "WL Auto Pan",
                true,
            ),
            (
                "Fruity Flangus",
                ints(&[7, 428, 800, 11, 128, -128, 128, 128]),
                "WL Deep Flanger",
                true,
            ),
            (
                "Pitch Shifter",
                ints(&[7, 1200, 0]),
                "WL Pitch Shifter",
                true,
            ),
            ("Fruity Squeeze", vec![], "WL Crusher", false),
            ("Hardcore", vec![], "WL Amp Rack", false),
        ] {
            let (plugin, read) = match effect(name, &state, 120.0) {
                Some(Slot::Plugin(plugin)) => (plugin, true),
                Some(Slot::Like(plugin)) => (plugin, false),
                other => panic!("{name}: {other:?}"),
            };
            assert_eq!((plugin.name.as_str(), read), (want, whole), "{name}");
        }
        let mut floats = vec![0f32; 79];
        for (k, v) in [
            (67, 6.0 / 11.0),
            (70, 0.676),
            (71, 0.468),
            (74, 0.5),
            (75, 0.75),
            (77, 1.0),
        ] {
            floats[k] = v;
        }
        let state: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
        let want = stage_fx::state(&[
            ("effect", 6),
            ("x", 676),
            ("y", 468),
            ("y_mod", 50),
            ("wet", 100),
        ]);
        let Some(Slot::Plugin(plugin)) = effector(&state) else {
            panic!("a stage effect");
        };
        assert_eq!(plugin.state[..], want[..]);
        // One that does nothing is no effect, nor one that is not read.
        for (k, v) in [(67, 1.0 / 11.0), (70, 0.0), (71, 0.0), (75, 0.5)] {
            floats[k] = v;
        }
        let state: Vec<u8> = floats.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(effect("Effector", &state, 120.0), Some(Slot::Silent));
        assert_eq!(effect("Effector", &[], 120.0), Some(Slot::Silent));
        for plugin in [
            "SimSynth",
            "PoiZone",
            "Harmor",
            "Toxic Biohazard",
            "Sakura",
            "BassDrum",
        ] {
            assert!(
                synth(plugin, "Bass", &[]).is_some_and(|(_, whole)| !whole),
                "{plugin}"
            );
        }
        assert!(synth("Fruity DX10", "", &ints(&[1; 23])).unwrap().1);
        assert!(synth("Serum", "Bass", &[]).is_none());
        assert_eq!(effect("Wave Candy", &[], 120.0), Some(Slot::Silent));
        assert_eq!(effect("kHs Distortion", &[], 120.0), None);
        // OTT that is not installed, as a VST2 plugin's params and in a VST3 one's frame.
        let mut v = [0.5f32; 20];
        (v[0], v[17]) = (0.2, 0.0);
        v[11..17].fill(0.0);
        (v[4], v[19]) = (0.0, 0.0);
        let bytes: Vec<u8> = v.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut vst2 = vec![0xF7, 0xFF, 0xFF, 0xFF, 5];
        vst2.extend([0; 16]);
        vst2.extend(20u32.to_le_bytes());
        vst2.extend(&bytes);
        let mut vst3 = vec![1, 0, 0, 0];
        vst3.resize(84, 0);
        vst3.extend(80u64.to_le_bytes());
        vst3.extend(&bytes);
        let want = ott::state(&[("depth", 200), ("upward", 0)]);
        for state in [vst2, vst3] {
            let plugin = PluginRef {
                name: "OTT".into(),
                state: state.into(),
                ..PluginRef::default()
            };
            let Some(Slot::Plugin(ours)) = theirs(&plugin) else {
                panic!("a compressor");
            };
            assert_eq!((ours.name.as_str(), &ours.state[..]), ("WL OTT", &want[..]));
        }
        assert_eq!(driven_theirs("OTT", 17), Some((5, 0.0, 1.0)));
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
