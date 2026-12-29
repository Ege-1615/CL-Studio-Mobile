//! `probe <plugin file or folder> -- <bridge program and what goes before it>`: loads every plugin found through a
//! bridge, plays each for two seconds and says how it went. For trying the bridge under Wine, on a phone or off it.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Instant;

use os_host::{Format, Kind, Library};
use wl_bridge::client::Bridge;

const RATE: u32 = 48_000;
const BLOCK: usize = 512;

fn main() {
    let mut args = std::env::args().skip(1);
    let target = PathBuf::from(args.next().expect("a plugin"));
    let command: Vec<String> = args.skip_while(|a| a == "--").collect();
    let started = Instant::now();
    let bridge = Bridge::start(|port, token| {
        Command::new(&command[0])
            .args(&command[1..])
            .arg(port.to_string())
            .arg(token)
            .stdin(Stdio::null())
            .spawn()
    })
    .expect("a bridge");
    println!("bridge up after {:?}", started.elapsed());
    let mut found = match wl_bridge::files::discover(&[target.clone()]) {
        found if !found.is_empty() => found,
        _ => vec![(target.clone(), Format::Vst3)],
    };
    if let Some(ext) = target.extension().filter(|_| found.len() == 1) {
        found[0].1 = match ext.to_string_lossy().as_ref() {
            "clap" => Format::Clap,
            "vst3" => Format::Vst3,
            _ => Format::Vst2,
        };
    }
    for (path, format) in found {
        let started = Instant::now();
        let library = match bridge.load(&path, format) {
            Ok(library) => library,
            Err(why) => {
                println!("{}: {why}", path.display());
                continue;
            }
        };
        println!("{}: loaded in {:?}", path.display(), started.elapsed());
        for desc in library.plugins().to_vec() {
            if desc.kind == Kind::Other {
                continue;
            }
            let started = Instant::now();
            let plugin = match library.clone().create(&desc.id) {
                Ok(plugin) => plugin,
                Err(why) => {
                    println!("  {}: {why}", desc.name);
                    continue;
                }
            };
            let made = started.elapsed();
            let mut plugin = plugin.lock().unwrap();
            let active = plugin.activate(RATE);
            let state = plugin.save_state();
            let restored = state.as_ref().is_some_and(|s| plugin.load_state(s));
            let instrument = desc.kind == Kind::Instrument;
            let (mut peak, mut times) = (0.0f32, Vec::new());
            for block in 0..2 * RATE as usize / BLOCK {
                let (mut l, mut r) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
                if instrument && block == 4 {
                    for key in [48, 60, 64, 67] {
                        plugin.note_on(0, key, 0.8);
                    }
                }
                if !instrument && block < 40 {
                    for (i, s) in l.iter_mut().chain(&mut r).enumerate() {
                        *s = ((i % BLOCK) as f32 * 0.06).sin() * 0.5;
                    }
                }
                let began = Instant::now();
                match instrument {
                    true => plugin.process(RATE, &mut l, &mut r),
                    false => plugin.process_fx(RATE, &mut l, &mut r),
                }
                times.push(began.elapsed());
                peak = l.iter().chain(&r).fold(peak, |p, s| p.max(s.abs()));
            }
            times.sort();
            let presets = plugin.presets();
            println!("  {} presets", presets.len());
            if presets.len() > 1 {
                let value = |p: &dyn os_host::Plugin| -> Vec<f64> {
                    let ids = (0..p.param_count()).filter_map(|i| p.param_info(i));
                    ids.filter_map(|i| p.param_value(i.id)).collect()
                };
                let before = value(&*plugin);
                let loaded = plugin.load_preset(1);
                std::thread::sleep(std::time::Duration::from_millis(300));
                plugin.refresh();
                let moved = value(&*plugin)
                    .iter()
                    .zip(&before)
                    .filter(|(a, b)| a != b)
                    .count();
                println!(
                    "  {} presets ({:?}…), the second loaded: {loaded}, {moved} params moved",
                    presets.len(),
                    &presets[..presets.len().min(4)],
                );
            }
            let first = plugin.param_info(0);
            let text = first
                .as_ref()
                .and_then(|p| plugin.param_text(p.id, p.default));
            println!(
                "  {} ({}): made in {made:?}, active {active}, {} params ({:?} = {text:?}), state {} bytes restored \
                 {restored}, peak {peak:.3}, a block of {BLOCK} takes {:?}, the slowest twentieth {:?} (it plays \
                 {:.1} ms), stopped {:?}",
                desc.name,
                desc.version,
                plugin.param_count(),
                first.map(|p| p.name),
                state.map_or(0, |s| s.len()),
                times[times.len() / 2],
                times[times.len() * 19 / 20],
                BLOCK as f64 * 1000.0 / f64::from(RATE),
                plugin.stopped(),
            );
        }
    }
}
