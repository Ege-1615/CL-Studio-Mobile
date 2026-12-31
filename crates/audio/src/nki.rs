//! Kontakt instruments (`.nki`) for the library player (WL Studio): what maps their samples, read into SFZ regions
//! ([`crate::sfz`]), which the SoundFont Player plays. Kontakt 1 to 4.1 keep it as XML in a ZLIB block, 4.2 as binary
//! chunks, 5 and later the same chunks in a container; each also as one file with its samples in it.
//!
//! The formats are ConvertWithMoss's (LGPL-3.0, Jürgen Moßgraber: `format/ni`). What a library's maker encrypted
//! (instruments of Kontakt Player libraries) is refused, not opened, and an instrument's script is not run.
//! Input is hostile: every length is checked and nothing panics.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use crate::sfz::{FilterShape, LoopMode, SfzRegion, Trigger};

/// Why a file is no instrument we play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NkiError {
    /// No Kontakt instrument, or a broken one.
    Unknown,
    /// Its maker locked it to Kontakt.
    Protected,
    /// It has no samples of its own to play.
    Empty,
}

/// An instrument.
#[derive(Clone, Debug, Default)]
pub struct Nki {
    pub name: String,
    /// Each zone, its `sample` the path it stores, `/`-separated: from the instrument's folder, or a whole path of its
    /// maker's computer.
    pub regions: Vec<SfzRegion>,
    /// The samples the file itself holds, by their names in lower case: where in it.
    pub held: HashMap<String, Range<usize>>,
}

/// The largest block a hostile file may unpack to.
const MAX_UNPACKED: usize = 256 << 20;
/// The most zones read.
const MAX_ZONES: usize = 60_000;

/// The Kontakt instrument `bytes`.
pub fn parse(bytes: &[u8]) -> Result<Nki, NkiError> {
    let nki = match bytes.get(..4).ok_or(NkiError::Unknown)? {
        _ if bytes.get(12..16) == Some(b"hsin") => container(bytes)?,
        b"/\\ N" => single_file(bytes)?,
        [0x5E, 0xE5, 0x6E, 0xB3] | [0xB3, 0x6E, 0xE5, 0x5E] => {
            xml_instrument(&inflate(bytes).ok_or(NkiError::Unknown)?)?
        }
        [0x12, 0x90, 0xA8, 0x7F] => kontakt2(bytes, false)?,
        [0x7F, 0xA8, 0x90, 0x12] => kontakt2(bytes, true)?,
        _ => return Err(NkiError::Unknown),
    };
    match nki.regions.is_empty() {
        true => Err(NkiError::Empty),
        false => Ok(nki),
    }
}

// ---- What every format holds ----

#[derive(Clone, Debug)]
struct Group {
    /// Linear, and the tune a ratio.
    volume: f32,
    pan: f32,
    tune: f32,
    tracks: bool,
    release: bool,
    muted: bool,
    soloed: bool,
    /// Its turn in a round: the first, whether the round is random.
    turn: Option<(u32, bool)>,
    switch: Option<u8>,
    /// Attack, hold, decay (seconds), sustain (0…1), release.
    env: Option<[f32; 5]>,
    filter: Option<(FilterShape, u8, f32, f32)>,
    /// How much of the level the velocity sets, 0…1.
    velocity: f32,
    one_shot: bool,
    /// Its voices silence each other: the index of its voice group.
    alone: Option<u32>,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            volume: 1.0,
            pan: 0.0,
            tune: 1.0,
            tracks: true,
            release: false,
            muted: false,
            soloed: false,
            turn: None,
            switch: None,
            env: None,
            filter: None,
            velocity: 0.0,
            one_shot: false,
            alone: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Zone {
    group: usize,
    start: u64,
    /// Its last frame, where one is given.
    end: Option<i64>,
    vels: [i32; 2],
    keys: [i32; 2],
    /// Low, high velocity, then low, high key.
    fades: [i32; 4],
    root: i32,
    volume: f32,
    pan: f32,
    tune: f32,
    file: String,
    /// Mode, first frame, frames.
    looped: Option<(LoopMode, u64, u64)>,
}

#[derive(Clone, Debug)]
struct Program {
    name: String,
    volume: f32,
    pan: f32,
    tune: f32,
    transpose: i32,
    switch: Option<u8>,
    solo: bool,
    groups: BTreeMap<usize, Group>,
    zones: Vec<Zone>,
}

fn finite(v: f32, or: f32) -> f32 {
    if v.is_finite() { v } else { or }
}

fn cents(ratio: f32) -> f32 {
    match ratio.is_finite() && ratio > 0.0 {
        true => 1200.0 * ratio.log2(),
        false => 0.0,
    }
}

impl Program {
    fn regions(self) -> Vec<SfzRegion> {
        let soloed = self.solo && self.groups.values().any(|g| g.soloed);
        let turns = |random: bool| {
            let turns = self.groups.values().filter_map(|g| g.turn);
            turns.filter(|t| t.1 == random).map(|t| t.0 + 1).max()
        };
        let rounds = [turns(false).unwrap_or(1), turns(true).unwrap_or(1)];
        let switches: Vec<u8> = self.groups.values().filter_map(|g| g.switch).collect();
        let range = (switches.iter().min()).zip(switches.iter().max());
        // Where no switch is the one it starts on, the lowest: some group plays from the first note on.
        let start = self.switch.filter(|s| switches.contains(s));
        let start = start.or(range.map(|(low, _)| *low));
        let none = Group::default();
        let region = |z: &Zone| {
            let g = self.groups.get(&z.group).unwrap_or(&none);
            if (if soloed { !g.soloed } else { g.muted }) || z.file.is_empty() {
                return None;
            }
            let volume = finite(self.volume * g.volume * z.volume, 1.0);
            if volume <= 1e-6 {
                return None;
            }
            let [v0, v1] = z.vels.map(|v| v.clamp(0, 127) as u8);
            let env = g.env.unwrap_or([0.0, 0.0, 0.0, 1.0, 0.05]);
            let env = env.map(|v| finite(v, 0.0).clamp(0.0, 100.0));
            let mut r = SfzRegion {
                sample: z.file.clone(),
                keys: z.keys.map(|k| k.clamp(0, 127)),
                vels: [v0.max(1), v1.max(1)],
                pitch_keycenter: z.root.clamp(0, 127),
                pitch_keytrack: if g.tracks { 100.0 } else { 0.0 },
                transpose: self.transpose,
                tune: cents(self.tune) + cents(g.tune) + cents(z.tune),
                volume: (20.0 * volume.log10()).clamp(-96.0, 24.0),
                pan: finite(100.0 * (self.pan + g.pan + z.pan), 0.0).clamp(-100.0, 100.0),
                amp_veltrack: 100.0 * finite(g.velocity, 1.0).clamp(-1.0, 1.0),
                offset: z.start,
                end: z.end,
                loop_mode: Some(LoopMode::NoLoop),
                ampeg: [0.0, env[0], env[1], env[2], 100.0 * env[3].min(1.0), env[4]],
                ..SfzRegion::default()
            };
            let [low, high] = [z.fades[0], z.fades[1]].map(|f| f.clamp(0, 127) as u8);
            if low > 0 {
                r.xfin = [r.vels[0], r.vels[0].saturating_add(low).min(127)];
            }
            if high > 0 {
                r.xfout = [r.vels[1].saturating_sub(high), r.vels[1]];
            }
            match z.looped {
                Some((mode @ (LoopMode::Continuous | LoopMode::Sustain), at, len)) if len > 1 => {
                    r.loop_mode = Some(mode);
                    (r.loop_start, r.loop_end) = (Some(at), Some(at + len - 1));
                }
                Some((LoopMode::OneShot, ..)) => r.loop_mode = Some(LoopMode::OneShot),
                _ if g.one_shot => r.loop_mode = Some(LoopMode::OneShot),
                _ => {}
            }
            if g.release {
                r.trigger = Trigger::Release;
            }
            if let Some((turn, random)) = g.turn {
                let round = rounds[usize::from(random)];
                match random {
                    true => r.rand = [turn, turn + 1].map(|t| t as f32 / round as f32),
                    false => (r.seq_length, r.seq_position) = (round, turn + 1),
                }
            }
            if let (Some(key), Some((low, high))) = (g.switch, range) {
                r.sw_keys = [i32::from(*low), i32::from(*high)];
                r.sw_last = Some(key.into());
                r.sw_default = start.map(i32::from);
            }
            if let Some((shape, poles, hz, resonance)) = g.filter {
                r.fil_type = Some((shape, poles));
                r.cutoff = Some(hz);
                r.resonance = 24.0 * finite(resonance, 0.0).clamp(0.0, 1.0);
            }
            if let Some(alone) = g.alone {
                (r.group, r.off_by) = (i64::from(alone) + 1, Some(i64::from(alone) + 1));
            }
            Some(r)
        };
        self.zones
            .iter()
            .take(MAX_ZONES)
            .filter_map(region)
            .collect()
    }
}

/// The first of `programs` that has something to play.
fn first(programs: Vec<Program>) -> Nki {
    let read = programs.into_iter().map(|p| Nki {
        name: p.name.clone(),
        regions: p.regions(),
        ..Nki::default()
    });
    read.max_by_key(|n| !n.regions.is_empty() as u8)
        .unwrap_or_default()
}

/// A filter of Kontakt's by its name: its response, its poles and the frequency its knob at `value` has.
fn filter(name: &str, value: f32, resonance: f32) -> Option<(FilterShape, u8, f32, f32)> {
    const LOW: [f32; 11] = [
        43.6, 91.2, 179.3, 342.2, 642.9, 1200.0, 2200.0, 4000.0, 7200.0, 12_600.0, 21_800.0,
    ];
    const HIGH: [f32; 11] = [
        36.1, 75.5, 148.5, 283.4, 532.5, 990.3, 1800.0, 3300.0, 5900.0, 10_500.0, 18_100.0,
    ];
    let value = finite(value, 1.0).clamp(0.0, 1.0);
    if matches!(name, "pro52" | "ladder") {
        let hz = note_hz(20.0 + 100.0 * value);
        return Some((FilterShape::LowPass, 4, hz, resonance));
    }
    let (shape, rest) = match name.split_at_checked(2)? {
        ("lp", rest) => (FilterShape::LowPass, rest),
        ("hp", rest) => (FilterShape::HighPass, rest),
        ("bp", rest) => (FilterShape::BandPass, rest),
        ("br", rest) => (FilterShape::BandReject, rest),
        _ => return None,
    };
    let poles: u8 = rest.strip_suffix("pole")?.parse().ok()?;
    let points = if shape == FilterShape::LowPass {
        LOW
    } else {
        HIGH
    };
    let at = value * 10.0;
    let i = (at as usize).min(9);
    let hz = points[i] * (points[i + 1] / points[i]).powf(at - i as f32);
    Some((shape, poles.clamp(1, 6), hz, resonance))
}

fn note_hz(note: f32) -> f32 {
    440.0 * ((note - 69.0) / 12.0).exp2()
}

// ---- Kontakt 1 to 4.1: XML ----

/// The first ZLIB block of `bytes`, unpacked.
fn inflate(bytes: &[u8]) -> Option<String> {
    let start = |w: &[u8]| w[0] == 0x78 && matches!(w[1], 0x01 | 0x5E | 0x9C | 0xDA);
    // The header is some 200 bytes at most.
    let at: Vec<usize> = (4..bytes.len().min(400).saturating_sub(1))
        .filter(|&i| start(&bytes[i..i + 2]))
        .collect();
    at.into_iter().find_map(|i| inflate_at(bytes, i))
}

fn inflate_at(bytes: &[u8], at: usize) -> Option<String> {
    use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit as unpack;
    let out = match unpack(bytes.get(at..)?, MAX_UNPACKED) {
        Ok(out) => out,
        // What follows the block does not matter, nor does its checksum.
        Err(error) => error.output,
    };
    let text = String::from_utf8_lossy(&out).into_owned();
    text.contains('<').then_some(text)
}

struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<usize>,
}

/// An XML document's elements: enough of the format for what Kontakt writes.
struct Xml(Vec<Element>);

impl Xml {
    fn read(text: &str) -> Self {
        let root = |name: &str| Element {
            name: name.into(),
            attributes: Vec::new(),
            children: Vec::new(),
        };
        let mut all = vec![root("")];
        let mut open = vec![0usize];
        let mut rest = text;
        while let Some(at) = rest.find('<') {
            rest = &rest[at + 1..];
            if let Some(comment) = rest.strip_prefix("!--") {
                rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
                continue;
            }
            // To the tag's end, over the quoted values.
            let mut quote = None;
            let end = rest.char_indices().find(|&(_, c)| {
                match quote {
                    Some(q) if c == q => quote = None,
                    None if c == '"' || c == '\'' => quote = Some(c),
                    _ => {}
                }
                quote.is_none() && c == '>'
            });
            let Some((end, _)) = end else { break };
            let tag = &rest[..end];
            rest = &rest[end + 1..];
            if tag.starts_with(['?', '!']) {
                continue;
            }
            if tag.starts_with('/') {
                if open.len() > 1 {
                    open.pop();
                }
                continue;
            }
            let (tag, closed) = match tag.strip_suffix('/') {
                Some(tag) => (tag, true),
                None => (tag, false),
            };
            let split = tag.find(char::is_whitespace).unwrap_or(tag.len());
            let mut element = root(&tag[..split]);
            let mut values = tag[split..].trim_start();
            while let Some((name, after)) = values.split_once('=') {
                let after = after.trim_start();
                let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
                    break;
                };
                let Some((value, after)) = after[1..].split_once(quote) else {
                    break;
                };
                (element.attributes).push((name.trim().into(), unescape(value)));
                values = after.trim_start();
            }
            let index = all.len();
            let parent = *open.last().unwrap_or(&0);
            all[parent].children.push(index);
            all.push(element);
            if !closed {
                open.push(index);
            }
        }
        Self(all)
    }

    fn attribute(&self, of: usize, name: &str) -> Option<&str> {
        let mut all = self.0[of].attributes.iter();
        all.find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn children<'a>(&'a self, of: usize, name: &'a str) -> impl Iterator<Item = usize> + 'a {
        let children = self.0[of].children.iter().copied();
        children.filter(move |&c| self.0[c].name == name)
    }

    fn child(&self, of: usize, name: &str) -> Option<usize> {
        self.children(of, name).next()
    }

    /// Every element of a name in the document.
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = usize> + 'a {
        (0..self.0.len()).filter(move |&i| self.0[i].name == name)
    }

    /// The `<V name value>`s right in `of`.
    fn values(&self, of: usize) -> HashMap<&str, &str> {
        self.children(of, "V")
            .filter_map(|v| Some((self.attribute(v, "name")?, self.attribute(v, "value")?)))
            .collect()
    }

    /// Those of its `Parameters`, else its own.
    fn parameters(&self, of: usize) -> HashMap<&str, &str> {
        self.values(self.child(of, "Parameters").unwrap_or(of))
    }
}

fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.into();
    }
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let named = rest.split_once(';').and_then(|(name, after)| {
            let number = |digits: &str, radix| {
                (u32::from_str_radix(digits, radix).ok()).and_then(char::from_u32)
            };
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => match name.strip_prefix("#x") {
                    Some(hex) => number(hex, 16)?,
                    None => number(name.strip_prefix('#')?, 10)?,
                },
            };
            Some((c, after))
        });
        match named {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => out.push('&'),
        }
    }
    out + rest
}

fn number(values: &HashMap<&str, &str>, name: &str) -> Option<f32> {
    let v: f32 = values.get(name)?.trim().parse().ok()?;
    v.is_finite().then_some(v)
}

/// The instrument of Kontakt 1's (`NiSS_…`) or Kontakt 2's (`K2_…`) XML.
fn xml_instrument(text: &str) -> Result<Nki, NkiError> {
    let xml = Xml::read(text);
    let programs = ["K2", "NiSS"].map(|kind| {
        let name = format!("{kind}_Program");
        let found: Vec<usize> = xml.all(&name).collect();
        found.into_iter().map(move |p| (kind, p))
    });
    let programs: Vec<_> = programs.into_iter().flatten().collect();
    if programs.is_empty() {
        return Err(NkiError::Unknown);
    }
    let mut library = false;
    let read = programs
        .iter()
        .map(|&(kind, p)| xml_program(&xml, p, kind, &mut library));
    let nki = first(read.collect());
    // Its samples are in a container that only Kontakt opens.
    match library && nki.regions.is_empty() {
        true => Err(NkiError::Protected),
        false => Ok(nki),
    }
}

fn xml_program(xml: &Xml, at: usize, kind: &str, library: &mut bool) -> Program {
    let first = kind == "NiSS";
    let values = xml.parameters(at);
    let version = xml.attribute(at, "version").and_then(|v| v.parse().ok());
    // From Kontakt 3 on (version 0.8) an instrument's and a group's tune is an offset, 0 none; before it a ratio, as a
    // zone's is throughout. Kontakt 1's is a ratio too.
    let offset = !first && version.unwrap_or(0.0f32) >= 0.8;
    let ratio = |v: Option<f32>| match (v, offset) {
        (Some(v), true) => 1.0 + v,
        (Some(v), false) => v,
        (None, _) => 1.0,
    };
    let master = |name: &str| match (first, name) {
        (false, name) => number(&values, name),
        (true, "volume") => number(&values, "masterVolume"),
        (true, "tune") => number(&values, "masterTune"),
        (true, _) => number(&values, "masterPan"),
    };
    // Kontakt 1's pan is 0 to 1.
    let pan = |v: Option<f32>| match (v, first) {
        (Some(v), true) => 2.0 * v - 1.0,
        (Some(v), false) => v,
        (None, _) => 0.0,
    };
    let mut program = Program {
        name: xml.attribute(at, "name").unwrap_or_default().to_owned(),
        volume: master("volume").unwrap_or(1.0),
        pan: pan(master("pan")),
        tune: ratio(master("tune")),
        transpose: number(&values, "transpose")
            .unwrap_or(0.0)
            .clamp(-48.0, 48.0) as i32,
        switch: (number(&values, "defaultKeyKeySwitch"))
            .filter(|k| (0.0..128.0).contains(k))
            .map(|k| k as u8),
        solo: values.get("groupSolo").is_none_or(|v| *v == "yes"),
        groups: BTreeMap::new(),
        zones: Vec::new(),
    };
    // The voice groups of one voice.
    let alone: Vec<u32> = (xml.child(at, "Polyphony").into_iter())
        .flat_map(|p| xml.children(p, "VoiceGroup").collect::<Vec<_>>())
        .filter(|&v| number(&xml.values(v), "maxNumVoices") == Some(1.0))
        .filter_map(|v| xml.attribute(v, "index")?.parse().ok())
        .collect();
    let listed = |list: &str, name: String| -> Vec<usize> {
        (xml.child(at, list).into_iter())
            .flat_map(|l| xml.children(l, &name).collect::<Vec<_>>())
            .collect()
    };
    let index = |e: usize, name: &str| xml.attribute(e, name).and_then(|v| v.parse::<usize>().ok());
    for (n, e) in listed("Groups", format!("{kind}_Group"))
        .into_iter()
        .enumerate()
    {
        let values = xml.parameters(e);
        let yes = |name: &str| values.get(name).is_some_and(|v| *v == "yes");
        let mut group = Group {
            volume: number(&values, "volume").unwrap_or(1.0),
            pan: pan(number(&values, "pan")),
            tune: ratio(number(&values, "tune")),
            tracks: values.get("keyTracking").is_none_or(|v| *v == "yes"),
            release: yes("releaseTrigger"),
            muted: yes("muted"),
            soloed: yes("soloed"),
            ..Group::default()
        };
        group.alone = number(&values, "voiceGroup")
            .filter(|v| *v >= 0.0)
            .map(|v| v as u32)
            .filter(|v| *v > 0 && alone.contains(v));
        xml_modulators(xml, e, kind, &mut group);
        xml_filter(xml, e, kind, &mut group);
        for start in xml.child(e, "GroupStart").into_iter() {
            for criteria in xml.children(start, "StartCriteria") {
                let values = xml.values(criteria);
                let mode = values.get("mode").copied().unwrap_or_default();
                if mode.starts_with("cycle") {
                    let turn = number(&values, "cycleClass")
                        .unwrap_or(0.0)
                        .clamp(0.0, 255.0);
                    group.turn = Some((turn as u32, mode.contains("random")));
                } else if mode.contains("key") && group.switch.is_none() {
                    let low = ["keyMin", "lowKey", "keyLow"];
                    let key = low.iter().find_map(|name| number(&values, name));
                    let key = key.filter(|k| (0.0..128.0).contains(k));
                    group.switch = key.map(|k| k as u8);
                }
            }
        }
        program.groups.insert(index(e, "index").unwrap_or(n), group);
    }
    for e in listed("Zones", format!("{kind}_Zone"))
        .into_iter()
        .take(MAX_ZONES)
    {
        let values = xml.parameters(e);
        let int = |name: &str, or: i32| number(&values, name).map_or(or, |v| v as i32);
        let Some(sample) = xml.child(e, "Sample") else {
            continue;
        };
        let names = xml.values(sample);
        let stored = ["file_ex2", "file_ex", "file"]
            .iter()
            .find_map(|n| names.get(n));
        let Some(file) = stored.and_then(|s| decode_path(s, library)) else {
            continue;
        };
        let whole = |name: &str| values.get(name).and_then(|v| v.trim().parse::<i64>().ok());
        let mut zone = Zone {
            group: index(e, "groupIdx").unwrap_or(0),
            start: whole("sampleStart").unwrap_or(0).max(0) as u64,
            end: whole("sampleEnd").filter(|end| *end > 0).map(|end| end - 1),
            vels: [int("lowVelocity", 1), int("highVelocity", 127)],
            keys: [int("lowKey", 0), int("highKey", 127)],
            fades: ["fadeLowVelo", "fadeHighVelo", "fadeLowKey", "fadeHighKey"].map(|f| int(f, 0)),
            root: int("rootKey", 60),
            volume: number(&values, "zoneVolume").unwrap_or(1.0),
            pan: pan(number(&values, "zonePan")),
            tune: number(&values, "zoneTune").unwrap_or(1.0),
            file,
            looped: None,
        };
        let loops = xml.child(e, "Loops").into_iter();
        for l in loops.flat_map(|l| xml.children(l, "Loop").collect::<Vec<_>>()) {
            let values = xml.values(l);
            let whole = |name: &str| values.get(name).and_then(|v| v.trim().parse::<u64>().ok());
            let mode = match values.get("mode").copied() {
                Some("until_end") => LoopMode::Continuous,
                Some("until_release") => LoopMode::Sustain,
                Some("oneshot") => LoopMode::OneShot,
                _ => continue,
            };
            let (at, len) = (
                whole("loopStart").unwrap_or(0),
                whole("loopLength").unwrap_or(0),
            );
            zone.looped = zone.looped.or(Some((mode, at, len)));
        }
        program.zones.push(zone);
    }
    program
}

/// The volume envelope of the group at `e`, and what the velocity does to its level.
fn xml_modulators(xml: &Xml, e: usize, kind: &str, group: &mut Group) {
    // What a modulator moves and how far: its targets', or (Kontakt 1) its own.
    let target = |m: usize| {
        let own = xml.values(m);
        let targets = xml.child(m, "Targets").into_iter();
        let mut targets = targets.flat_map(|t| xml.children(t, "Target").collect::<Vec<_>>());
        let of = |values: &HashMap<&str, &str>| {
            let amount = number(values, "intensity").unwrap_or(1.0);
            Some(((*values.get("target")?).to_owned(), amount))
        };
        of(&own).or_else(|| targets.find_map(|t| of(&xml.values(t))))
    };
    let listed = |list: &str, name: String| -> Vec<usize> {
        (xml.child(e, list).into_iter())
            .flat_map(|l| xml.children(l, &name).collect::<Vec<_>>())
            .collect()
    };
    for m in listed("IntModulators", format!("{kind}_IntMod")) {
        let Some(envelope) = xml.child(m, "Envelope") else {
            continue;
        };
        let bypassed = xml.values(m).get("bypass").is_some_and(|v| *v == "yes");
        let volume = target(m).is_some_and(|(to, amount)| to == "volume" && amount != 0.0);
        if bypassed || !volume {
            continue;
        }
        let values = xml.values(envelope);
        let secs = |name: &str| number(&values, name).unwrap_or(0.0) / 1000.0;
        group.one_shot |= values.get("noteOffLessMode").is_some_and(|v| *v == "yes");
        group.env = Some(match xml.attribute(envelope, "type") {
            Some("dbd") => {
                let after = number(&values, "break").is_some_and(|v| v != 0.0);
                let decay = secs("decay1") + if after { secs("decay2") } else { 0.0 };
                [0.0, 0.0, decay, 0.0, decay]
            }
            Some("ahd") => [
                secs("attack"),
                secs("hold"),
                secs("decay"),
                0.0,
                secs("decay"),
            ],
            _ => [
                secs("attack"),
                secs("hold"),
                secs("decay"),
                number(&values, "sustain").unwrap_or(1.0),
                secs("release"),
            ],
        });
    }
    for m in listed("ExtModulators", format!("{kind}_ExtMod")) {
        let values = xml.values(m);
        let velocity = values.get("source").is_some_and(|v| *v == "velocity");
        if let Some((to, amount)) = target(m)
            && velocity
            && to == "volume"
        {
            group.velocity = amount;
        }
    }
}

fn xml_filter(xml: &Xml, e: usize, kind: &str, group: &mut Group) {
    let read = |f: usize, name: Option<&str>| {
        let values = xml.values(f);
        if values.get("bypass").is_some_and(|v| *v == "yes") {
            return None;
        }
        let name = name.or(values.get("type").copied())?;
        let of = |name: &str, or: f32| number(&values, name).unwrap_or(or);
        filter(name, of("cutoff", 1.0), of("resonance", 0.0))
    };
    let mut found: Vec<_> = (xml.child(e, "Filter").into_iter())
        .filter_map(|f| read(f, xml.attribute(f, "type")))
        .collect();
    let effect = format!("{kind}_Effect");
    if let Some(chain) = xml.child(e, "GroupInsertFX") {
        for fx in xml.children(chain, &effect) {
            if xml.values(fx).get("bypass").is_some_and(|v| *v == "yes") {
                continue;
            }
            let filters = xml.children(fx, "Filter");
            found.extend(filters.filter_map(|f| read(f, xml.attribute(f, "type"))));
        }
    }
    // One of several: a low-pass is heard most.
    let low = found.iter().find(|f| f.0 == FilterShape::LowPass);
    group.filter = low.or(found.first()).copied();
}

/// The path a zone stores: as written, or Kontakt's own `@v…@d…` form. `None` where it is in a library's container.
fn decode_path(stored: &str, library: &mut bool) -> Option<String> {
    let Some(mut rest) = stored.strip_prefix('@') else {
        return Some(stored.replace('\\', "/")).filter(|s| !s.is_empty());
    };
    let mut path = String::new();
    loop {
        let kind = rest.chars().next()?;
        rest = &rest[kind.len_utf8()..];
        let mut part = || {
            let len: usize = rest.get(..3)?.parse().ok()?;
            let part = rest.get(3..3 + len)?;
            rest = &rest[3 + len..];
            Some(part)
        };
        match kind {
            'v' => {
                path = format!("{}/", part()?);
                if !path.contains(':') {
                    path.insert(0, '/');
                }
            }
            'b' => path.push_str("../"),
            'd' => {
                path.push_str(part()?);
                path.push('/');
            }
            'f' | 'F' => {
                path.push_str(rest.get(if kind == 'f' { 6 } else { 11 }..)?);
                return Some(percent(&path));
            }
            'm' => {
                *library = true;
                return None;
            }
            _ => return None,
        }
    }
}

/// `%00e4` and the like as their characters.
fn percent(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let hex = rest.get(at + 1..at + 5);
        let c = hex.and_then(|h| char::from_u32(u32::from_str_radix(h, 16).ok()?));
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[at + 5..];
            }
            None => {
                out.push('%');
                rest = &rest[at + 1..];
            }
        }
    }
    out + rest
}

/// A Kontakt 2 to 4.2 file: its header, then the XML or, from 4.2 on, the chunks.
fn kontakt2(bytes: &[u8], big: bool) -> Result<Nki, NkiError> {
    let at = |at: usize| Reader { bytes, at, big };
    let version = at(8).u16().ok_or(NkiError::Unknown)?;
    if version == 0x110 {
        let packed = at(4).u32().ok_or(NkiError::Unknown)? as usize;
        let whole = at(186).u32().ok_or(NkiError::Unknown)? as usize;
        let body = bytes.get(222..).unwrap_or_default();
        let body = &body[..packed.min(body.len())];
        return chunks(&unpack(body, whole).ok_or(NkiError::Protected)?);
    }
    if at(42).u32() != Some(1) {
        return xml_instrument(&inflate(bytes).ok_or(NkiError::Unknown)?);
    }
    let (held, end) = held_samples(bytes, big).ok_or(NkiError::Unknown)?;
    let text = inflate_at(bytes, end).or_else(|| inflate(&bytes[end.min(bytes.len())..]));
    let mut nki = xml_instrument(&text.ok_or(NkiError::Unknown)?)?;
    nki.held = held;
    Ok(nki)
}

/// The samples a Kontakt 2 file holds, by name, and where its ZLIB block starts.
fn held_samples(bytes: &[u8], big: bool) -> Option<(HashMap<String, Range<usize>>, usize)> {
    let mut r = Reader {
        bytes,
        at: 170,
        big,
    };
    // Each directory by its place: its entries' names, kinds and where they point.
    let mut folders: BTreeMap<usize, Vec<(String, u16, usize)>> = BTreeMap::new();
    let mut data = Vec::new();
    let end = loop {
        let start = r.at;
        match r.u32()? {
            0x5E70_AC54 => {
                r.skip(10)?;
                let count = r.u32()?;
                r.skip(4)?;
                let entries = folders.entry(start).or_default();
                for _ in 0..count {
                    let len = usize::from(r.u16()?);
                    let to = r.u32()? as usize;
                    let kind = r.u16()?;
                    let mut name = Reader {
                        bytes: r.take(len.checked_sub(8)?)?,
                        at: 0,
                        big,
                    };
                    let units: Vec<u16> = std::iter::from_fn(|| name.u16()).collect();
                    let units = units.split(|c| *c == 0).next().unwrap_or_default();
                    let name = String::from_utf16_lossy(units);
                    let audio = [".wav", ".ncw", ".aif"].iter().any(|e| name.ends_with(e));
                    entries.push((name, if audio && kind == 3 { 2 } else { kind }, to));
                }
            }
            0x2AE9_05FA => {
                r.skip(10)?;
                let len = r.u64()?;
                r.skip(usize::try_from(len).ok()?)?;
            }
            0x4916_E63C => break start + 27 + 170,
            0x16CC_F80A => {
                r.skip(15)?;
                let (len, overview) = (r.u32()? as usize, r.u32()? as usize);
                r.skip(4)?;
                let from = r.at;
                r.skip(len)?;
                // An impulse response has no overview, and is not played.
                if overview != 0 {
                    data.push(from..r.at);
                }
                r.skip(overview)?;
            }
            0x0040_179F => {
                r.skip(4)?;
                let (bits, channels, points) = (r.u32()? as usize, r.u32()? as usize, r.u32()?);
                r.skip(16)?;
                let each = channels.checked_mul(2 * (bits / 8))?;
                r.skip((points as usize).checked_mul(each)?)?;
            }
            _ => return None,
        }
    };
    let impulses: Vec<usize> = (folders.values().flatten())
        .filter(|(name, kind, _)| *kind == 1 && name == "IR Samples")
        .map(|(.., to)| *to)
        .collect();
    let names = (folders.iter())
        .filter(|(at, _)| !impulses.contains(at))
        .flat_map(|(_, entries)| entries)
        .filter(|(_, kind, _)| *kind == 2)
        .map(|(name, ..)| name.to_lowercase());
    Some((names.zip(data).collect(), end))
}

// ---- Kontakt 4.2 and later: chunks ----

/// Reads a file's fields, `None` past its end.
#[derive(Clone)]
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    big: bool,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            big: false,
        }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(taken)
    }

    fn skip(&mut self, len: usize) -> Option<()> {
        self.take(len).map(|_| ())
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut word: [u8; N] = self.take(N)?.try_into().ok()?;
        if self.big {
            word.reverse();
        }
        Some(word)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn f32(&mut self) -> Option<f32> {
        self.array().map(f32::from_le_bytes)
    }

    /// A UTF-16 text after its length.
    fn text(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len.checked_mul(2)?)?;
        let units = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b));
        Some(String::from_utf16_lossy(&units.collect::<Vec<_>>()))
    }

    /// The rest of the bytes.
    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    /// A block after its `u64` size, which counts itself.
    fn block(&mut self) -> Option<Self> {
        let size = usize::try_from(self.u64()?).ok()?;
        self.take(size.checked_sub(8)?).map(Self::new)
    }
}

/// FastLZ (MIT, Ariya Hidayat), as Kontakt packs its chunks: `whole` bytes from `packed`.
fn unpack(packed: &[u8], whole: usize) -> Option<Vec<u8>> {
    if whole > MAX_UNPACKED {
        return None;
    }
    let far = match packed.first()? >> 5 {
        0 => false,
        1 => true,
        _ => return None,
    };
    let mut out: Vec<u8> = Vec::with_capacity(whole);
    let mut bytes = packed.iter().copied();
    let mut control = usize::from(bytes.next()? & 31);
    loop {
        if control < 32 {
            for _ in 0..=control {
                out.push(bytes.next()?);
            }
        } else {
            let (mut len, mut back) = ((control >> 5) - 1, (control & 31) << 8);
            if len == 6 {
                loop {
                    let more = usize::from(bytes.next()?);
                    len += more;
                    if !far || more != 255 {
                        break;
                    }
                }
            }
            let low = usize::from(bytes.next()?);
            back += low;
            if far && low == 255 && back == (31 << 8) + 255 {
                back = usize::from(bytes.next()?) << 8;
                back += usize::from(bytes.next()?) + 8191;
            }
            let from = out.len().checked_sub(back + 1)?;
            for i in 0..len + 3 {
                out.push(out[from + i]);
            }
        }
        if out.len() > whole {
            return None;
        }
        match bytes.next() {
            Some(next) => control = next.into(),
            None => return Some(out),
        }
    }
}

/// A Kontakt 5 file: the container's items, one of which holds the chunks.
fn container(bytes: &[u8]) -> Result<Nki, NkiError> {
    let mut found = Found::default();
    item(&mut Reader::new(bytes), &mut found, 0);
    match (found.preset, found.locked) {
        (Some(preset), _) => chunks(&preset),
        (None, true) => Err(NkiError::Protected),
        (None, false) => Err(NkiError::Unknown),
    }
}

#[derive(Default)]
struct Found {
    preset: Option<Vec<u8>>,
    /// Part of it is encrypted, or asks for a licence.
    locked: bool,
}

/// An item: its data, then the items in it.
fn item(r: &mut Reader, found: &mut Found, depth: u8) -> Option<()> {
    if depth > 16 {
        return None;
    }
    let mut r = r.block()?;
    r.skip(4)?;
    if r.take(4)? != b"hsin" {
        return None;
    }
    r.skip(8 + 16)?;
    let data = r.block()?;
    item_data(data, found, depth);
    r.skip(4)?;
    for _ in 0..r.u32()? {
        r.skip(12)?;
        item(&mut r, found, depth + 1)?;
    }
    Some(())
}

/// An item's data: each kind's within the one before it, then its own bytes.
fn item_data(mut r: Reader, found: &mut Found, depth: u8) -> Option<()> {
    let mut kinds = Vec::new();
    loop {
        r.skip(4)?;
        let kind = r.u32()?;
        r.skip(4)?;
        let within = (kind != 1).then(|| r.block()).flatten();
        kinds.push((kind, r));
        match within {
            Some(next) if kinds.len() < 64 => r = next,
            _ => break,
        }
    }
    for (kind, mut r) in kinds {
        match kind {
            // The chunks.
            109 if found.preset.is_none() => {
                r.skip(8)?;
                if r.u32()? == 1 {
                    let len = r.u32()? as usize;
                    r.skip(4)?;
                    found.preset = r.take(len).map(<[u8]>::to_vec);
                }
            }
            // An item of its own, packed or not; what does not unpack is encrypted.
            115 => {
                r.skip(4)?;
                if r.u8()? == 0 {
                    item(&mut r, found, depth + 1);
                    continue;
                }
                let (whole, packed) = (r.u32()? as usize, r.u32()? as usize);
                let inner = r.take(packed).and_then(|p| unpack(p, whole));
                let inner = inner.filter(|i| i.len() == whole);
                let inner = inner.filter(|i| i.get(12..16) == Some(b"hsin"));
                match inner {
                    Some(inner) => drop(item(&mut Reader::new(&inner), found, depth + 1)),
                    None => found.locked = true,
                }
            }
            _ => {}
        }
    }
    Some(())
}

/// A Kontakt 5 instrument with its samples in one file.
fn single_file(bytes: &[u8]) -> Result<Nki, NkiError> {
    let files = held_files(bytes).ok_or(NkiError::Unknown)?;
    let main = files.iter().find(|(name, _)| name.ends_with(".nki"));
    let (_, at) = main.ok_or(NkiError::Unknown)?;
    let mut nki = container(&bytes[at.clone()])?;
    nki.held = files.into_iter().collect();
    Ok(nki)
}

fn held_files(bytes: &[u8]) -> Option<Vec<(String, Range<usize>)>> {
    const TABLE: &[u8] = b"/\\ NI FC TOC  /\\";
    let mut r = Reader::new(bytes);
    if r.take(16)? != b"/\\ NI FC MTD  /\\" {
        return None;
    }
    r.skip(248 + 8)?;
    let count = usize::try_from(r.u64()?).ok()?;
    r.skip(8)?;
    if r.take(16)? != TABLE || count > bytes.len() / 640 {
        return None;
    }
    r.skip(600)?;
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let index = r.u64()?;
        r.skip(16)?;
        let units = r.take(600)?.as_chunks::<2>().0;
        let units: Vec<u16> = units.iter().map(|b| u16::from_le_bytes(*b)).collect();
        let name = String::from_utf16_lossy(units.split(|c| *c == 0).next().unwrap_or_default());
        r.skip(8)?;
        files.push((
            index,
            name.trim().to_lowercase(),
            usize::try_from(r.u64()?).ok()?,
        ));
    }
    r.skip(8 + 16)?;
    if r.take(16)? != TABLE {
        return None;
    }
    r.skip(592)?;
    files.sort_by_key(|f| f.0);
    let (base, mut from) = (r.at, 0);
    let held = files.into_iter().map(|(_, name, end)| {
        let at = base.checked_add(from)?..base.checked_add(end)?;
        from = end;
        (at.start <= at.end && at.end <= bytes.len()).then_some((name, at))
    });
    held.collect()
}

/// A chunk: its fields and the chunks in it.
#[derive(Clone, Debug, Default)]
struct Chunk<'a> {
    id: u32,
    version: u16,
    private: &'a [u8],
    public: &'a [u8],
    children: Vec<Chunk<'a>>,
}

impl<'a> Chunk<'a> {
    fn read(r: &mut Reader<'a>, depth: u8) -> Option<Self> {
        let id = u32::from(r.u16()?);
        let len = r.u32()? as usize;
        let mut body = Reader::new(r.take(len)?);
        let mut chunk = Self {
            id,
            ..Self::default()
        };
        if depth > 16 {
            return None;
        }
        match id {
            // Groups, and zones after their group's index.
            0x33 | 0x34 => {
                for _ in 0..body.u32()? {
                    let of = if id == 0x34 { body.u32()? } else { 4 };
                    let mut child = Self {
                        id: of,
                        ..Self::default()
                    };
                    child.structure(&mut body, depth)?;
                    chunk.children.push(child);
                }
            }
            0x03 | 0x06 | 0x17 | 0x28 | 0x29 | 0x32 | 0x3A | 0x45 | 0x47 | 0x4E => {
                chunk.structure(&mut body, depth)?;
            }
            0x3B | 0x3C => chunk.slots(&mut body, if id == 0x3B { 16 } else { 32 })?,
            _ => chunk.public = body.rest(),
        }
        Some(chunk)
    }

    fn structure(&mut self, r: &mut Reader<'a>, depth: u8) -> Option<()> {
        if r.u8()? == 0 {
            self.public = r.rest();
            r.at = r.bytes.len();
            return Some(());
        }
        self.version = r.u16()?;
        let len = r.u32()? as usize;
        self.private = r.take(len)?;
        let len = r.u32()? as usize;
        self.public = r.take(len)?;
        let len = r.u32()? as usize;
        let mut children = Reader::new(r.take(len)?);
        while !children.rest().is_empty() {
            // One that cannot be read ends them, and leaves the ones before.
            let Some(child) = Self::read(&mut children, depth + 1) else {
                break;
            };
            self.children.push(child);
        }
        Some(())
    }

    fn slots(&mut self, r: &mut Reader<'a>, count: u32) -> Option<()> {
        r.skip(1)?;
        self.version = r.u16()?;
        let count = if self.version >= 0x13 {
            r.u32()?
        } else {
            count
        };
        for _ in 0..count.min(4096) {
            if r.u8()? == 0 {
                continue;
            }
            let id = u32::from(r.u16()?);
            let len = r.u32()? as usize;
            self.children.push(Self {
                id,
                public: r.take(len)?,
                ..Self::default()
            });
        }
        Some(())
    }

    /// The instruments below it.
    fn programs<'c>(&'c self, found: &mut Vec<&'c Self>) {
        match self.id {
            0x28 => found.push(self),
            _ => self.children.iter().for_each(|c| c.programs(found)),
        }
    }
}

/// The instrument whose chunks `bytes` are.
fn chunks(bytes: &[u8]) -> Result<Nki, NkiError> {
    let mut r = Reader::new(bytes);
    let mut top = Vec::new();
    while !r.rest().is_empty() {
        let Some(chunk) = Chunk::read(&mut r, 0) else {
            break;
        };
        top.push(chunk);
    }
    let files = top.iter().find(|c| matches!(c.id, 0x3D | 0x4B));
    let files = files.and_then(file_list).unwrap_or_default();
    let mut programs = Vec::new();
    top.iter().for_each(|c| c.programs(&mut programs));
    if programs.is_empty() {
        return Err(NkiError::Unknown);
    }
    let read = programs
        .into_iter()
        .filter_map(|p| chunk_program(p, &files));
    Ok(first(read.collect()))
}

/// The sample files, by index.
fn file_list(chunk: &Chunk) -> Option<Vec<String>> {
    let mut r = Reader::new(chunk.public);
    if chunk.id == 0x4B {
        let version = r.u16()?;
        if version == 3 {
            let count = r.u32()?;
            r.skip(8)?;
            let mut files = Vec::new();
            for _ in 1..count {
                let Some(file) = file_name(&mut r) else { break };
                files.push(file);
                if r.skip(4 + 4 + 20).is_none() {
                    break;
                }
            }
            return Some(files);
        }
        if version != 2 {
            return None;
        }
    }
    // Two lists: other files, then the samples.
    let mut files = Vec::new();
    for _ in 0..2 {
        files.clear();
        for _ in 0..r.u32()? {
            files.push(file_name(&mut r)?);
        }
    }
    Some(files)
}

fn file_name(r: &mut Reader) -> Option<String> {
    let mut path = String::new();
    for _ in 0..r.u32()? {
        match r.u8()? {
            0 => {
                let drive = String::from_utf8_lossy(r.take(2)?).into_owned();
                let drive = drive.trim_matches(['\0', ' ']);
                path = if drive.is_empty() {
                    "/".into()
                } else {
                    format!("{drive}:/")
                };
            }
            1 => {
                let drive = r.text()?;
                path = if drive.is_empty() {
                    "/".into()
                } else {
                    format!("{drive}:/")
                };
            }
            2 => path = path + &r.text()? + "/",
            3 => path.push_str("../"),
            4 | 8 | 9 => path.push_str(&r.text()?),
            6 => {}
            _ => return None,
        }
    }
    Some(path)
}

fn chunk_program(chunk: &Chunk, files: &[String]) -> Option<Program> {
    let mut r = Reader::new(chunk.public);
    let name = r.text()?;
    r.skip(8)?;
    let transpose = i32::from(r.u8()? as i8);
    let (volume, pan, tune) = (r.f32()?, r.f32()?, r.f32()?);
    r.skip(4)?;
    let switch = r.u16()?;
    r.skip(16)?;
    let solo = r.u8()? != 0;
    let mut program = Program {
        name,
        volume,
        pan,
        tune,
        transpose,
        switch: u8::try_from(switch).ok().filter(|s| *s < 128),
        solo,
        groups: BTreeMap::new(),
        zones: Vec::new(),
    };
    for child in &chunk.children {
        match child.id {
            0x33 => {
                for (index, group) in child.children.iter().enumerate() {
                    let group = chunk_group(group).unwrap_or_default();
                    program.groups.insert(index, group);
                }
            }
            0x34 => {
                let zones = child.children.iter().take(MAX_ZONES);
                program.zones = zones.filter_map(|z| chunk_zone(z, files)).collect();
            }
            _ => {}
        }
    }
    Some(program)
}

fn chunk_zone(chunk: &Chunk, files: &[String]) -> Option<Zone> {
    let mut r = Reader::new(chunk.public);
    let (start, trim) = (r.u32()?, r.u32()?);
    r.skip(4)?;
    let mut shorts = [0i32; 9];
    for short in &mut shorts {
        *short = r.u16()?.into();
    }
    let (volume, pan, tune) = (r.f32()?, r.f32()?, r.f32()?);
    if chunk.version >= 0x9A {
        r.skip(6)?;
    }
    let file = files.get(r.u32()? as usize)?.clone();
    r.skip(4 + 4 + 1)?;
    let frames = r.u32()?;
    let [v0, v1, k0, k1, fv0, fv1, fk0, fk1, root] = shorts;
    let looped = chunk.children.iter().find(|c| c.id == 0x39).and_then(|c| {
        let mut r = Reader::new(c.public);
        if r.u16()? == 0 || r.u16()? != 0x60 {
            return None;
        }
        let mode = match r.i32()? {
            1 => LoopMode::Continuous,
            2 => LoopMode::Sustain,
            3 => LoopMode::OneShot,
            _ => return None,
        };
        Some((mode, u64::from(r.u32()?), u64::from(r.u32()?)))
    });
    Some(Zone {
        group: chunk.id as usize,
        start: start.into(),
        end: (trim > 0 && trim < frames).then(|| i64::from(frames - trim) - 1),
        vels: [v0, v1],
        keys: [k0, k1],
        fades: [fv0, fv1, fk0, fk1],
        root,
        volume,
        pan,
        tune,
        file,
        looped,
    })
}

fn chunk_group(chunk: &Chunk) -> Option<Group> {
    let mut r = Reader::new(chunk.public);
    r.text()?;
    let mut group = Group {
        volume: r.f32()?,
        pan: r.f32()?,
        tune: r.f32()?,
        ..Group::default()
    };
    group.tracks = r.u8()? != 0;
    r.skip(1)?;
    group.release = r.u8()? != 0;
    r.skip(1 + 4 + 2 + 4 + 4)?;
    group.muted = r.u8()? != 0;
    group.soloed = r.u8()? != 0;
    for child in &chunk.children {
        match child.id {
            // The envelopes and LFOs, the outer controllers, then what starts the group.
            0x3B => {
                let envelopes = child
                    .children
                    .iter()
                    .filter(|c| matches!(c.id, 0x0D | 0x00));
                if let Some(env) = envelopes.filter_map(chunk_envelope).next() {
                    group.env = Some(env);
                }
            }
            0x3C => {
                let velocity = child.children.iter().filter(|c| c.id == 0x0C);
                if let Some(amount) = velocity.filter_map(|c| chunk_velocity(c.public)).next() {
                    group.velocity = amount;
                }
            }
            0x38 => chunk_starts(child.public, &mut group),
            _ => {}
        }
    }
    group.filter = chunk_filter(chunk.private);
    Some(group)
}

fn chunk_starts(data: &[u8], group: &mut Group) {
    const SIZE: usize = 34;
    let entries = data.get(1..).unwrap_or_default().chunks_exact(SIZE);
    for entry in entries.take(usize::from(data.first().copied().unwrap_or(0))) {
        let short = |at: usize| u16::from_le_bytes([entry[at], entry[at + 1]]);
        if short(1) != 0x70 {
            return;
        }
        match (short(3), short(5)) {
            (mode @ (3 | 4), 0) if group.turn.is_none() => {
                group.turn = Some((u32::from(short(21)).min(255), mode == 4));
            }
            (1, 0) if group.switch.is_none() => {
                group.switch = u8::try_from(short(11)).ok().filter(|k| *k < 128);
            }
            _ => {}
        }
    }
}

/// A text of plain characters after its length, at `at`, and where it ends.
fn ascii(data: &[u8], at: usize) -> Option<(&str, usize)> {
    let len = u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize;
    let end = (at + 4).checked_add(len)?;
    let text = data.get(at + 4..end)?;
    let plain = text.iter().all(|c| (0x20..=0x7E).contains(c));
    Some((std::str::from_utf8(text).ok().filter(|_| plain)?, end))
}

fn float_at(data: &[u8], at: usize) -> Option<f32> {
    let word = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(f32::from_le_bytes(word)).filter(|v| v.is_finite())
}

fn word_at(data: &[u8], at: usize) -> Option<u32> {
    let word = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(word))
}

/// The volume envelope an inner modulator is: `None` for another, or one switched off.
fn chunk_envelope(chunk: &Chunk) -> Option<[f32; 5]> {
    let mut r = Reader::new(chunk.public);
    if chunk.id == 0 {
        r.skip(4)?;
    }
    if r.u8()? == 0 {
        r.skip(1)?;
    }
    r.skip(2)?;
    let len = r.u32()? as usize;
    let to = r.take(len)?;
    r.skip(4)?;
    let len = r.u32()? as usize;
    let source = r.take(len)?;
    // What it moves first; its kind is at the end, after the name of the source.
    let (name, at) = ascii(to, 4)?;
    let kind = word_at(to, to.len().checked_sub(4)?)?;
    if name != "volume" || float_at(to, at)? == 0.0 || !matches!(kind, 0 | 2) {
        return None;
    }
    let named = ["ENV_DBD", "ENV_AHDSR", "ENV_AHD"]
        .into_iter()
        .find(|name| {
            let end = to.len() - 4;
            end >= name.len() && to[..end].ends_with(name.as_bytes())
        });
    // Before that name and its length: a flag for an open panel, one for bypassed.
    let tail = to.len() - 4 - named.map_or(0, str::len);
    if tail >= 11 && to[tail - 11] == 1 {
        return None;
    }
    let secs = |at: usize| Some(float_at(source, at)? / 1000.0);
    if named == Some("ENV_DBD") {
        let after = if float_at(source, 38)? != 0.0 {
            secs(42)?
        } else {
            0.0
        };
        let decay = secs(34)? + after;
        return Some([0.0, 0.0, decay, 0.0, decay]);
    }
    let (attack, decay, hold) = (secs(38)?, secs(42)?, secs(46)?);
    let only = *source.get(58)? > 0 || named == Some("ENV_AHD");
    Some(match only {
        true => [attack, hold, decay, 0.0, decay],
        false => [attack, hold, decay, float_at(source, 54)?, secs(50)?],
    })
}

/// How far the velocity moves the volume, where an outer modulator is that.
fn chunk_velocity(data: &[u8]) -> Option<f32> {
    let len = word_at(data, 3)? as usize;
    let block = data.get(7..7usize.checked_add(len)?)?;
    let (name, at) = ascii(block, 4)?;
    let amount = float_at(block, at)?;
    let inverted = block.get(at + 6)? & 2 != 0;
    // Its source is the last text, then a 1 and its kind (0 and 6 the velocity).
    let source = (at + 9..block.len()).rev().find_map(|i| {
        let (name, end) = ascii(block, i)?;
        (!name.is_empty() && word_at(block, end)? == 1).then(|| word_at(block, end + 4))?
    });
    let velocity = name == "volume" && matches!(source?, 0 | 6);
    velocity.then_some(if inverted { -amount } else { amount })
}

/// The first filter among a group's effects, in its private bytes: after the routes, 12 bytes each that start with an
/// 8, and 25 more.
fn chunk_filter(data: &[u8]) -> Option<(FilterShape, u8, f32, f32)> {
    let mut at = 0;
    while word_at(data, at) == Some(8) && data.len() >= at + 12 {
        at += 12;
    }
    if at == 0 {
        return None;
    }
    let mut r = Reader::new(data);
    r.at = at + 25;
    let slots = if r.u16()? >= 0x13 { r.u32()? } else { 8 };
    let mut found = Vec::new();
    for _ in 0..slots.min(64) {
        if r.u8()? == 0 {
            continue;
        }
        if r.u16()? != 0x25 {
            break;
        }
        let len = r.u32()? as usize;
        let Some(effect) = r.take(len) else { break };
        found.extend(effect_filter(effect));
    }
    let low = found.iter().find(|f| f.0 == FilterShape::LowPass);
    low.or(found.first()).copied()
}

fn effect_filter(effect: &[u8]) -> Option<(FilterShape, u8, f32, f32)> {
    use FilterShape::*;
    let kind = u16::from_le_bytes([*effect.get(37)?, *effect.get(38)?]);
    if word_at(effect, 7)? != 7 || *effect.get(16)? != 0 || kind != 0x18 {
        return None;
    }
    let values = effect.get(43..)?;
    let values = &values[..values.len().min(word_at(effect, 39)? as usize)];
    let id = word_at(values, 3)?;
    let mut at = 11;
    if word_at(values, 7)? != id {
        at += 1;
    }
    // One with three values has another before the cutoff.
    if values.len().checked_sub(at)? / 4 >= 3 {
        at += 4;
    }
    let (cutoff, resonance) = (
        float_at(values, at)?,
        float_at(values, at + 4).unwrap_or(0.0),
    );
    let named = |name| filter(name, cutoff, resonance);
    let by_note = |shape, poles, low: f32, span: f32| {
        let hz = note_hz(low + span * cutoff.clamp(0.0, 1.0));
        Some((shape, poles, hz, resonance))
    };
    match id {
        2 => named("lp1pole"),
        3 => named("hp1pole"),
        4 => named("bp2pole"),
        6 => named("lp2pole"),
        7 => named("hp2pole"),
        8 => named("lp4pole"),
        9 => named("hp4pole"),
        10 => named("bp4pole"),
        11 => named("br4pole"),
        12 => named("lp6pole"),
        16 => named("pro52"),
        17 => named("ladder"),
        30..=33 => by_note(LowPass, [1, 2, 2, 4][id as usize - 30], 20.0, 115.0),
        34..=37 => by_note(HighPass, [1, 2, 2, 4][id as usize - 34], 20.0, 115.0),
        38 | 53 => by_note(BandPass, 2, 20.0, 115.0),
        39 | 56 | 60 => by_note(BandPass, 4, 20.0, 115.0),
        41 | 58 | 62 => by_note(BandReject, 2, 20.0, 115.0),
        50 => by_note(LowPass, 1, 20.0, 115.0),
        51 => by_note(HighPass, 1, 20.0, 115.0),
        52 => by_note(LowPass, 2, 20.0, 115.0),
        54 => by_note(HighPass, 2, 20.0, 115.0),
        55 => by_note(LowPass, 4, 20.0, 115.0),
        57 => by_note(HighPass, 4, 20.0, 115.0),
        59 => by_note(LowPass, 6, 20.0, 115.0),
        61 => by_note(HighPass, 6, 20.0, 115.0),
        70 => by_note(LowPass, 2, 20.0, 125.0),
        71 => by_note(HighPass, 2, 20.0, 125.0),
        100 => by_note(LowPass, 2, 0.0, 145.0),
        101 => by_note(BandPass, 2, 0.0, 145.0),
        102 => by_note(HighPass, 2, 0.0, 145.0),
        103 | 106 => by_note(LowPass, 4, 0.0, 145.0),
        104 | 107 => by_note(BandPass, 4, 0.0, 145.0),
        105 | 108 => by_note(HighPass, 4, 0.0, 145.0),
        _ => None,
    }
}
