//! Kontakt instruments ([`honeydew_audio::nki`]): each of the formats, and hostile bytes.

use honeydew_audio::nki::{NkiError, parse};
use honeydew_audio::sfz::{FilterShape, LoopMode, Trigger};

/// An instrument of Kontakt 6.8 without samples of its own beside it: ConvertWithMoss's template (LGPL-3.0, Jürgen
/// Moßgraber).
const CONTAINER: &[u8] = include_bytes!("fixtures/kontakt-6.8.nki");

fn kontakt2(xml: &str) -> Vec<u8> {
    let mut bytes = vec![0x12, 0x90, 0xA8, 0x7F];
    bytes.resize(170, 0);
    bytes[8..10].copy_from_slice(&0x100u16.to_le_bytes());
    bytes.extend(miniz_oxide::deflate::compress_to_vec_zlib(
        xml.as_bytes(),
        6,
    ));
    bytes.extend(b"\xAE\xE1\x0E\xB0<soundinfo/>");
    bytes
}

const XML: &str = r#"<?xml version="1.0"?>
<K2_Container index="0" type="single_program"><Parameters><V name="volume" value="0.5"/></Parameters><Programs>
<K2_Program index="0" name="Bells &amp; Keys" version="0.60"><Parameters>
<V name="volume" value="0.5"/><V name="pan" value="0"/><V name="tune" value="1"/><V name="transpose" value="0"/>
<V name="defaultKeyKeySwitch" value="-1"/></Parameters>
<Polyphony><VoiceGroup index="1"><V name="maxNumVoices" value="1"/></VoiceGroup></Polyphony>
<Groups>
<K2_Group index="0" name="Soft"><Parameters><V name="volume" value="1"/><V name="tune" value="2"/>
<V name="keyTracking" value="yes"/><V name="voiceGroup" value="1"/></Parameters>
<GroupStart><StartCriteria index="0"><V name="mode" value="cycle_round_robin"/><V name="cycleClass" value="1"/></StartCriteria></GroupStart>
<GroupInsertFX><K2_Effect index="0"><V name="bypass" value="no"/><Filter type="lp2pole"><V name="cutoff" value="0.5"/>
<V name="resonance" value="0.25"/></Filter></K2_Effect></GroupInsertFX>
<IntModulators><K2_IntMod index="0"><Targets><Target index="0"><V name="target" value="volume"/>
<V name="intensity" value="1"/></Target></Targets><V name="bypass" value="no"/><Envelope type="ahdsr">
<V name="attack" value="10"/><V name="hold" value="0"/><V name="decay" value="500"/><V name="sustain" value="0.5"/>
<V name="release" value="250"/></Envelope></K2_IntMod></IntModulators>
<ExtModulators><K2_ExtMod index="0"><V name="source" value="velocity"/><Targets><Target index="0">
<V name="target" value="volume"/><V name="intensity" value="0.8"/></Target></Targets></K2_ExtMod></ExtModulators></K2_Group>
<K2_Group index="1" name="Off"><Parameters><V name="muted" value="yes"/></Parameters></K2_Group>
<K2_Group index="2" name="Up"><Parameters><V name="releaseTrigger" value="yes"/></Parameters></K2_Group>
</Groups><Zones>
<K2_Zone index="0" groupIdx="0"><Parameters><V name="sampleStart" value="12"/><V name="sampleEnd" value="0"/>
<V name="lowVelocity" value="1"/><V name="highVelocity" value="90"/><V name="lowKey" value="48"/><V name="highKey" value="60"/>
<V name="fadeHighVelo" value="10"/><V name="rootKey" value="55"/><V name="zoneVolume" value="1"/><V name="zonePan" value="-0.5"/>
<V name="zoneTune" value="1"/></Parameters><Loops><Loop index="0"><V name="loopStart" value="100"/>
<V name="loopLength" value="50"/><V name="mode" value="until_release"/></Loop></Loops>
<Sample><V name="file_ex2" value="@d007SamplesF-0001011000B%00e4ll G3.ncw"/></Sample></K2_Zone>
<K2_Zone index="1" groupIdx="1"><Sample><V name="file_ex2" value="x.wav"/></Sample></K2_Zone>
<K2_Zone index="2" groupIdx="2"><Sample><V name="file_ex2" value="@v002C:d003Lib@"/></Sample></K2_Zone>
<K2_Zone index="3" groupIdx="2"><Sample><V name="file_ex2" value="Samples\up.wav"/></Sample></K2_Zone>
</Zones></K2_Program></Programs></K2_Container>"#;

#[test]
fn a_kontakt_2_instrument_maps_its_zones() {
    let nki = parse(&kontakt2(XML)).unwrap();
    assert_eq!(nki.name, "Bells & Keys");
    // Not the muted group's zone, nor the one whose path is broken.
    assert_eq!(nki.regions.len(), 2);
    let r = &nki.regions[0];
    assert_eq!(r.sample, "Samples/Bäll G3.ncw");
    assert_eq!((r.keys, r.vels, r.pitch_keycenter), ([48, 60], [1, 90], 55));
    assert_eq!((r.offset, r.end), (12, None));
    assert_eq!((r.xfin, r.xfout), ([0, 0], [80, 90]));
    assert_eq!((r.tune, r.pan), (1200.0, -50.0));
    assert!((r.volume + 6.02).abs() < 0.01, "{}", r.volume);
    assert_eq!(r.loop_mode, Some(LoopMode::Sustain));
    assert_eq!((r.loop_start, r.loop_end), (Some(100), Some(149)));
    assert_eq!(r.ampeg, [0.0, 0.01, 0.0, 0.5, 50.0, 0.25]);
    assert_eq!((r.seq_length, r.seq_position), (2, 2));
    assert_eq!((r.group, r.off_by), (2, Some(2)));
    assert!((r.amp_veltrack - 80.0).abs() < 1e-3);
    assert_eq!(r.fil_type, Some((FilterShape::LowPass, 2)));
    assert_eq!((r.cutoff, r.resonance), (Some(1200.0), 6.0));
    let up = &nki.regions[1];
    assert_eq!(
        (up.sample.as_str(), up.trigger),
        ("Samples/up.wav", Trigger::Release)
    );
}

#[test]
fn a_librarys_locked_samples_are_said_to_be() {
    let xml = XML.replace("@d007SamplesF", "@m003Libd007SamplesF");
    let xml = xml.replace("Samples\\up.wav", "@m003LibF-0001006000up.wav");
    assert_eq!(parse(&kontakt2(&xml)).unwrap_err(), NkiError::Protected);
    assert_eq!(parse(b"RIFF....WAVE....").unwrap_err(), NkiError::Unknown);
    assert_eq!(parse(b"").unwrap_err(), NkiError::Unknown);
}

#[test]
fn a_container_instrument_is_read() {
    let nki = parse(CONTAINER).unwrap();
    assert_eq!(nki.name, "FM8 Jam");
    assert!(!nki.regions.is_empty());
    for r in &nki.regions {
        // The sample's name tells its key ("FM8 Jam_ms0_071_h3.wav").
        let key = r.sample.strip_prefix("FM8 Jam Samples/FM8 Jam_ms0_");
        let key: u8 = key.unwrap()[..3].parse().unwrap();
        assert_eq!(r.pitch_keycenter as u8, key, "{}", r.sample);
        assert!(r.keys[0] as u8 <= key && key <= r.keys[1] as u8);
        assert!((r.amp_veltrack - 39.37).abs() < 0.01);
    }
}

/// Cut short and with bytes changed, nothing panics.
#[test]
fn hostile_instruments_never_panic() {
    for whole in [kontakt2(XML), CONTAINER.to_vec()] {
        for cut in (0..whole.len()).step_by(7) {
            let _ = parse(&whole[..cut]);
        }
        let mut seed = 7u32;
        for _ in 0..4000 {
            let mut bytes = whole.clone();
            for _ in 0..3 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (seed >> 8) as usize % bytes.len();
                bytes[at] = seed as u8;
            }
            let _ = parse(&bytes);
        }
    }
}
