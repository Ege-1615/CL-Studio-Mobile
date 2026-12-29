//! The process that holds the plugins. Its main thread loads and creates them and makes every call a plugin wants on the
//! thread of its windows; each instance has a connection and a thread, which plays it.

use std::collections::HashMap;
use std::io;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use os_engine::{NoteLevels, TransportInfo};
use os_host::{Format, Glide, Kind, Library, Plugin, SharedPlugin};

use crate::wire::{self, In, Out};

type Job = Box<dyn FnOnce(&mut Main) + Send>;

/// What only the main thread touches.
#[derive(Default)]
struct Main {
    libraries: HashMap<PathBuf, Result<Arc<dyn Library>, String>>,
    playing: Vec<Weak<Mutex<dyn Plugin>>>,
}

/// Serves the app that waits on `port` of this machine until its first connection ends.
pub fn run(port: u16, token: &str) -> io::Result<()> {
    prepare();
    let (jobs, todo) = channel::<Job>();
    let control = connect(port, token)?;
    let (ended, end) = channel();
    {
        let (jobs, token) = (jobs, token.to_owned());
        std::thread::spawn(move || {
            let _ = ended.send(serve_control(control, port, &token, &jobs));
        });
    }
    main_thread(&todo, &end);
    // Not through the plugins' own clean-up, which may wait for what is gone.
    std::process::exit(0)
}

fn connect(port: u16, token: &str) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_nodelay(true)?;
    let mut hello = Out::new(wire::HELLO);
    hello.str(token);
    hello.send(&mut stream)?;
    Ok(stream)
}

fn main_thread(todo: &Receiver<Job>, end: &Receiver<io::Result<()>>) {
    let mut main = Main::default();
    let mut idled = Instant::now();
    loop {
        // A job comes at once; the plugins' windows and timers can wait a little, and a phone's processor rests.
        match todo.recv_timeout(Duration::from_millis(10)) {
            Ok(job) => job(&mut main),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if end.try_recv().is_ok() {
            return;
        }
        pump();
        if idled.elapsed() > Duration::from_millis(30) {
            idled = Instant::now();
            main.playing.retain(|p| p.strong_count() > 0);
            for plugin in main.playing.iter().filter_map(Weak::upgrade) {
                if let Ok(mut plugin) = plugin.try_lock() {
                    plugin.idle();
                }
            }
        }
    }
}

/// Runs `f` on the main thread and waits for what it gives.
fn on_main<T: Send + 'static>(
    jobs: &Sender<Job>,
    f: impl FnOnce(&mut Main) -> T + Send + 'static,
) -> io::Result<T> {
    let (tx, rx) = channel();
    let job: Job = Box::new(move |main| {
        let _ = tx.send(f(main));
    });
    jobs.send(job).map_err(|_| io::ErrorKind::BrokenPipe)?;
    rx.recv().map_err(|_| io::ErrorKind::BrokenPipe.into())
}

/// The app's first connection: it asks for scans, and for a connection of its own for each plugin it starts.
fn serve_control(
    mut stream: TcpStream,
    port: u16,
    token: &str,
    jobs: &Sender<Job>,
) -> io::Result<()> {
    let mut frame = In::default();
    loop {
        match frame.read(&mut stream)? {
            wire::SCAN => {
                let (format, path) = (frame.str(), frame.str());
                let answer = on_main(jobs, move |main| main.library(&format, &path))?;
                let mut out = Out::new(wire::SCAN);
                match answer {
                    Ok(library) => {
                        out.u8(1);
                        let plugins = library.plugins();
                        out.u32(plugins.len() as u32);
                        for p in plugins {
                            for text in [&p.id, &p.name, &p.vendor, &p.version] {
                                out.str(text);
                            }
                            out.str(&p.features.join("|"));
                            out.u8(match p.kind {
                                Kind::Instrument => 1,
                                Kind::Effect => 2,
                                Kind::Other => 0,
                            });
                        }
                    }
                    Err(why) => {
                        out.u8(0);
                        out.str(&why);
                    }
                }
                out.send(&mut stream)?;
            }
            wire::CREATE => {
                let instance = connect(port, token)?;
                let jobs = jobs.clone();
                std::thread::Builder::new()
                    .name("plugin".into())
                    .spawn(move || {
                        let _ = serve_instance(instance, &jobs);
                    })?;
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

impl Main {
    fn library(&mut self, format: &str, path: &str) -> Result<Arc<dyn Library>, String> {
        let path = local(path);
        let load = || {
            let load = || -> Result<Arc<dyn Library>, String> {
                match Format::parse(format) {
                    Some(Format::Clap) => {
                        os_clap::Library::load(&path).map(|l| l as Arc<dyn Library>)
                    }
                    Some(Format::Vst3) => {
                        os_vst3::Module::load(&path).map(|l| l as Arc<dyn Library>)
                    }
                    Some(Format::Vst2) => {
                        os_vst2::Module::load(&path).map(|l| l as Arc<dyn Library>)
                    }
                    _ => Err("not a plugin format".into()),
                }
            };
            os_host::guard::catch(load).unwrap_or_else(|code| {
                Err(format!(
                    "crashed while loading ({})",
                    os_host::guard::describe(code)
                ))
            })
        };
        if let Some(Ok(library)) = self.libraries.get(&path) {
            return Ok(library.clone());
        }
        let loaded = load();
        self.libraries.insert(path, loaded.clone());
        loaded
    }
}

/// The app's path as this system has it: Wine shows the phone's whole tree as drive Z.
fn local(path: &str) -> PathBuf {
    match cfg!(windows) && path.starts_with('/') {
        true => format!("Z:{}", path.replace('/', "\\")).into(),
        false => path.into(),
    }
}

/// One plugin: created, played and ended with its connection.
fn serve_instance(mut stream: TcpStream, jobs: &Sender<Job>) -> io::Result<()> {
    let mut frame = In::default();
    if frame.read(&mut stream)? != wire::CREATE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let (format, path, id) = (frame.str(), frame.str(), frame.str());
    let created = on_main(jobs, move |main| {
        let plugin = main.library(&format, &path)?.create(&id)?;
        main.playing.push(Arc::downgrade(&plugin));
        let about = about(&plugin)?;
        Ok::<_, String>((plugin, about))
    })?;
    let plugin = match created {
        Ok((plugin, mut about)) => {
            about.send(&mut stream)?;
            plugin
        }
        Err(why) => {
            let mut out = Out::new(wire::CREATE);
            out.u8(0);
            out.str(&why);
            return out.send(&mut stream);
        }
    };
    fast_floats();
    first();
    let ended = play(&mut stream, &mut frame, &plugin, jobs);
    // The last of it goes where it came from.
    let _ = on_main(jobs, move |_| drop(plugin));
    ended
}

/// The answer to [`wire::CREATE`]: what the app asks of an instance again and again.
fn about(plugin: &SharedPlugin) -> Result<Out, String> {
    let plugin = plugin.lock().map_err(|_| "the plugin stopped")?;
    let mut out = Out::new(wire::CREATE);
    out.u8(1);
    out.u8(match plugin.glide() {
        Glide::PerNote => 0,
        Glide::Bend => 1,
        Glide::Notes => 2,
    });
    out.u8(u8::from(plugin.sidechain()));
    out.u32(plugin.latency());
    let params: Vec<_> = (0..plugin.param_count())
        .filter_map(|i| plugin.param_info(i))
        .collect();
    out.u32(params.len() as u32);
    for p in &params {
        out.u32(p.id);
        for text in [&p.name, &p.unit, &p.group] {
            out.str(text);
        }
        for v in [p.min, p.max, p.default] {
            out.f64(v);
        }
        out.u32(p.steps);
        let flags = [p.automatable, p.read_only, p.hidden, p.bypass, p.enumerated];
        out.u8((flags.iter().enumerate()).fold(0, |bits, (i, &on)| bits | u8::from(on) << i));
        out.f64(plugin.param_value(p.id).unwrap_or(p.default));
    }
    Ok(out)
}

/// The params' values and the latency, after what may have changed them all.
fn values(plugin: &dyn Plugin, out: &mut Out) {
    out.u32(plugin.latency());
    let count = plugin.param_count();
    out.u32(count as u32);
    for i in 0..count {
        let value = (plugin.param_info(i)).and_then(|p| plugin.param_value(p.id));
        out.f64(value.unwrap_or(0.0));
    }
}

fn play(
    stream: &mut TcpStream,
    frame: &mut In,
    plugin: &SharedPlugin,
    jobs: &Sender<Job>,
) -> io::Result<()> {
    let mut out = Out::default();
    let mut sound = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    // On the main thread, with the plugin and a frame to answer in.
    let ask = |kind: u8, f: Box<dyn FnOnce(&mut dyn Plugin, &mut Out) + Send>| {
        let plugin = plugin.clone();
        on_main(jobs, move |_| {
            let mut out = Out::new(kind);
            if let Ok(mut plugin) = plugin.lock() {
                f(&mut *plugin, &mut out);
            }
            out
        })
    };
    loop {
        let kind = frame.read(stream)?;
        match kind {
            wire::PROCESS => {
                let mut plugin = plugin.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
                process(&mut *plugin, frame, &mut sound, &mut out);
                drop(plugin);
                out.send(stream)?;
            }
            wire::ACTIVATE => {
                let rate = frame.u32();
                let mut answer = ask(
                    kind,
                    Box::new(move |p, out| {
                        out.u8(u8::from(p.activate(rate)));
                        out.u32(p.latency());
                    }),
                )?;
                answer.send(stream)?;
            }
            wire::SAVE => {
                let mut answer = ask(
                    kind,
                    Box::new(|p, out| {
                        p.idle();
                        let state = p.save_state();
                        out.u8(u8::from(state.is_some()));
                        out.bytes(&state.unwrap_or_default());
                    }),
                )?;
                answer.send(stream)?;
            }
            wire::LOAD => {
                let state = frame.bytes().to_vec();
                let mut answer = ask(
                    kind,
                    Box::new(move |p, out| {
                        out.u8(u8::from(p.load_state(&state)));
                        values(p, out);
                    }),
                )?;
                answer.send(stream)?;
            }
            wire::TEXT => {
                let (id, value) = (frame.u32(), frame.f64());
                let mut answer = ask(
                    kind,
                    Box::new(move |p, out| {
                        let text = p.param_text(id, value);
                        out.u8(u8::from(text.is_some()));
                        out.str(&text.unwrap_or_default());
                    }),
                )?;
                answer.send(stream)?;
            }
            wire::SET_PARAM => {
                let (id, value) = (frame.u32(), frame.f64());
                ask(
                    kind,
                    Box::new(move |p, _| {
                        p.set_param(id, value);
                    }),
                )?;
            }
            wire::PRESETS => {
                let list = |p: &mut dyn Plugin, out: &mut Out| {
                    let names = p.presets();
                    out.u32(names.len() as u32);
                    names.iter().for_each(|n| out.str(n));
                };
                ask(kind, Box::new(list))?.send(stream)?;
            }
            wire::PRESET => {
                let index = frame.u32() as usize;
                let load = move |p: &mut dyn Plugin, out: &mut Out| {
                    out.u8(u8::from(p.load_preset(index)));
                    p.idle();
                    values(p, out);
                };
                ask(kind, Box::new(load))?.send(stream)?;
            }
            wire::VALUES => {
                let read = |p: &mut dyn Plugin, out: &mut Out| {
                    out.u8(1);
                    values(p, out);
                };
                ask(kind, Box::new(read))?.send(stream)?;
            }
            wire::OFFLINE => {
                let offline = frame.u8() != 0;
                ask(kind, Box::new(move |p, _| p.set_offline(offline)))?;
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

/// Plays one block: its events and sound from `frame`, the answer into `out`.
fn process(plugin: &mut dyn Plugin, frame: &mut In, sound: &mut [Vec<f32>; 4], out: &mut Out) {
    let (rate, frames, flags) = (frame.u32(), frame.u32().min(1 << 16) as usize, frame.u8());
    let [effect, has_input, has_key, has_transport] = [0, 1, 2, 3].map(|i| flags & 1 << i != 0);
    for channel in sound.iter_mut() {
        channel.clear();
        channel.resize(frames, 0.0);
    }
    if has_transport {
        let info = TransportInfo {
            playing: frame.u8() != 0,
            tempo: frame.f64(),
            frame: frame.u64(),
            beats: frame.f64(),
            bar_start: frame.f64(),
            bar: frame.u32() as i32,
            numerator: frame.u32() as u16,
            denominator: frame.u32() as u16,
            looping: None,
        };
        match effect {
            true => plugin.transport_fx(&info),
            false => plugin.transport(&info),
        }
    }
    for _ in 0..frame.u32().min(1 << 20) {
        let (kind, offset, key) = (frame.u8(), frame.u32(), frame.u32());
        match kind {
            wire::NOTE_START => {
                let (velocity, start) = (frame.f32(), frame.f32());
                let levels = NoteLevels {
                    pan: frame.f32(),
                    mod_x: frame.f32(),
                    mod_y: frame.f32(),
                };
                plugin.note_start(offset, key as u8, velocity, start, levels);
            }
            wire::NOTE_OFF => plugin.note_off(offset, key as u8),
            wire::CHOKE => plugin.choke(offset, key as u8),
            wire::TUNE => {
                let semitones = frame.f32();
                plugin.tune(offset, key as u8, semitones);
            }
            wire::PARAM => {
                let value = frame.f64();
                match effect {
                    true => plugin.param_fx(offset, key, value),
                    false => plugin.param(offset, key, value),
                }
            }
            wire::MIDI => {
                let [a, b, c, _] = key.to_le_bytes();
                plugin.midi(offset, [a, b, c]);
            }
            wire::RESET if effect => plugin.reset_fx(),
            wire::RESET => plugin.reset(),
            _ => break,
        }
    }
    let [left, right, key_left, key_right] = sound;
    if has_input {
        frame.samples(left);
        frame.samples(right);
    }
    if has_key {
        frame.samples(key_left);
        frame.samples(key_right);
    }
    match effect {
        true => {
            let key = has_key.then_some((&key_left[..], &key_right[..]));
            plugin.process_fx_keyed(rate, left, right, key);
        }
        false => plugin.process(rate, left, right),
    }
    let silent = left.iter().chain(right.iter()).all(|s| *s == 0.0);
    out.restart(wire::PROCESS);
    out.u8(u8::from(!silent) | u8::from(plugin.active()) << 1);
    out.u32(plugin.voices() as u32);
    out.u32(plugin.latency());
    out.u32(plugin.stopped().unwrap_or(0));
    if !silent {
        out.samples(left);
        out.samples(right);
    }
}

/// Numbers too small to hear cost a processor much time where they are kept: they become 0, as in any host.
fn fast_floats() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: flush-to-zero and denormals-are-zero, for this thread alone.
    unsafe {
        let mut state = 0u32;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut state, options(nostack));
        state |= 0x8040;
        std::arch::asm!("ldmxcsr [{}]", in(reg) &state, options(nostack));
    }
}

/// This thread plays sound: it goes before the others.
fn first() {
    #[cfg(windows)]
    // SAFETY: sets this thread's own scheduling only.
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
}

/// The main thread as plugins expect it, with no boxes for errors nobody sees.
fn prepare() {
    #[cfg(windows)]
    // SAFETY: both only set how this process and thread behave.
    unsafe {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode,
        };
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
        windows_sys::Win32::System::Ole::OleInitialize(std::ptr::null_mut());
    }
}

/// The messages of the windows plugins make on the main thread.
fn pump() {
    #[cfg(windows)]
    // SAFETY: a message loop's own calls, on the thread whose messages they are.
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        let mut message: MSG = std::mem::zeroed();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
