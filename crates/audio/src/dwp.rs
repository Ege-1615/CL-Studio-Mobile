//! DirectWave programs for the DW Sampler: the `.dwp` reader and the module's `CSTM` `10WD` blob. Bytes in, zones
//! out. Input is hostile: every length is checked, nothing
//! panics, and what is kept grows at most linearly with the input (embedded audio decodes under `MAX_FRAMES`).

use std::ops::Range;
use std::path::Path;

use crate::sample::{MAX_FRAMES, SampleData, decode, decode_with_limit, float_sample};
use crate::sfz::{LoopMode, SfzRegion, Trigger};
use crate::stream::{Layout, Source};

/// Which keys and velocities a zone answers, and how it plays (0x1F4/0x1F7/0x1FD, `ZONE`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub root: u8,
    pub key_low: u8,
    pub key_high: u8,
    pub vel_low: u8,
    pub vel_high: u8,
    /// Linear, applied only while Loop (p9) is On.
    pub gain: f32,
    /// 0 left, 0.5 centre, 1 right, as a `.dwp` and a `ZONE` have it. Stored; playback never reads it.
    pub pan: f32,
    /// > 1 loops forward over `loop_start..loop_end` (frames); start = end takes the file's `smpl` loop.
    pub loop_mode: i32,
    pub loop_start: u32,
    pub loop_end: u32,
    /// The 0x1FD floats: #2 > 0 enables the Decay ramp (≤ 0 jumps to Sustain); #1 and #4 are a program's Attack and
    /// Release.
    pub floats: [f32; 4],
    /// Cents on the zone's pitch, cents per key from the root (`pitch_keytrack`, 100), and the frames it plays,
    /// `offset..end` (`end` 0: to the sample's end): an SFZ region's ([`Zone::of_sfz`]). A `.dwp` has the first two
    /// (0x1F8).
    pub tune: f32,
    pub keytrack: f32,
    pub offset: u32,
    pub end: u32,
}

impl Default for Zone {
    /// Root 48, keys 0–128, velocities 0–127, gain 1, pan 0.5 (centre), no loop, floats 0, 1, 1, 0.1, no tune, 100 cents a key,
    /// the whole sample.
    fn default() -> Self {
        Self {
            root: 48,
            key_low: 0,
            key_high: 128,
            vel_low: 0,
            vel_high: 127,
            gain: 1.0,
            pan: 0.5,
            loop_mode: 0,
            loop_start: 0,
            loop_end: 0,
            floats: [0.0, 1.0, 1.0, 0.1],
            tune: 0.0,
            keytrack: 100.0,
            offset: 0,
            end: 0,
        }
    }
}

/// The root key a plain audio file loaded into the DW Sampler plays at, so that middle C plays it as recorded
/// (Honeydew change, #102). A song saved before keeps the earlier 48 ([`Zone::user_sample`]): a pick writes this one
/// into its `PATh` ([`ProgramRef::root`]).
pub const USER_SAMPLE_ROOT: u8 = 60;

impl Zone {
    /// A user sample: one zone over all keys, root 48 (the `smpl` unity note ignored), looping over the file's
    /// `smpl` loop when it has one. A pick's `PATh` plays it at [`USER_SAMPLE_ROOT`] instead.
    // Loop mode 2 with start = end, so the loop rule takes the file's `smpl` loop.
    pub fn user_sample() -> Self {
        Self {
            loop_mode: 2,
            ..Self::default()
        }
    }

    /// The Attack and Release a program load sets (value and default) when this is its last zone: floats #1 and #4.
    pub fn attack_release(&self) -> (f32, f32) {
        (self.floats[0], self.floats[3])
    }

    /// An SFZ region as the DW Sampler plays it (an `.sfz` program): its keys, velocities, `pitch_keycenter` and
    /// `pitch_keytrack`; `tune` and `transpose` as the tune; `volume` and `amplitude` as the gain, which DW applies
    /// only while Loop is on; `pan` stored, as DW never plays it; `offset` and `end`. `loop_continuous` and
    /// `loop_sustain` loop over `loop_start`…`loop_end`, as does a region without `loop_mode` (SFZ's default for a
    /// looped sample); without both points the file's own `smpl` loop. `no_loop` and `one_shot` never loop. `None` for a region DW cannot play: a
    /// built-in sample (`*sine`), a note-off one (`trigger=release`), one with no key, or `end` ≤ 0.
    pub fn of_sfz(r: &SfzRegion) -> Option<Self> {
        let silent = r.keys[1] < r.keys[0].max(0) || r.end.is_some_and(|end| end <= 0);
        if silent || r.sample.starts_with('*') || r.trigger == Trigger::Release {
            return None;
        }
        let key = |k: i32| k.clamp(0, 127) as u8;
        let frame = |f: u64| u32::try_from(f).unwrap_or(u32::MAX);
        let looping = matches!(
            r.loop_mode,
            None | Some(LoopMode::Continuous | LoopMode::Sustain)
        );
        // SFZ's loop end is its last frame; a zone's is past it.
        let (loop_start, loop_end) = match (r.loop_start, r.loop_end) {
            (Some(start), Some(end)) => (frame(start), frame(end).saturating_add(1)),
            _ => (0, 0),
        };
        Some(Self {
            root: key(r.pitch_keycenter),
            key_low: key(r.keys[0]),
            key_high: key(r.keys[1]),
            vel_low: r.vels[0],
            vel_high: r.vels[1],
            gain: 10f32.powf(r.volume / 20.0) * r.amplitude / 100.0,
            pan: 0.5 + r.pan / 200.0,
            loop_mode: if looping { 2 } else { 0 },
            loop_start,
            loop_end,
            tune: r.tune + 100.0 * r.transpose as f32,
            keytrack: r.pitch_keytrack,
            offset: frame(r.offset),
            end: r.end.map_or(0, |end| frame(end as u64).saturating_add(1)),
            ..Self::default()
        })
    }
}

/// 0x1F7: the embedded audio's shape. `frames` and `channels` can be 0 in a program an older DirectWave wrote (WL
/// Studio): the audio then says itself.
#[derive(Clone, Copy, Debug)]
struct Format {
    frames: u64,
    channels: u32,
    rate: f32,
    /// Bits a sample, 0 where an older DirectWave did not say.
    bits: u32,
}

impl Format {
    /// The most frames the audio plays: all of it where none are given.
    fn limit(&self) -> usize {
        match self.frames {
            0 => usize::MAX,
            n => usize::try_from(n).unwrap_or(usize::MAX),
        }
    }

    /// How `bytes` of PCM are laid out: the bytes a sample (2 and 3: integers, 4: `f32`) and the frames each channel
    /// holds, `lead_in` of silence before its own. DirectWave writes [`GUARD`] frames more than 0x1F7 says, so a size
    /// that fits them settles the width; the resolution 0x1F7 names, and then the size alone, are for other writers'.
    fn shape(&self, bytes: usize, lead_in: u32) -> (usize, usize) {
        let channels = self.channels.max(1) as usize;
        let lead_in = u64::from(lead_in);
        for more in [GUARD, 2 * lead_in, lead_in, 0] {
            let samples = self.frames.saturating_add(more) * channels as u64;
            let width = |w: &u64| self.frames > 0 && samples.checked_mul(*w) == Some(bytes as u64);
            if let Some(width) = [2, 3, 4].into_iter().find(width) {
                return (width as usize, (samples / channels as u64) as usize);
            }
        }
        let own = self.frames.saturating_mul(channels as u64);
        let width = match self.bits {
            16 => 2,
            24 => 3,
            32 => 4,
            _ if own > 0 && bytes as u64 / own >= 4 => 4,
            _ => 2,
        };
        (width, bytes / (width * channels))
    }
}

/// The frames of silence embedded audio holds beside its own: 256 before (P/2) and 256 after.
const GUARD: u64 = 512;

#[derive(Clone, Copy, Debug)]
enum Embedded<'a> {
    /// 0x205: PCM, one channel after the other ([`Format::shape`]).
    Pcm(&'a [u8]),
    /// 0x206, or a whole audio file in 0x205: a FLAC stream, or another file `decode` knows (WAV, Ogg, MP3).
    File(&'a [u8]),
}

/// The whole audio file `bytes` hold, with or without a leading `u64` length.
fn whole_file(bytes: &[u8]) -> Option<&[u8]> {
    let known = |b: &&[u8]| {
        [&b"fLaC"[..], b"OggS", b"ID3", b"wvpk"]
            .iter()
            .any(|magic| b.starts_with(magic))
            || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WAVE"))
            || (b.starts_with(b"FORM") && b.get(8..11) == Some(b"AIF"))
    };
    [Some(bytes), bytes.get(8..)]
        .into_iter()
        .flatten()
        .find(known)
}

/// A `.dwp` zone as stored: its params, the file name its 0x1F6 path ends in, and any embedded audio (which wins
/// over the file).
#[derive(Clone, Debug)]
pub struct DwpZone<'a> {
    pub zone: Zone,
    pub file: Option<String>,
    /// The folder that path has the file in, which DirectWave looks for beside the program (WL Studio).
    pub folder: Option<String>,
    audio: Option<Embedded<'a>>,
    format: Option<Format>,
    /// P/2 frames of embedded audio skipped at its start (an assumed meaning).
    lead_in: u32,
}

impl DwpZone<'_> {
    /// Plays embedded audio (0x205 or 0x206) rather than a file.
    pub fn embedded(&self) -> bool {
        self.audio.is_some()
    }

    /// The frames 0x1F7 says its audio holds, 0 when it says none: what decoding it takes.
    pub fn declared_frames(&self) -> u64 {
        self.format.map_or(0, |format| format.frames)
    }

    /// The embedded audio, decoded: the lead-in skipped, then at most 0x1F7's frames. `None` for a file zone or audio
    /// that does not decode. App thread.
    pub fn decode(&self) -> Option<SampleData> {
        self.decode_with_limit(MAX_FRAMES)
    }

    /// [`Self::decode`], `None` when the stream holds more than `max_frames` frames (lead-in included).
    pub fn decode_with_limit(&self, max_frames: usize) -> Option<SampleData> {
        let mut sample = match self.audio? {
            Embedded::File(bytes) => decode_with_limit(bytes, max_frames).ok()?,
            Embedded::Pcm(bytes) => pcm(bytes, self.format?, self.lead_in, max_frames)?,
        };
        let start = (self.lead_in as usize).min(sample.frames());
        let end = self.format.map_or(sample.frames(), |f| {
            sample.frames().min(start.saturating_add(f.limit()))
        });
        if start == end {
            return None;
        }
        if (start, end) != (0, sample.frames()) {
            sample.left = sample.left[start..end].into();
            sample.right = sample.right.map(|right| right[start..end].into());
        }
        Some(sample)
    }
}

impl DwpZone<'_> {
    /// Its embedded audio streamed from `path`, the `.dwp` file `bytes` were read from: [`Self::decode`]'s frames, read
    /// from disk as a voice plays them ([`crate::stream`]). `None` for a file zone, or audio that cannot stream.
    pub fn source(&self, bytes: &[u8], path: &Path) -> Option<Source> {
        let offset = |slice: &[u8]| (slice.as_ptr() as usize).checked_sub(bytes.as_ptr() as usize);
        let limit = self.format.map_or(usize::MAX, |f| f.limit());
        match self.audio? {
            Embedded::File(stream) => {
                if !stream.starts_with(b"fLaC") {
                    return None;
                }
                let start = offset(stream)? as u64;
                let end = start + stream.len() as u64;
                Source::flac(path, start, end, u64::from(self.lead_in), limit)
            }
            Embedded::Pcm(data) => {
                // As `pcm` reads it.
                let format = self.format?;
                let channels = format.channels.max(1) as usize;
                let (width, held) = format.shape(data.len(), self.lead_in);
                let rate = format.rate.round();
                if !(1.0..=u32::MAX as f32).contains(&rate) {
                    return None;
                }
                let start = (self.lead_in as usize).min(held);
                let frames = (held - start).min(limit);
                let layout = Layout::Pcm {
                    offset: (offset(data)? + start * width) as u64,
                    channels: channels as u16,
                    width: width as u8,
                    float: width == 4,
                    plane: Some((held * width) as u64),
                };
                (1..=MAX_FRAMES)
                    .contains(&frames)
                    .then(|| Source::pcm(path, layout, rate as u32, channels > 1, frames))
            }
        }
    }
}

/// PCM, one channel after the other: the lead-in and 0x1F7's frames at most, `None` when that is more than
/// `max_frames`.
fn pcm(bytes: &[u8], format: Format, lead_in: u32, max_frames: usize) -> Option<SampleData> {
    let channels = format.channels.max(1) as usize;
    let (width, held) = format.shape(bytes.len(), lead_in);
    let rate = format.rate.round();
    let frames = held.min((lead_in as usize).saturating_add(format.limit()));
    if !(1.0..=u32::MAX as f32).contains(&rate) || frames == 0 || frames > max_frames {
        return None;
    }
    let value = |b: &[u8]| match width {
        4 => float_sample(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        3 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        _ => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
    };
    let channel = |c: usize| -> std::sync::Arc<[f32]> {
        let samples = bytes[c * held * width..].chunks_exact(width);
        samples.take(frames).map(value).collect()
    };
    Some(SampleData {
        sample_rate: rate as u32,
        left: channel(0),
        right: (channels > 1).then(|| channel(1)),
        meta: Default::default(),
    })
}

fn word<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    word(bytes, at).map(u32::from_le_bytes)
}

/// An `f32` field, `None` when missing or not finite.
fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    word(bytes, at)
        .map(f32::from_le_bytes)
        .filter(|v| v.is_finite())
}

/// `u32 tag, u64 len, data[len]` records; a length past the end is cut to what is there.
// An overlong record is clamped like a chunk.
fn records(mut bytes: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let tag = u32_at(bytes, 0)?;
        let len = u64::from_le_bytes(word(bytes, 4)?);
        let rest = &bytes[12..];
        let (data, next) =
            rest.split_at(usize::try_from(len).map_or(rest.len(), |len| len.min(rest.len())));
        bytes = next;
        Some((tag, data))
    })
}

/// The zones of a `.dwp` (`"DwPr"`, `u32` version, records): tag 1's tag-3 records, up to its tag 2. Tags 0x64 and
/// 0x66–0x6E are ignored. A zone that has neither a file name nor embedded audio is left out.
/// `None` when the bytes are not a program.
// Any version is read (37 and 38 are known); the first tag-1 program with zones counts (WL Studio): a bank saved from
// another slot than its first has empty programs before it.
pub fn read(bytes: &[u8]) -> Option<Vec<DwpZone<'_>>> {
    if !bytes.starts_with(b"DwPr") {
        return None;
    }
    let programs = records(bytes.get(8..)?).filter(|(tag, _)| *tag == 1);
    let mut found = programs.map(|(_, program)| {
        let zones = records(program).take_while(|(tag, _)| *tag != 2);
        let zones = zones.filter(|(tag, _)| *tag == 3);
        zones.filter_map(|(_, data)| zone(data)).collect::<Vec<_>>()
    });
    Some(found.find(|zones| !zones.is_empty()).unwrap_or_default())
}

/// The files the zones of the program `bytes` play, by their whole stored paths (WL Studio): none for a zone that holds
/// its audio.
pub fn paths(bytes: &[u8]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (_, program) in records(bytes.get(8..).unwrap_or_default()).filter(|(tag, _)| *tag == 1) {
        for (_, zone) in records(program).filter(|(tag, _)| *tag == 3) {
            let fields: Vec<_> = records(zone).collect();
            let held = fields
                .iter()
                .any(|(tag, d)| matches!(tag, 0x205 | 0x206) && !d.is_empty());
            let path = fields
                .iter()
                .find(|(tag, _)| *tag == 0x1F6)
                .filter(|_| !held);
            let path = path.map(|(_, d)| d.split(|&b| b == 0).next().unwrap_or_default());
            let path = path.map(text).unwrap_or_default();
            if !path.is_empty() && !found.contains(&path) {
                found.push(path);
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    found
}

/// A stored name: UTF-8, or the 8-bit characters of an older Windows.
fn text(bytes: &[u8]) -> String {
    let plain = || bytes.iter().map(|&b| char::from(b)).collect();
    std::str::from_utf8(bytes).map_or_else(|_| plain(), str::to_owned)
}

fn zone(data: &[u8]) -> Option<DwpZone<'_>> {
    let mut z = DwpZone {
        zone: Zone::default(),
        file: None,
        folder: None,
        audio: None,
        format: None,
        lead_in: 0,
    };
    for (tag, d) in records(data) {
        match tag {
            0x1F4 => {
                let zone = &mut z.zone;
                for (field, at) in [
                    (&mut zone.root, 0),
                    (&mut zone.key_low, 1),
                    (&mut zone.key_high, 2),
                    (&mut zone.vel_low, 3),
                    (&mut zone.vel_high, 4),
                ] {
                    *field = d.get(at).copied().unwrap_or(*field);
                }
                zone.gain = f32_at(d, 9).unwrap_or(zone.gain);
                zone.pan = f32_at(d, 13).unwrap_or(zone.pan);
                z.lead_in = u32_at(d, 21).unwrap_or(0) / 2;
            }
            0x1F6 => {
                let path = d.split(|&b| b == 0).next().unwrap_or_default();
                let name = path
                    .rsplit(|&b| b == b'\\' || b == b'/')
                    .next()
                    .unwrap_or_default();
                let named = |name: &String| !matches!(name.as_str(), "" | "." | "..");
                z.file = Some(text(name)).filter(named);
                let folder = path.rsplit(|&b| b == b'\\' || b == b'/');
                let folder = folder.skip(1).find(|part| !part.is_empty()).map(text);
                z.folder = folder.filter(|f| named(f) && !f.contains([':', '%']));
            }
            0x1F7 => {
                let format = Format {
                    frames: word(d, 0).map_or(0, u64::from_le_bytes),
                    channels: u32_at(d, 8).unwrap_or(0),
                    rate: f32_at(d, 16).unwrap_or(0.0),
                    bits: u32_at(d, 36).unwrap_or(0),
                };
                // Nonsense is no format: a file zone plays its file all the same.
                let sound = format.frames <= u64::from(u32::MAX) && format.channels <= 8;
                z.format = Some(format).filter(|_| sound);
                z.zone.loop_mode = word(d, 20).map_or(0, i32::from_le_bytes);
                z.zone.loop_start = u32_at(d, 24).unwrap_or(0);
                z.zone.loop_end = u32_at(d, 28).unwrap_or(0);
            }
            0x1F8 => {
                let signed = |at: usize| d.get(at).map_or(0.0, |&b| f32::from(b as i8));
                z.zone.tune = 100.0 * signed(4) + signed(5);
                z.zone.keytrack = d.get(6).map_or(z.zone.keytrack, |&b| f32::from(b));
            }
            0x1FD => {
                for (i, value) in z.zone.floats.iter_mut().enumerate() {
                    *value = f32_at(d, 4 * i).unwrap_or(*value);
                }
            }
            0x205 | 0x206 if d.is_empty() => {}
            0x205 => {
                z.audio = Some(whole_file(d).map_or(Embedded::Pcm(d), Embedded::File));
            }
            0x206 => {
                // Any other stream has its length before it.
                let stream = whole_file(d).or_else(|| d.get(8..)).unwrap_or(d);
                z.audio = Some(Embedded::File(stream));
            }
            _ => {}
        }
    }
    (z.file.is_some() || z.audio.is_some()).then_some(z)
}

/// A `.dwp` as DirectWave writes one that plays files: the program `name`, a tag-3 zone per entry, every record of a
/// program saved without "Monolithic file" there, in its order. Each entry is the zone, its sample's file name in the
/// folder `name` beside the program, the sample's frames (≥ 1) and whether it is stereo.
// The layout and the records whose meaning is not known are ConvertWithMoss's (LGPL-3.0, Jürgen Moßgraber:
// `DIRECTWAVE_DWP_FORMAT.md` and `DirectWaveTag.java`). DirectWave trusts the zone count and finds a file by the last
// two parts of its path.
pub fn write(name: &str, zones: &[(Zone, &str, u32, bool)]) -> Vec<u8> {
    let record = |tag: u32, data: &[u8]| {
        [
            &tag.to_le_bytes()[..],
            &(data.len() as u64).to_le_bytes(),
            data,
        ]
        .concat()
    };
    let floats =
        |values: &[f32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let led = |zeros: usize, values: &[f32]| [vec![0; zeros], floats(values)].concat();

    let mut program = Vec::new();
    // Before the records: two levels, the master volume and the count of zones.
    program.extend([100u32, 30].map(u32::to_le_bytes).concat());
    program.extend([0; 10]);
    program.extend(1f32.to_le_bytes());
    program.extend([0; 4]);
    program.extend((zones.len() as u32).to_le_bytes());
    program.extend([0; 12]);
    program.extend(record(0x66, name.as_bytes()));
    program.extend(record(0x67, format!("D:\\{name}.dwp").as_bytes()));
    program.extend(record(0x68, &[0; 10]));
    program.extend(record(0x69, &led(2, &[0.75, 0.75, 0.5, 0.75])));
    program.extend(record(0x6A, &led(1, &[0.25, 0.5, 0.75, 0.25])));
    program.extend(record(0x6B, &led(1, &[0.25, 0.5, 0.25, 0.0])));
    for _ in 0..2 {
        program.extend(record(0x6C, &led(4, &[0.1, 1.0, 0.0, 0.0])));
    }
    for _ in 0..4 {
        program.extend(record(0x6D, &[0; 4]));
    }
    for slot in 0..100u32 {
        let data = [&slot.to_le_bytes()[..], &[0], &1f32.to_le_bytes(), &[0; 4]].concat();
        program.extend(record(0x6E, &data));
    }
    for (z, file, frames, stereo) in zones {
        let keys = [
            &[
                z.root,
                z.key_low,
                z.key_high.min(127),
                z.vel_low,
                z.vel_high,
                0,
                0,
                0,
                0,
            ][..],
            &z.gain.to_le_bytes(),
            &z.pan.to_le_bytes(),
            // P: 256 frames of silence before embedded audio, which this has none of; always there.
            &[0, 0, 0, 0, 0, 2, 0, 0],
        ]
        .concat();
        // A display step of the zone list, a power of two from 4 on that grows with the sample.
        let ticks = frames.div_ceil(8192).next_power_of_two().max(4);
        let format = [
            &u64::from(*frames).to_le_bytes()[..],
            &(1 + u32::from(*stereo)).to_le_bytes(),
            &ticks.to_le_bytes(),
            &44_100f32.to_le_bytes(),
            &z.loop_mode.to_le_bytes(),
            &z.loop_start.to_le_bytes(),
            &z.loop_end.to_le_bytes(),
            &0u32.to_le_bytes(),
            &16u32.to_le_bytes(),
        ]
        .concat();
        let semitones = (z.tune / 100.0).round().clamp(-127.0, 127.0);
        let cents = (z.tune - 100.0 * semitones).round().clamp(-100.0, 100.0);
        let tuning = [
            &0.5f32.to_le_bytes()[..],
            &(semitones as i8).to_le_bytes(),
            &(cents as i8).to_le_bytes(),
            &[z.keytrack.round().clamp(0.0, 255.0) as u8, 0],
        ]
        .concat();
        let stem = file.rsplit_once('.').map_or(*file, |(stem, _)| stem);
        let mut zone = [
            record(0x1F4, &keys),
            record(0x1F5, stem.as_bytes()),
            record(0x1F6, format!("D:\\{name}\\{file}").as_bytes()),
            record(0x1F7, &format),
            record(0x1F8, &tuning),
            record(0x1F9, &[0; 14]),
            record(0x1FA, &[led(12, &[1.0]), vec![0; 32]].concat()),
            // Both filters off.
            record(0x1FB, &led(4, &[0.993, 0.0, 0.0, 0.0])),
            record(0x1FB, &[0; 20]),
            record(0x1FC, &[0; 2]),
            record(0x1FD, &floats(&z.floats)),
        ]
        .concat();
        for tag in 0x1FE..=0x201 {
            zone.extend(record(tag, &[0; 9]));
        }
        for _ in 0..2 {
            zone.extend(record(0x202, &floats(&[0.0, 0.0, 0.984_31, 0.416_87])));
        }
        for _ in 0..2 {
            zone.extend(record(
                0x203,
                &[&2u32.to_le_bytes()[..], &led(0, &[0.001, 0.0, 0.0, 0.0])].concat(),
            ));
        }
        // The modulation matrix: velocity to gain, pitch bend to pitch, and 14 free slots.
        for slot in 0..16 {
            let (from, to, amount) = match slot {
                0 => (2u16, 2u16, 0.5f32),
                1 => (4, 1, 0.571_43),
                _ => (0, 0, 0.0),
            };
            let data = [
                &from.to_le_bytes()[..],
                &to.to_le_bytes(),
                &amount.to_le_bytes(),
            ];
            zone.extend(record(0x204, &data.concat()));
        }
        zone.extend(record(4, &[]));
        program.extend(record(3, &zone));
    }
    program.extend(record(2, &[]));
    [
        &b"DwPr"[..],
        &38u32.to_le_bytes(),
        &record_6(),
        &record(1, &program),
    ]
    .concat()
}

/// The 28 bytes between a program's version and its tag 1.
fn record_6() -> Vec<u8> {
    [&6u32.to_le_bytes()[..], &16u64.to_le_bytes(), &[0; 16]].concat()
}

/// The `CSTM` `MIDI` settings: pitch-bend range in semitones (held to 1…12), and the flag that makes Attack at v = 0 take 1 ms
/// (≠ 0) instead of being instant (0). `Default` is a new module's 2 and 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Midi {
    pub pb_range: u8,
    pub attack_flag: u8,
}

impl Default for Midi {
    fn default() -> Self {
        Self {
            pb_range: 2,
            attack_flag: 0,
        }
    }
}

/// `PATh` (or legacy `PATH`): the program file to load zones from, through [`load_program`]'s loader.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramRef<'a> {
    /// The shorthand path as stored.
    pub path: &'a [u8],
    /// The init values of Attack (p1) and Release (p2): applied after the program loads, replacing both the init and
    /// the current values. `None` unless both are there (≥ 8 bytes after the path, both finite); a legacy
    /// `PATH` has none.
    pub init: Option<(f32, f32)>,
    /// Honeydew's own `u8` after the two floats (Honeydew change, #102): the root key a plain audio file (a user
    /// sample) plays at, [`USER_SAMPLE_ROOT`] since a pick writes it. `None` (a song saved before, a legacy `PATH`, a
    /// key over 127): the earlier 48 ([`Zone::user_sample`]). A program's zones keep their own roots.
    pub root: Option<u8>,
    /// The whole chunk, header included, in the blob: what a save rewrites with the init values.
    pub chunk: Range<usize>,
}

/// The DW Sampler's program loader on a file's `bytes` (the same for a `PATh` and a pick): `None` when it
/// rejects them, else the Attack (p1) and Release (p2) it sets. In order it tries the old instrument format, then a
/// `.dwp`, which sets its last zone's floats #1 and #4 when it has zones, then a plain audio file, which sets nothing.
// The old instrument format's layout is unknown, so this loader never takes it.
pub fn load_program(bytes: &[u8]) -> Option<Option<(f32, f32)>> {
    match read(bytes) {
        Some(zones) => Some(zones.last().map(|zone| zone.zone.attack_release())),
        None => decode(bytes).ok().map(|_| None),
    }
}

/// The DW Sampler's `CSTM` as playback reads it: `"10WD"` + chunks. Its zones come from `program` or from
/// `zones`, never both.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cstm<'a> {
    pub program: Option<ProgramRef<'a>>,
    /// `ZONE` records: the `char[1024]` shorthand path as stored, and the zone.
    pub zones: Vec<(&'a [u8], Zone)>,
    pub midi: Midi,
}

impl<'a> Cstm<'a> {
    /// The blob's settings and zones. A blob without the `10WD` magic (or none at all, `&[]`) is a new module's.
    /// Otherwise the module is reset first (no zones, no path, MIDI 4 and 1), then the chunks load in order: a `MIDI`
    /// overrides the settings (a 1-byte one only the range); a `PATh` or legacy `PATH` is ignored once zones or a path
    /// are loaded, and a `ZONE` once a path is. A short `ZONE` (the loader rejects the song) is
    /// skipped, as is a path that is empty or cut short.
    pub fn read(blob: &'a [u8]) -> Self {
        let Some(mut chunks) = blob.strip_prefix(b"10WD") else {
            return Self::default();
        };
        let mut cstm = Self {
            midi: Midi {
                pb_range: 4,
                attack_flag: 1,
            },
            ..Self::default()
        };
        while let (Some(id), Some(size)) = (word::<4>(chunks, 0), u32_at(chunks, 4)) {
            let start = blob.len() - chunks.len();
            let rest = &chunks[8..];
            let (body, next) = rest.split_at((size as usize).min(rest.len()));
            chunks = next;
            // A path counts only while no zones and no path are loaded; a ZONE only while no path is.
            let free = cstm.program.is_none();
            match &id {
                b"PATh" | b"PATH" if free && cstm.zones.is_empty() => {
                    let len = u32_at(body, 0).map(|len| len as usize);
                    // An empty path loads nothing, as one cut short does.
                    if let Some(path) = len.and_then(|len| body.get(4..4usize.checked_add(len)?))
                        && !path.is_empty()
                    {
                        let at = 4 + path.len();
                        let init =
                            (f32_at(body, at).zip(f32_at(body, at + 4))).filter(|_| id == *b"PATh");
                        let root = body.get(at + 8).copied().filter(|&key| key < 128);
                        cstm.program = Some(ProgramRef {
                            path,
                            init,
                            root: init.and(root),
                            chunk: start..blob.len() - chunks.len(),
                        });
                    }
                }
                b"ZONE" if free && body.len() >= 1065 => {
                    cstm.zones.push((&body[..1024], cstm_zone(&body[1024..])))
                }
                b"MIDI" => {
                    // Held to 1…12 like a live edit (`panels::cstm`), so a file sounds the same before and after one.
                    let range = body.first().map(|&range| range.clamp(1, 12));
                    cstm.midi.pb_range = range.unwrap_or(cstm.midi.pb_range);
                    cstm.midi.attack_flag = body.get(1).copied().unwrap_or(cstm.midi.attack_flag);
                }
                _ => {}
            }
        }
        cstm
    }
}

/// A `ZONE` after its path: root, key and velocity range, gain, pan, loop mode, start, end, then the four floats.
fn cstm_zone(d: &[u8]) -> Zone {
    let default = Zone::default();
    let float = |at: usize, or: f32| f32_at(d, at).unwrap_or(or);
    Zone {
        root: d[0],
        key_low: d[1],
        key_high: d[2],
        vel_low: d[3],
        vel_high: d[4],
        gain: float(5, default.gain),
        pan: float(9, 0.5),
        loop_mode: word(d, 13).map_or(0, i32::from_le_bytes),
        loop_start: u32_at(d, 17).unwrap_or(0),
        loop_end: u32_at(d, 21).unwrap_or(0),
        floats: std::array::from_fn(|i| float(25 + 4 * i, default.floats[i])),
        ..default
    }
}
