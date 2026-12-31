use super::import::{SampleRef, import, level_of};
use super::*;
use crate::content::factory;
use crate::song::{ChannelKind, DrumKit, Event as SongEvent, LaneKind, Song, SynthKind, TimeSig};

/// An FLP of `events` at `ppq`, with the header's channel count.
pub(crate) fn flp(ppq: u16, events: Vec<Event>) -> Vec<u8> {
    let channels = events.iter().filter(|e| e.id == id::CH_NEW).count() as u16;
    let header = [0u16, channels, ppq]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let file = FlpFile {
        chunks: vec![
            Chunk {
                tag: Tag::HEADER,
                body: ChunkBody::Header(Header { raw: header }),
            },
            Chunk {
                tag: Tag::DATA,
                body: ChunkBody::Events(events),
            },
        ],
        trailing: Vec::new(),
    };
    file.to_bytes().unwrap()
}

pub(crate) fn ev(id: u8, value: Value) -> Event {
    Event::new(id, value)
}

pub(crate) fn utf16(s: &str) -> Value {
    let mut v: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    v.extend([0, 0]);
    Value::var(v)
}

/// A 24-byte note record.
pub(crate) fn note(pos: u32, channel: u16, len: u32, key: u16, velocity: u8) -> Vec<u8> {
    let mut r = vec![0u8; 24];
    r[0..4].copy_from_slice(&pos.to_le_bytes());
    r[4..6].copy_from_slice(&0x4000u16.to_le_bytes());
    r[6..8].copy_from_slice(&channel.to_le_bytes());
    r[8..12].copy_from_slice(&len.to_le_bytes());
    r[12..14].copy_from_slice(&key.to_le_bytes());
    r[20] = 64;
    r[21] = velocity;
    r
}

/// A 32-byte playlist record (FL 20 and before): pattern `number` at `pos` for `len`, its window as f32 (-1 none).
fn old_item(pos: u32, number: u16, len: u32, window: (f32, f32)) -> Vec<u8> {
    let mut r = vec![0u8; 32];
    r[0..4].copy_from_slice(&pos.to_le_bytes());
    r[4..6].copy_from_slice(&0x5000u16.to_le_bytes());
    r[6..8].copy_from_slice(&(0x5000 + number).to_le_bytes());
    r[8..12].copy_from_slice(&len.to_le_bytes());
    r[12..14].copy_from_slice(&198u16.to_le_bytes());
    r[24..28].copy_from_slice(&window.0.to_le_bytes());
    r[28..32].copy_from_slice(&window.1.to_le_bytes());
    r
}

fn notes(song: &Song, channel: usize) -> Vec<Vec<(u32, u8, f64, u8)>> {
    let lane = &song.channels[channel].lanes[0];
    (lane.clips.iter())
        .map(|c| {
            (c.events.iter())
                .map(|e| match *e {
                    SongEvent::Note {
                        pos,
                        key,
                        len_beats,
                        velocity,
                        ..
                    } => (pos, key, len_beats, velocity),
                    SongEvent::Drum {
                        pos,
                        pad,
                        len_beats,
                        velocity,
                        ..
                    } => (pos, pad, len_beats, velocity),
                    ref other => panic!("{other:?}"),
                })
                .collect()
        })
        .collect()
}

#[test]
fn an_fl_12_project_maps_its_tempo_channels_patterns_playlist_and_effects() {
    // FL 12's encodings: the coarse + fine tempo, the old name event, the level words and the insert byte, UTF-16
    // text, 32-byte playlist records with f32 windows, a mixer whose inserts end at 147.
    let bytes = flp(
        96,
        vec![
            ev(id::VERSION, Value::var(b"12.5.1.165\0".to_vec())),
            ev(id::TEMPO_COARSE, Value::U16(140)),
            ev(id::TEMPO_FINE, Value::U16(500)),
            ev(id::TIME_NUM, Value::U8(3)),
            ev(id::TIME_DEN, Value::U8(4)),
            ev(id::TITLE, utf16("Old Song")),
            ev(id::PAT_NEW, Value::U16(1)),
            ev(
                id::PAT_NOTES,
                Value::var([note(0, 0, 48, 60, 100), note(96, 1, 0, 64, 128)].concat()),
            ),
            ev(id::CH_NEW, Value::U16(0)),
            ev(id::CH_TYPE, Value::U8(0)),
            ev(id::CH_NAME_OLD, utf16("Kick")),
            ev(id::SAMPLE_PATH, utf16("kick.wav")),
            ev(id::CH_VOL_WORD, Value::U16(5000)),
            ev(id::CH_PAN_WORD, Value::U16(6400)),
            ev(id::CH_TARGET_BYTE, Value::U8(1)),
            ev(id::CH_NEW, Value::U16(1)),
            ev(id::CH_TYPE, Value::U8(2)),
            ev(id::PLUGIN_NAME, utf16("Sytrus")),
            ev(id::DISPLAY_NAME, utf16("Pad Strings")),
            ev(id::CH_COLOR, Value::U32(0x0000_00FF)),
            ev(
                id::CH_LEVELS,
                Value::var(
                    [0i32, 12800, 0]
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<_>>(),
                ),
            ),
            ev(
                id::PLAYLIST,
                Value::var(
                    [
                        old_item(0, 1, 288, (-1.0, -1.0)),
                        old_item(288, 1, 144, (48.0, 192.0)),
                    ]
                    .concat(),
                ),
            ),
            ev(id::MX_FLAGS, Value::var(vec![0; 12])),
            ev(id::MX_OUTPUT, Value::U32(0)),
            ev(id::MX_FLAGS, Value::var(vec![0; 12])),
            ev(id::PLUGIN_NAME, utf16("Fruity Reeverb 2")),
            ev(id::PLUGIN_STATE, Value::var(Vec::new())),
            ev(id::MX_SLOT, Value::U16(0)),
            ev(id::PLUGIN_NAME, utf16("Gross Beat")),
            ev(id::MX_SLOT, Value::U16(1)),
            ev(id::MX_OUTPUT, Value::U32(0)),
        ],
    );
    assert!(check_alignment(&FlpFile::parse(&bytes).unwrap()).is_empty());
    let imported = import(&bytes, factory()).unwrap();
    let song = &imported.song;
    assert_eq!(imported.version, "12.5.1.165");
    assert_eq!((song.title.as_str(), song.tempo_bpm), ("Old Song", 140.5));
    assert_eq!(
        song.time_sig,
        TimeSig {
            subdivision: 4,
            beats_per_bar: 3
        }
    );
    let names: Vec<_> = song.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["MASTER", "Kick", "Pad Strings"]);
    // Half FL's default volume is −6 dB; FL's 100% (12800) is +2.1 dB; pan centre.
    assert_eq!(song.channels[1].params.0[..2], [level_of(5000.0), 0.5]);
    assert!(song.channels[1].params.0[0] < 0.8531 && song.channels[2].params.0[0] > 0.8531);
    assert!(song.channels[2].hue.abs() < 1e-6, "red");
    // The pattern's notes on each channel, at the playlist's places: 96 PPQ to 128, a step note a sixteenth, FL
    // velocity ×2. The second clip shows from half a beat in (its f32 window), for 1.5 beats.
    assert_eq!(
        notes(song, 1),
        [vec![(0, 60, 0.5, 200)], vec![(0, 60, 0.5, 200)]]
    );
    assert_eq!(
        notes(song, 2),
        [vec![(128, 64, 0.25, 254)], vec![(128, 64, 0.25, 254)]]
    );
    let clips = &song.channels[1].lanes[0].clips;
    let shape = |c: &crate::song::Clip| {
        (
            c.start_tick,
            c.visible_len_beats,
            c.loop_len_beats,
            c.offset_beats,
        )
    };
    assert_eq!(
        clips.iter().map(shape).collect::<Vec<_>>(),
        [(0, 3.0, 3.0, 0.0), (384, 1.5, 3.0, 0.5)]
    );
    // The Sampler's sample is the caller's to find; Sytrus plays our closest sound by its channel's name.
    assert_eq!(
        imported.samples,
        [SampleRef {
            channel: 1,
            path: "kick.wav".into(),
            root: 60,
            audio: false,
            reverse: false,
            zone: None
        }]
    );
    assert_eq!(
        song.channels[2].kind,
        ChannelKind::Synth(SynthKind::SuperSaw)
    );
    // Insert 1's reverb comes along as Lemon Reverb, at its defaults (its state is empty); Gross Beat has no
    // counterpart.
    assert!(
        song.channels[1]
            .rack
            .modules
            .iter()
            .any(|m| m.type_id == honeydew_audio::lemon::REVERB)
    );
    assert_eq!(
        imported.notices,
        [
            "Pad Strings: Sytrus replaced by Warm Blanket",
            "Kick: Fruity Reeverb 2 as WL Reverb at its default settings",
            "Kick: Gross Beat as WL Beat Bender, its settings can't be read"
        ]
    );
}

/// WL Studio: the mixer comes along as it is. An insert that several channels or other inserts play into is a send channel
/// with its effects once; one that a single channel plays through is that channel's own.
#[test]
fn a_projects_mixer_becomes_send_channels() {
    let insert = |name: &str, on: bool, effect: Option<&str>, routes: &[u8]| {
        let mut flags = vec![0; 12];
        flags[4] = if on { 12 } else { 4 };
        let mut events = vec![
            ev(id::MX_NAME, utf16(name)),
            ev(id::MX_FLAGS, Value::var(flags)),
        ];
        if let Some(effect) = effect {
            events.push(ev(id::PLUGIN_NAME, utf16(effect)));
            events.push(ev(id::PLUGIN_STATE, Value::var(Vec::new())));
        }
        events.push(ev(id::MX_SLOT, Value::U16(0)));
        events.push(ev(id::MX_ROUTES, Value::var(routes.to_vec())));
        events.push(ev(id::MX_OUTPUT, Value::U32(0)));
        events
    };
    let channel = |n: u16, name: &str, to: u16| {
        vec![
            ev(id::CH_NEW, Value::U16(n)),
            ev(id::CH_TYPE, Value::U8(0)),
            ev(id::DISPLAY_NAME, utf16(name)),
            ev(id::CH_TARGET, Value::U16(to)),
        ]
    };
    // Kick and Snare on Drums; Drums, and Lead on its own, into Bus; Lead keys Drums too, at no level. Spare is unused.
    let param = |insert: u16, id: u16, v: i32| {
        let word = 0x7000 + insert * 64;
        let words = [
            &0u32.to_le_bytes()[..],
            &id.to_le_bytes(),
            &word.to_le_bytes(),
        ]
        .concat();
        [words, v.to_le_bytes().to_vec()].concat()
    };
    let params = [
        param(0, 0x1FC0, 12_800),
        param(1, 0x1FC0, 6_400),
        param(2, 0x2001, 0),
        param(2, 0x2003, 6_400),
    ];
    let bytes = flp(
        96,
        [
            vec![ev(id::VERSION, Value::var(b"25.1.0.1\0".to_vec()))],
            channel(0, "Kick", 1),
            channel(1, "Snare", 1),
            channel(2, "Lead", 2),
            insert("Master", true, None, &[]),
            insert("Drums", true, Some("Fruity Reeverb 2"), &[0, 0, 0, 1]),
            insert("Lead", false, Some("Fruity Chorus"), &[1, 1, 0, 1]),
            insert("Bus", true, Some("Fruity Limiter"), &[1]),
            insert("Spare", true, Some("Fruity Limiter"), &[1]),
            vec![ev(id::MX_PARAMS, Value::var(params.concat()))],
        ]
        .concat(),
    );
    let song = import(&bytes, factory()).unwrap().song;
    let names: Vec<_> = song.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["MASTER", "Kick", "Snare", "Lead", "Drums", "Bus"]);
    let effects = |c: usize| {
        let modules = song.channels[c].rack.modules.iter();
        let instrument = SynthKind::DwSampler.type_id();
        modules.filter(|m| m.type_id != instrument).count()
    };
    let counts: Vec<usize> = (0..6).map(effects).collect();
    assert_eq!(counts, [0, 0, 0, 1, 1, 1]);
    let id = |c: usize| song.channels[c].id;
    let sends = |c: usize| -> Vec<(i32, f32)> {
        let sends = song.channels[c].file.sends.iter();
        sends.map(|s| (s.target_channel_id, s.level)).collect()
    };
    let (full, half) = (level_of(10_000.0), song.channels[4].params.0[0]);
    assert_eq!(sends(1), [(id(4), 0.8531)]);
    assert_eq!(sends(2), [(id(4), 0.8531)]);
    let [(0, a), (bus, b)] = sends(3)[..] else {
        panic!("{:?}", sends(3));
    };
    assert!(a == full && bus == id(5) && (b - half).abs() < 1e-3);
    assert_eq!(sends(4), [(id(5), full)]);
    assert_eq!(sends(5), [(0, full)]);
    // The insert's fader is its channel's, and what is off there is muted.
    assert!(half < 0.8);
    let muted: Vec<bool> = song.channels.iter().map(|c| c.params.0[2] >= 0.5).collect();
    assert_eq!(muted, [false, false, false, true, false, false]);
    assert_eq!(song.channels[1].output_bus, song.channels[4].bus_id);
}

#[test]
fn an_exported_song_passes_the_alignment_checks_and_reads_back() {
    let mut song = Song {
        tempo_bpm: 128.0,
        ..Song::default()
    };
    song.add_channel(ChannelKind::Synth(SynthKind::ThreeXOsc));
    song.channels[1].name = "Lead".into();
    let osc = &mut song.channels[1].rack.modules[0].params;
    for (k, v) in [(1, 0.5), (13, 0.75), (19, 0.25), (22, 0.5), (111, 0.5)] {
        osc[k] = v;
    }
    let lead = song.channels[1].lanes[0].add_clip(512, 4.0);
    lead.visible_len_beats = 8.0;
    lead.events = vec![
        SongEvent::Note {
            pos: 0,
            len_beats: 1.0,
            key: 60,
            velocity: 204,
            pan: 127,
            slide: false,
        },
        SongEvent::Note {
            pos: 256,
            len_beats: 0.5,
            key: 67,
            velocity: 100,
            pan: 127,
            slide: true,
        },
    ];
    song.add_channel(ChannelKind::Drums);
    song.channels[2].name = "Beat".into();
    song.channels[2].drum_kit = Some(DrumKit::default_kit());
    let hit = |pos, pad| SongEvent::Drum {
        pos,
        len_beats: 0.25,
        pad,
        velocity: 200,
        pan: 127,
        value: 0x7FFF,
        repeat: 0,
    };
    song.channels[2].lanes[0].add_clip(0, 4.0).events = vec![hit(0, 0), hit(128, 1)];
    song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
    song.channels[3].name = "Silent".into();
    song.channels[3].lanes[0].add_clip(0, 4.0).events = vec![SongEvent::Note {
        pos: 0,
        len_beats: 1.0,
        key: 48,
        velocity: 204,
        pan: 127,
        slide: false,
    }];
    let mut cache = crate::sample_cache::SampleCache::default();
    cache.load(&song, &|_| None);
    let out = export::export(&song, &cache, &[]);
    assert!(check_alignment(&FlpFile::parse(&out.flp).unwrap()).is_empty());
    assert_eq!(
        out.samples
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>(),
        ["Beat Kick.wav", "Beat Snare.wav", "Silent.wav"]
    );
    // MiniSynth has none: a Sampler of one note of it.
    assert_eq!(
        out.notices,
        ["Silent: MiniSynth has no .flp counterpart, exported as a sample of one note"]
    );

    let back = import(&out.flp, factory()).unwrap();
    let names: Vec<_> = back.song.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["MASTER", "Lead", "Beat Kick", "Beat Snare", "Silent"]
    );
    assert_eq!(back.song.tempo_bpm, 128.0);
    // 3x Osc's oscillators and filter come back through the `.fst` import.
    let lead = &back.song.channels[1];
    assert_eq!(lead.kind, ChannelKind::Synth(SynthKind::ThreeXOsc));
    for k in [1, 13, 19, 22, 111] {
        assert!(
            (lead.rack.modules[0].params[k] - song.channels[1].rack.modules[0].params[k]).abs()
                < 0.01,
            "{k}"
        );
    }
    // The loop is unrolled over the visible length; keys, lengths, velocities and the slide survive.
    let clip = &lead.lanes[0].clips[0];
    assert_eq!((clip.start_tick, clip.visible_len_beats), (512, 8.0));
    assert_eq!(
        notes(&back.song, 1),
        [vec![
            (0, 60, 1.0, 204),
            (256, 67, 0.5, 100),
            (512, 60, 1.0, 204),
            (768, 67, 0.5, 100)
        ]]
    );
    assert!(matches!(
        clip.events[1],
        SongEvent::Note { slide: true, .. }
    ));
    // Each pad plays from its own Sampler at C5.
    assert_eq!(notes(&back.song, 2), [vec![(0, 60, 0.25, 200)]]);
    assert_eq!(notes(&back.song, 3), [vec![(128, 60, 0.25, 200)]]);
    let paths: Vec<_> = back.samples.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(paths, ["Beat Kick.wav", "Beat Snare.wav", "Silent.wav"]);
    assert_eq!(back.song.channels[4].lanes[0].kind, LaneKind::Notes);
}

/// A note record that slides.
fn slide(pos: u32, channel: u16, len: u32, key: u16, velocity: u8) -> Vec<u8> {
    let mut r = note(pos, channel, len, key, velocity);
    r[4..6].copy_from_slice(&0x4008u16.to_le_bytes());
    r
}

/// The reported FLP to FLM fault: a channel whose name or missing sample sounds like a drum became a Drums channel. It
/// stays a DW Sampler with its keys and slides, also after an FLM round trip; only a drum machine becomes a kit.
#[test]
fn a_drum_like_name_never_turns_a_notes_channel_into_drums() {
    let names = ["Kick", "Perc Lead", "Beat", "808 Snare", "Drums", "Slicex"];
    let mut events = vec![
        ev(id::VERSION, Value::var(b"21.0.3.3517\0".to_vec())),
        ev(id::TEMPO, Value::U32(140_000)),
        ev(id::PAT_NEW, Value::U16(1)),
    ];
    let count = names.len() as u16;
    let all: Vec<u8> = (0..=count)
        .flat_map(|c| [note(0, c, 96, 60, 100), slide(48, c, 48, 67, 100)].concat())
        .collect();
    events.push(ev(id::PAT_NOTES, Value::var(all)));
    for (i, name) in names.iter().enumerate() {
        events.push(ev(id::CH_NEW, Value::U16(i as u16)));
        // Empty Samplers and plugins we do not have, in turn.
        let plugin = i % 2 == 1;
        events.push(ev(id::CH_TYPE, Value::U8(if plugin { 2 } else { 0 })));
        if plugin {
            events.push(ev(id::PLUGIN_NAME, utf16("Slicex")));
        }
        events.push(ev(id::DISPLAY_NAME, utf16(name)));
    }
    events.push(ev(id::CH_NEW, Value::U16(count)));
    events.push(ev(id::CH_TYPE, Value::U8(2)));
    events.push(ev(id::PLUGIN_NAME, utf16("FPC")));
    events.push(ev(id::DISPLAY_NAME, utf16("My kit")));
    let song = import(&flp(96, events), factory()).unwrap().song;
    let again = crate::flm::read(&crate::flm::write(&song).unwrap()).unwrap();
    for song in [&song, &again] {
        for (i, name) in names.iter().enumerate() {
            let channel = &song.channels[i + 1];
            assert!(matches!(channel.kind, ChannelKind::Synth(_)), "{name}");
            assert!(channel.drum_kit.is_none(), "{name}");
            let events = &channel.lanes[0].clips[0].events;
            assert!(
                matches!(
                    events[0],
                    SongEvent::Note {
                        key: 60,
                        slide: false,
                        ..
                    }
                ) && matches!(
                    events[1],
                    SongEvent::Note {
                        key: 67,
                        slide: true,
                        ..
                    }
                ),
                "{name}: {events:?}"
            );
        }
        assert_eq!(song.channels[names.len() + 1].kind, ChannelKind::Drums);
    }
}

#[test]
fn tempo_and_pitch_automation_clips_import() {
    // Two points a beat apart, 0.25 then 0.75.
    let points = |channel: u16| {
        let mut d = vec![0u8; 17];
        d.extend(2u32.to_le_bytes());
        for (delta, value) in [(0.0f64, 0.25f64), (1.0, 0.75)] {
            d.extend(delta.to_le_bytes());
            d.extend(value.to_le_bytes());
            d.extend([0; 8]);
        }
        [
            ev(id::CH_NEW, Value::U16(channel)),
            ev(id::CH_TYPE, Value::U8(5)),
            ev(id::AUTO_DATA, Value::var(d)),
        ]
    };
    let link = |channel: u16, target: u32| {
        let mut d = vec![0u8; 20];
        d[2..4].copy_from_slice(&channel.to_le_bytes());
        d[8..12].copy_from_slice(&target.to_le_bytes());
        ev(id::AUTO_LINK, Value::var(d))
    };
    let clip = |channel: u16| {
        let mut r = old_item(0, 0, 192, (-1.0, -1.0));
        r[6..8].copy_from_slice(&channel.to_le_bytes());
        r
    };
    let mut events = vec![
        ev(id::VERSION, Value::var(b"20.8.4.2576\0".to_vec())),
        ev(id::TEMPO, Value::U32(140_000)),
        ev(id::CH_NEW, Value::U16(0)),
        ev(id::CH_TYPE, Value::U8(0)),
        ev(id::DISPLAY_NAME, utf16("Lead")),
    ];
    events.extend(points(1));
    events.extend(points(2));
    events.extend([link(1, 0x4000_0005), link(2, 4)]);
    events.push(ev(id::PLAYLIST, Value::var([clip(1), clip(2)].concat())));
    let song = import(&flp(96, events), factory()).unwrap().song;
    let values = |channel: usize, target| {
        let lane = (song.channels[channel].lanes.iter())
            .find(|l| l.target == Some(target))
            .expect("the lane");
        crate::song::points::points(&lane.clips[0], crate::song::points::PointKey::Automation)
            .iter()
            .map(|p| (p.tick, f32::from(p.value) / 65535.0))
            .collect::<Vec<_>>()
    };
    let tempo = values(0, crate::song::TEMPO_TARGET);
    assert_eq!(tempo.iter().map(|t| t.0).collect::<Vec<_>>(), [0, 128]);
    for ((_, v), bpm) in tempo.iter().zip([138.0, 394.0]) {
        assert!((crate::song::automated_tempo(*v) - bpm).abs() < 0.02);
    }
    let pitch = values(1, crate::song::AutomationTarget::PITCH_BEND);
    assert!((pitch[0].1 - 0.25).abs() < 1e-4 && (pitch[1].1 - 0.75).abs() < 1e-4);
}

/// A tempo clip's points run between its Min and Max, kept in its channel's levels: FL's own span 60 to 180 BPM. Cut on
/// its left, it starts at the tempo its line has there.
#[test]
fn a_tempo_clip_keeps_its_min_and_max() {
    let at = |bpm: f64| ((bpm - 10.0) / 512.0 * 12800.0) as i32;
    let import_with = |window: (f32, f32), len: u32| {
        let mut data = vec![0u8; 17];
        data.extend(3u32.to_le_bytes());
        for (delta, value) in [(0.0f64, 0.0f64), (2.0, 1.0), (2.0, 0.5)] {
            data.extend(delta.to_le_bytes());
            data.extend(value.to_le_bytes());
            data.extend([0; 8]);
        }
        let mut levels = vec![0u8; 24];
        levels[..4].copy_from_slice(&at(60.0).to_le_bytes());
        levels[4..8].copy_from_slice(&at(180.0).to_le_bytes());
        let mut link = vec![0u8; 20];
        link[2..4].copy_from_slice(&1u16.to_le_bytes());
        link[8..12].copy_from_slice(&0x4000_0005u32.to_le_bytes());
        let mut clip = old_item(0, 0, len, window);
        clip[6..8].copy_from_slice(&1u16.to_le_bytes());
        let events = vec![
            ev(id::VERSION, Value::var(b"20.8.4.2576\0".to_vec())),
            ev(id::TEMPO, Value::U32(140_000)),
            ev(id::CH_NEW, Value::U16(0)),
            ev(id::CH_TYPE, Value::U8(0)),
            ev(id::CH_NEW, Value::U16(1)),
            ev(id::CH_TYPE, Value::U8(5)),
            ev(id::CH_LEVELS, Value::var(levels)),
            ev(id::AUTO_DATA, Value::var(data)),
            ev(id::AUTO_LINK, Value::var(link)),
            ev(id::PLAYLIST, Value::var(clip)),
        ];
        let song = import(&flp(96, events), factory()).unwrap().song;
        let lane = (song.channels[0].lanes.iter())
            .find(|l| l.target == Some(crate::song::TEMPO_TARGET))
            .expect("the tempo lane");
        crate::song::points::points(&lane.clips[0], crate::song::points::PointKey::Automation)
            .iter()
            .map(|p| {
                (
                    p.tick,
                    crate::song::automated_tempo(f32::from(p.value) / 65535.0),
                )
            })
            .collect::<Vec<_>>()
    };
    let near = |got: Vec<(u32, f64)>, want: &[(u32, f64)]| {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(g.0 == w.0 && (g.1 - w.1).abs() < 0.1, "{got:?}");
        }
    };
    near(
        import_with((-1.0, -1.0), 384),
        &[(0, 60.0), (256, 180.0), (512, 120.0)],
    );
    // From its second beat on: a beat in, the line is at 120.
    near(
        import_with((1.0, 4.0), 384),
        &[(0, 120.0), (128, 180.0), (384, 120.0)],
    );
    // Cut on its right a beat into its line: it runs up to there, and ends on the value it has there.
    near(import_with((0.0, 1.0), 96), &[(0, 60.0), (128, 120.0)]);
}

/// WL Studio: a segment FL holds (mode 2 of the point it leads to) stays at its first value up to that point.
#[test]
fn a_held_automation_segment_is_no_ramp() {
    let mut data = vec![0u8; 17];
    data.extend(3u32.to_le_bytes());
    for (delta, value, mode) in [
        (0.0f64, 0.0f64, 0u32),
        (2.0, 1.0, 0xFF00_0002),
        (2.0, 0.0, 0),
    ] {
        data.extend(delta.to_le_bytes());
        data.extend(value.to_le_bytes());
        data.extend((-0.5f32).to_le_bytes());
        data.extend(mode.to_le_bytes());
    }
    let points = super::import::auto_points(&data).unwrap();
    use honeydew_audio::automation::{Shape, ShapeKind};
    let hold = Shape {
        kind: ShapeKind::Square,
        tension: 100,
    };
    let line = Shape::default();
    assert_eq!(
        points,
        [(0.0, 0.0, hold), (2.0, 1.0, line), (4.0, 0.0, line)]
    );
}

/// An automation clip of two points a beat apart, 0.25 then 0.75, linked to `target`, and its playlist item.
fn moved(channel: u16, target: u32) -> (Vec<Event>, Vec<u8>) {
    let mut d = vec![0u8; 17];
    d.extend(2u32.to_le_bytes());
    for (delta, value) in [(0.0f64, 0.25f64), (1.0, 0.75)] {
        d.extend(delta.to_le_bytes());
        d.extend(value.to_le_bytes());
        d.extend([0; 8]);
    }
    let mut link = vec![0u8; 20];
    link[2..4].copy_from_slice(&channel.to_le_bytes());
    link[8..12].copy_from_slice(&target.to_le_bytes());
    let events = vec![
        ev(id::CH_NEW, Value::U16(channel)),
        ev(id::CH_TYPE, Value::U8(5)),
        ev(id::AUTO_DATA, Value::var(d)),
        ev(id::AUTO_LINK, Value::var(link)),
    ];
    let mut item = old_item(0, 0, 192, (-1.0, -1.0));
    item[6..8].copy_from_slice(&channel.to_le_bytes());
    (events, item)
}

/// The main pitch and its clip; a slot's mix and its plugin's param; an insert's fader; a reversed sample.
#[test]
fn pitch_slots_and_reverse_come_along() {
    let mut events = vec![
        ev(id::VERSION, Value::var(b"20.8.4.2576\0".to_vec())),
        ev(id::TEMPO, Value::U32(140_000)),
        ev(id::MAIN_PITCH, Value::U16((-300i16) as u16)),
        ev(id::CH_NEW, Value::U16(0)),
        ev(id::CH_TYPE, Value::U8(0)),
        ev(id::CH_TARGET, Value::U16(1)),
        ev(id::DISPLAY_NAME, utf16("Crash")),
        ev(id::SAMPLE_PATH, utf16("C:\\x\\crash.wav")),
        ev(id::CH_FX_FLAGS, Value::U16(2)),
    ];
    let slot = 0x2000 + 64;
    let targets = [
        0x4000_0002,
        (slot + 3) << 16 | 0x1F01,
        (slot + 3) << 16 | 0x8001,
        (slot + 4) << 16 | 0x8000,
        slot << 16 | 0x1FC0,
    ];
    let mut items = Vec::new();
    for (k, target) in targets.into_iter().enumerate() {
        let (more, item) = moved(k as u16 + 1, target);
        events.extend(more);
        items.extend(item);
    }
    events.push(ev(id::PLAYLIST, Value::var(items)));
    let window = |insert: i32, slot: u16| {
        let mut r = vec![0u8; 52];
        r[..4].copy_from_slice(&insert.to_le_bytes());
        r[4..6].copy_from_slice(&slot.to_le_bytes());
        r[16..20].copy_from_slice(&0x100u32.to_le_bytes());
        ev(id::PLUGIN_REC, Value::var(r))
    };
    let ints = |v: &[i32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    events.push(ev(id::MX_FLAGS, Value::var(vec![0; 12])));
    for (at, name, state) in [
        (3, "Fruity Balance", ints(&[0, 256])),
        (4, "Gross Beat", Vec::new()),
    ] {
        events.extend([
            ev(id::PLUGIN_NAME, utf16(name)),
            window(1, at),
            ev(id::PLUGIN_STATE, Value::var(state)),
            ev(id::MX_SLOT, Value::U16(at)),
        ]);
    }
    let got = import(&flp(96, events), factory()).unwrap();
    assert!(got.samples[0].reverse, "{:?}", got.samples);
    let song = got.song;
    let pitch = crate::song::master_semitones(song.channels[0].params.0[4]);
    assert!((pitch + 3.0).abs() < 1e-4, "{pitch}");
    let rack = &song.channels[1].rack.modules;
    let named = |name: &str| {
        let found = rack
            .iter()
            .find(|m| m.file.plugin.as_ref().is_some_and(|p| p.name == name));
        found.unwrap_or_else(|| panic!("no {name}")).instance_id
    };
    let first = |channel: usize, instance_id: i32, param: i32| {
        let target = crate::song::AutomationTarget { instance_id, param };
        let lane = (song.channels[channel].lanes.iter()).find(|l| l.target == Some(target));
        let lane = lane.unwrap_or_else(|| panic!("no lane of {target:?}"));
        let key = crate::song::points::PointKey::Automation;
        let points = crate::song::points::points(&lane.clips[0], key);
        [0, 1].map(|k| f32::from(points[k].value) / 65535.0)
    };
    let near = |got: [f32; 2], want: [f32; 2]| {
        assert!(
            (got[0] - want[0]).abs() < 1e-3 && (got[1] - want[1]).abs() < 1e-3,
            "{got:?}"
        );
    };
    near(first(0, 0, 4), [0.25, 0.75]);
    let (balance, bender) = (named("Balance"), named("WL Beat Bender"));
    near(
        first(1, balance, crate::song::AutomationTarget::MIX),
        [0.25, 0.75],
    );
    near(first(1, balance, 2), [0.25, 0.75]);
    // Slot 9.75 of 36 is slot 45.75 of ours.
    near(
        first(1, bender, 1),
        [(36.0 + 8.75) / 71.0, (36.0 + 26.25) / 71.0],
    );
    let level =
        |v: f64| super::import::level_of(10_000.0 * 10f64.powf(57.8 * (v / 0.8).log10() / 20.0));
    near(first(1, 0, 0), [level(0.25), level(0.75)]);
}

/// The song's pitch and a reversed clip go out and come back.
#[test]
fn pitch_and_reverse_go_out_too() {
    let mut song = crate::song::Song::default();
    song.channels[0].params.0[4] = crate::song::master_pitch_value(-7.0);
    song.add_channel(ChannelKind::AudioClip);
    let c = song.channels.len() - 1;
    let slot = crate::song::SamplerSlot {
        file: crate::song::SlotFileState {
            reverse: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let lane = &mut song.channels[c].lanes[0];
    lane.add_clip(0, 4.0).file.sample = Some(Box::new(slot));
    let cache = crate::sample_cache::SampleCache::default();
    let out = export::export(&song, &cache, &[]).flp;
    let flags = ev(id::CH_FX_FLAGS, Value::U16(2));
    let mut bytes = Vec::new();
    flags.encode_into(&mut bytes);
    assert!(out.windows(bytes.len()).any(|w| w == bytes));
    let back = import(&out, factory()).unwrap().song;
    let pitch = crate::song::master_semitones(back.channels[0].params.0[4]);
    assert!((pitch + 7.0).abs() < 1e-3, "{pitch}");
}
