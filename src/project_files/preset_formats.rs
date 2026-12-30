//! The presets plugins keep in files of their own (WL Studio), which no plugin format tells a host of: FabFilter's
//! `.ffp`, Valhalla's `.vpreset`, Vital's `.vital`, Surge XT's `.fxp` and any plugin's whose files hold what its saved state
//! does. Such a file is put into the state the running plugin gives, in the place of what the state holds, and the plugin
//! loads that: so a preset needs neither the plugin's window nor a word from the plugin. And where such files are on a
//! system ([`found`]).

/// The extensions of these files, beside `.vstpreset`, `.fxp` and `.fxb`.
pub const EXTS: [&str; 4] = ["ffp", "vpreset", "vital", "preset"];

fn le(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn be(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The state `now` of a plugin of `format`, as it saves it, with `preset` in the place of what it holds; `None` where the
/// preset is no such plugin's, or of a kind not known.
/// `like` gives another preset of the plugin's, as new as the plugin, whose names tell where the settings of an older one go.
pub fn adapted(
    format: &str,
    now: &[u8],
    preset: &[u8],
    like: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    // Only one kind needs it.
    let ffp = preset.starts_with(FFP);
    let like = ffp.then(like).flatten().unwrap_or_default();
    wrapped(format, now, preset, &like)
}

/// How a FabFilter preset of text begins.
const FFP: &[u8] = b"[Preset]";

fn wrapped(format: &str, now: &[u8], preset: &[u8], like: &[u8]) -> Option<Vec<u8>> {
    match format {
        "vst3" => {
            // A `.vstpreset` container: a header with the class and where the list of its parts is, the parts, the list.
            let list =
                usize::try_from(i64::from_le_bytes(now.get(40..48)?.try_into().ok()?)).ok()?;
            let mut parts = Vec::new();
            for k in 0..le(now, list + 4)?.min(16) {
                let entry = now.get(list + 8 + 20 * k..list + 28 + 20 * k)?;
                let at = |o: usize| {
                    let v = i64::from_le_bytes(entry[o..o + 8].try_into().ok()?);
                    usize::try_from(v).ok()
                };
                let from = at(4)?;
                let part = now.get(from..from.checked_add(at(12)?)?)?;
                parts.push((entry[..4].to_vec(), part.to_vec()));
            }
            let main = parts.iter_mut().find(|(id, _)| id == b"Comp")?;
            main.1 = part(&main.1, preset, like)?;
            let mut out = now[..48].to_vec();
            let mut entries = Vec::new();
            for (id, part) in &parts {
                entries.extend(id);
                entries.extend((out.len() as i64).to_le_bytes());
                entries.extend((part.len() as i64).to_le_bytes());
                out.extend(part);
            }
            let list = (out.len() as i64).to_le_bytes();
            out[40..48].copy_from_slice(&list);
            out.extend(b"List");
            out.extend((parts.len() as u32).to_le_bytes());
            out.extend(entries);
            Some(out)
        }
        // FL Studio's head of 21 bytes, then the plugin's own chunk.
        "vst2" if now.starts_with(&[0xF7, 0xFF, 0xFF, 0xFF]) && now.get(4)? & 8 != 0 => {
            let chunk = part(now.get(21..)?, preset, like)?;
            let mut out = now[..21].to_vec();
            out[9..13].copy_from_slice(&(chunk.len() as u32).to_le_bytes());
            out.extend(chunk);
            Some(out)
        }
        "clap" => part(now, preset, like),
        _ => None,
    }
}

/// [`adapted`] of the plugin's own bytes.
fn part(now: &[u8], preset: &[u8], like: &[u8]) -> Option<Vec<u8>> {
    // A VST2 bank in a VST3 state, as a plugin that was one first keeps it.
    if now.starts_with(b"VstW") {
        let at = 8 + be(now, 4)?;
        let bank = now.get(at..)?;
        if !bank.starts_with(b"CcnK") || bank.get(8..12)? != b"FBCh" {
            return None;
        }
        let size = be(bank, 156)?;
        let chunk = part(bank.get(160..160 + size)?, preset, like)?;
        let mut out = now[..at + 160].to_vec();
        let len = |n: usize| (n as u32).to_be_bytes();
        out[at + 4..at + 8].copy_from_slice(&len(chunk.len() + 152));
        out[at + 156..at + 160].copy_from_slice(&len(chunk.len()));
        out.extend(chunk);
        out.extend(&bank[160 + size..]);
        return Some(out);
    }
    // JUCE puts something of its own at a VST3 state's end: its bytes, their number, and this word.
    const JUCE: &[u8] = b"JUCEPrivateData";
    if let Some(rest) = now.strip_suffix(JUCE) {
        let size = rest.get(rest.len().checked_sub(8)?..)?;
        let size = usize::try_from(i64::from_le_bytes(size.try_into().ok()?)).ok()?;
        let end = rest.len().checked_sub(8)?.checked_sub(size)?;
        let body = part(&now[..end], preset, like)?;
        return Some([&body, &now[end..]].concat());
    }
    if now.starts_with(b"FFBS") || now.starts_with(b"FabF") {
        return fabfilter(now, preset, like);
    }
    // JUCE's XML: this word, its length, the text and a zero.
    if now.starts_with(b"VC2!") {
        let size = le(now, 4)?;
        let held = std::str::from_utf8(now.get(8..8 + size)?).ok()?;
        let text = std::str::from_utf8(preset).ok()?;
        let text = text.trim_start_matches('\u{feff}').trim();
        if root(held)? != root(text)? {
            return None;
        }
        let mut out = b"VC2!".to_vec();
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(text.as_bytes());
        out.extend(&now[8 + size..]);
        return Some(out);
    }
    // JSON for JSON (Vital), where both hold the same.
    let zeros = now.iter().rev().take_while(|b| **b == 0).count();
    let json = |b: &[u8]| {
        let value = serde_json::from_slice::<serde_json::Value>(b).ok()?;
        Some(value.as_object()?.contains_key("settings"))
    };
    if now.starts_with(b"{") && preset.starts_with(b"{") {
        let same = json(&now[..now.len() - zeros])? == json(preset)?;
        return same.then(|| [preset, &now[now.len() - zeros..]].concat());
    }
    // A VST2 program's own chunk, where it begins as the state does (Surge XT).
    if preset.starts_with(b"CcnK") {
        let (at, size) = match preset.get(8..12)? {
            b"FPCh" => (60, be(preset, 56)?),
            b"FBCh" => (160, be(preset, 156)?),
            _ => return None,
        };
        let chunk = preset.get(at..at + size)?;
        return (now.len() > 8 && chunk.get(..4)? == &now[..4]).then(|| chunk.to_vec());
    }
    None
}

/// The name of an XML text's first element.
fn root(xml: &str) -> Option<&str> {
    let mut rest = xml;
    loop {
        rest = rest.split_once('<')?.1;
        if !rest.starts_with(['?', '!']) {
            return rest.split([' ', '>', '/', '\r', '\n', '\t']).next();
        }
    }
}

/// The settings of a FabFilter preset of text: its plugin's four letters, and each setting's name and value in order.
fn ffp(text: &[u8]) -> Option<(&[u8], Vec<(&str, f32)>)> {
    let text = std::str::from_utf8(text.strip_prefix(FFP)?).ok()?;
    let letters = text.split_once("Signature=")?.1.lines().next()?.trim();
    let lines = text.split_once("[Parameters]")?.1.lines();
    let lines = lines.take_while(|l| !l.starts_with('['));
    let lines = lines.filter_map(|l| l.rsplit_once('='));
    let values: Option<Vec<_>> = lines
        .map(|(name, v)| Some((name, v.trim().parse().ok()?)))
        .collect();
    Some((letters.as_bytes(), values?))
}

/// FabFilter's: the state holds a number, how many settings and each as a float, an older one the preset's name before
/// them; the file the plugin's four letters and the same floats, or a text of `name=value` lines in their order. An
/// older preset lacks settings that came later: `like`'s names tell where its own go, or, with few missing, the new ones
/// are at the end.
fn fabfilter(now: &[u8], preset: &[u8], like: &[u8]) -> Option<Vec<u8>> {
    let at = match now.starts_with(b"FabF") {
        true => 12usize.checked_add(le(now, 8)?)?.checked_add(4)?,
        false => 8,
    };
    let count = le(now, at)?;
    let body = now.get(at + 4..at.checked_add(4)?.checked_add(count.checked_mul(4)?)?)?;
    let after = &now[at + 4 + body.len()..];
    let floats = |b: &[u8]| -> Vec<f32> {
        let words = b.as_chunks::<4>().0.iter();
        words.map(|&w| f32::from_le_bytes(w)).collect()
    };
    let (letters, values) = match ffp(preset) {
        Some((letters, named)) => {
            let newest = ffp(like).filter(|l| l.0 == letters && l.1.len() == count);
            let values = match newest.filter(|_| named.len() < count) {
                Some((_, newest)) => (newest.iter())
                    .map(|(name, start)| {
                        let own = named.iter().find(|(n, _)| n == name);
                        own.map_or(*start, |(_, v)| *v)
                    })
                    .collect(),
                None => named.iter().map(|(_, v)| *v).collect(),
            };
            (letters.to_vec(), values)
        }
        None => {
            // The first ones have no number of settings.
            let n = le(preset, 8).filter(|&n| n > 0 && 12 + 4 * n <= preset.len())?;
            (preset.get(..4)?.to_vec(), floats(&preset[12..12 + 4 * n]))
        }
    };
    // What follows names the plugin, in newer ones where a preset was picked: another's preset of as many settings is none
    // for it.
    let named = after.starts_with(b"FFpr") && after.len() > 16;
    if named && !after.windows(4).any(|w| w == letters) {
        return None;
    }
    let fits = values.len() <= count && values.len() * 20 >= count * 19;
    if !fits || !values.iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut out = now[..at + 4].to_vec();
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    out.extend(&body[4 * values.len()..]);
    out.extend(after);
    Some(out)
}

/// A preset file found, and where it goes below its plugin's folder.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub file: std::path::PathBuf,
    pub to: std::path::PathBuf,
}

/// The letters and digits of a name, in lower case.
#[cfg(not(target_arch = "wasm32"))]
fn plain(name: &str) -> String {
    let kept = name.chars().filter(|c| c.is_alphanumeric());
    kept.flat_map(char::to_lowercase).collect()
}

/// The files of these plugins' presets (name, vendor), for each, in `bases`, the folders where a system's programs keep
/// their files: those in a folder called as the plugin, there or in one called as its vendor. A folder is looked into
/// a few levels deep, and a plugin has a few thousand at most.
#[cfg(not(target_arch = "wasm32"))]
pub fn found(plugins: &[(String, String)], bases: &[std::path::PathBuf]) -> Vec<Vec<Found>> {
    use std::path::{Path, PathBuf};
    const MOST: usize = 4000;
    let folders = |dir: &Path| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        let mut dirs: Vec<_> = (entries.map(|e| e.path())).filter(|p| p.is_dir()).collect();
        dirs.sort();
        dirs
    };
    let name = |p: &Path| plain(&p.file_name().unwrap_or_default().to_string_lossy());
    let vendors: Vec<String> = plugins.iter().map(|(_, v)| plain(v)).collect();
    // Each plugin's name, and without its maker's: `FabFilter Pro-Q 4` keeps its files in `Pro-Q 4`.
    let names: Vec<[String; 2]> = (plugins.iter().zip(&vendors))
        .map(|((n, _), v)| {
            let whole = plain(n);
            let short = whole.strip_prefix(v.as_str()).unwrap_or(&whole).to_owned();
            [whole, short]
        })
        .collect();
    let mut out = vec![Vec::new(); plugins.len()];
    let mut homes: Vec<Vec<PathBuf>> = vec![Vec::new(); plugins.len()];
    // Whether folder `dir` of a maker or a plugin leads anywhere: what is called as neither is not looked into.
    let maker = |n: &str| {
        n.len() >= 3
            && vendors
                .iter()
                .any(|v| v.len() >= 3 && (v.starts_with(n) || n.starts_with(v.as_str())))
    };
    for base in bases {
        let mut level = vec![(base.clone(), 0)];
        while let Some((dir, depth)) = level.pop() {
            for sub in folders(&dir) {
                let n = name(&sub);
                for (k, names) in names.iter().enumerate() {
                    if !n.is_empty() && names.contains(&n) {
                        homes[k].push(sub.clone());
                    }
                }
                let shared = ["vst3presets", "presets", "factory", "user"].contains(&n.as_str());
                if depth < 4 && (shared || maker(&n) || depth > 0 && depth < 2) {
                    level.push((sub, depth + 1));
                }
            }
        }
    }
    for (homes, out) in homes.iter_mut().zip(&mut out) {
        homes.sort();
        homes.dedup();
        // One in another is looked into with it.
        let all = homes.clone();
        homes.retain(|h| !all.iter().any(|o| o != h && h.starts_with(o)));
        for home in homes.iter() {
            let mut level = vec![(home.clone(), 0)];
            while let Some((dir, depth)) = level.pop() {
                if depth < 6 {
                    level.extend(folders(&dir).into_iter().map(|d| (d, depth + 1)));
                }
                let entries = std::fs::read_dir(&dir).into_iter().flatten().flatten();
                for file in entries.map(|e| e.path()) {
                    let ext = file
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or_default();
                    let known = EXTS.iter().chain(&["vstpreset", "fxp", "fxb"]);
                    if !known.clone().any(|e| ext.eq_ignore_ascii_case(e)) || out.len() >= MOST {
                        continue;
                    }
                    let below = file.strip_prefix(home).unwrap_or(&file);
                    // `Presets/Factory/Pads/Warm.vpreset` is `Factory/Pads/Warm`.
                    let kept = below.iter().filter(|p| !p.eq_ignore_ascii_case("presets"));
                    out.push(Found {
                        to: kept.collect(),
                        file,
                    });
                }
            }
        }
        out.sort_by(|a: &Found, b: &Found| a.to.cmp(&b.to));
        out.dedup_by(|a, b| a.to == b.to);
    }
    out
}

/// Where a system's programs keep files such as presets.
#[cfg(not(target_arch = "wasm32"))]
pub fn bases(documents: Option<std::path::PathBuf>) -> Vec<std::path::PathBuf> {
    let var = |v: &str| std::env::var_os(v).map(std::path::PathBuf::from);
    let mut bases: Vec<_> = [
        documents,
        var("USERPROFILE").map(|h| h.join("Documents")),
        var("APPDATA"),
        var("LOCALAPPDATA"),
        var("PROGRAMDATA"),
        var("PUBLIC").map(|h| h.join("Documents")),
        var("CommonProgramFiles").map(|h| h.join("VST3 Presets")),
        var("HOME").map(|h| h.join(".vst3/presets")),
        var("HOME").map(|h| h.join(".local/share")),
        var("HOME").map(|h| h.join("Documents")),
        cfg!(unix).then(|| "/usr/share".into()),
    ]
    .into_iter()
    .flatten()
    .filter(|b| b.is_dir())
    .collect();
    bases.sort();
    bases.dedup();
    bases
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VST3 state of `component`, as a plugin's is saved.
    fn vst3(component: &[u8]) -> Vec<u8> {
        let mut out = b"VST3\x01\0\0\0".to_vec();
        out.extend([b'A'; 32]);
        out.extend((48 + component.len() as i64).to_le_bytes());
        out.extend(component);
        out.extend(b"List\x01\0\0\0Comp");
        out.extend(48i64.to_le_bytes());
        out.extend((component.len() as i64).to_le_bytes());
        out
    }

    fn put(now: &[u8], preset: &[u8]) -> Option<Vec<u8>> {
        adapted("vst3", now, preset, || None)
    }

    fn xml(text: &str) -> Vec<u8> {
        let size = (text.len() as u32).to_le_bytes();
        [b"VC2!", &size[..], text.as_bytes(), &[0]].concat()
    }

    #[test]
    fn a_makers_xml_preset_goes_into_the_state_in_its_wrappings() {
        // As Valhalla's: XML, in a VST2 bank, in a VST3 state, JUCE's own bytes after it.
        let bank = |chunk: &[u8]| {
            let mut out = b"VstW\0\0\0\x08\0\0\0\x01\0\0\0\0CcnK".to_vec();
            out.extend((chunk.len() as u32 + 152).to_be_bytes());
            out.extend(b"FBCh");
            out.extend([0; 144]);
            out.extend((chunk.len() as u32).to_be_bytes());
            out.extend(chunk);
            out.extend(b"mine");
            out.extend(4i64.to_le_bytes());
            out.extend(b"JUCEPrivateData");
            out
        };
        let now = vst3(&bank(&xml(r#"<?xml version="1.0"?> <Room mix="1.0"/>"#)));
        let preset = "\r\n<Room presetName=\"Big Hall\" mix=\"0.25\" />\r\n";
        let want = vst3(&bank(&xml(preset.trim())));
        assert_eq!(put(&now, preset.as_bytes()), Some(want));
        assert_eq!(put(&now, b"<Plate mix=\"1\"/>"), None);
    }

    #[test]
    fn a_fabfilter_preset_gives_its_floats() {
        let floats = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let state = |v: &[f32]| {
            let head = [b"FFBS\x01\0\0\0", &(v.len() as u32).to_le_bytes()[..]].concat();
            vst3(&[&head, &floats(v)[..], b"FFpr\x01\0\0\0\0\0\0\0FQ4p\x01"].concat())
        };
        let now = state(&[1.0; 21]);
        let mut text = "[Preset]\nSignature=FQ4p\nVersion=4\n\n[Parameters]\n".to_owned();
        let mut want = vec![1.0; 21];
        for (k, w) in want.iter_mut().enumerate().take(20) {
            *w = k as f32 / 2.0;
            text += &format!("Band {k} Gain={w}\n");
        }
        // The last came after the preset was made.
        assert_eq!(put(&now, text.as_bytes()), Some(state(&want)));
        let old = [b"FQ4p\x04\0\0\0\x14\0\0\0", &floats(&want[..20])[..]].concat();
        assert_eq!(put(&now, &old), Some(state(&want)));
        // An older one that lacks some in the middle: a newer preset's names say where its own go.
        let few = "[Preset]\nSignature=FQ4p\n[Parameters]\nGain=5\nMix=7\nGone=1\n";
        let new = "[Preset]\nSignature=FQ4p\n[Parameters]\nGain=0\nNew=2\nMix=0\n";
        let now3 = state(&[9.0; 3]);
        assert_eq!(put(&now3, few.as_bytes()), Some(state(&[5.0, 7.0, 1.0])));
        let few = few.replace("Gone=1\n", "");
        assert_eq!(put(&now3, few.as_bytes()), None);
        let like = || Some(new.as_bytes().to_vec());
        let named = adapted("vst3", &now3, few.as_bytes(), like);
        assert_eq!(named, Some(state(&[5.0, 2.0, 7.0])));
        let other = text.replace("FQ4p", "FL2p");
        assert_eq!(put(&now, other.as_bytes()), None);
    }

    #[test]
    fn json_and_a_program_s_chunk_take_the_states_place() {
        let now = vst3(b"{\"settings\":{\"a\":1}}\0");
        let preset = b"{\"author\":\"x\",\"settings\":{\"a\":2}}";
        let want = vst3(&[&preset[..], &[0]].concat());
        assert_eq!(put(&now, preset), Some(want));
        let mut fxp = b"CcnK\0\0\0\0FPCh".to_vec();
        fxp.extend([0; 44]);
        fxp.extend([0, 0, 0, 7]);
        fxp.extend(b"sub3new");
        assert_eq!(put(&vst3(b"sub3 the old"), &fxp), Some(vst3(b"sub3new")));
        assert_eq!(put(&vst3(b"other state"), &fxp), None);
    }

    #[test]
    fn presets_are_found_by_the_plugins_and_makers_names() {
        let base = std::env::temp_dir().join(format!("wl-found-{}", std::process::id()));
        let put = |path: &str| {
            let path = base.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        };
        put("FabFilter/Presets/Pro-Q 4/Mastering/Air.ffp");
        put("FabFilter/Presets/Pro-Q 3/Old.ffp");
        put("Valhalla DSP, LLC/ValhallaRoom/Factory Presets/Den/Chamber.vpreset");
        put("Vital/Packs/Presets/Lead.vital");
        put("Vital/settings.json");
        put("VST3 Presets/Plugin Alliance/bx_boom/01 Kick.vstpreset");
        put("Somebody/Pro-Q 4/no.txt");
        let plugins = [
            ("FabFilter Pro-Q 4", "FabFilter"),
            ("ValhallaRoom", "Valhalla DSP, LLC"),
            ("Vital", "Vital Audio"),
            ("bx_boom", "Brainworx"),
        ]
        .map(|(n, v)| (n.to_owned(), v.to_owned()));
        let found = found(&plugins, std::slice::from_ref(&base));
        let to: Vec<Vec<String>> = found
            .iter()
            .map(|f| {
                f.iter()
                    .map(|f| f.to.to_string_lossy().replace('\\', "/"))
                    .collect()
            })
            .collect();
        assert_eq!(
            to,
            [
                vec!["Mastering/Air.ffp"],
                vec!["Factory Presets/Den/Chamber.vpreset"],
                vec!["Packs/Lead.vital"],
                vec!["01 Kick.vstpreset"],
            ]
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    /// `WL_PRESETS=<folder with states.bin>`: real states against real preset files, which are not ours to keep here.
    #[test]
    #[ignore = "needs plugins' states and presets"]
    fn real_presets_fit_real_states() {
        let dir = std::path::PathBuf::from(std::env::var_os("WL_PRESETS").unwrap());
        for pair in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
            let read = |name: &str| std::fs::read(pair.join(name)).unwrap();
            let (now, preset) = (vst3(&read("state")), read("preset"));
            let like = || std::fs::read(pair.join("like")).ok();
            let out = adapted("vst3", &now, &preset, like);
            println!("{}: {:?}", pair.display(), out.as_ref().map(Vec::len));
            assert!(out.is_some());
            std::fs::write(pair.join("out"), &out.unwrap()[48..]).unwrap();
        }
    }
}
