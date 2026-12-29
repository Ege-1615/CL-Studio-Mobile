//! The app's side: a [`Bridge`] is a running `wl-bridge` process, a [`Remote`] library a plugin file in it, and each of
//! its instances an `os_host::Plugin` as any other.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::io::{self, Read};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use os_engine::{HostedEffect, Instrument, NoteLevels, TransportInfo};
use os_host::{Descriptor, Format, Glide, Kind, Library, ParamInfo, Plugin, SharedPlugin};

use crate::wire::{self, In, Out};

/// Wine's first start makes its folder, which takes a phone a while.
const START: Duration = Duration::from_secs(240);
/// A plugin may read a library of samples as it loads.
const ANSWER: Duration = Duration::from_secs(60);
/// A block that takes longer than this never comes.
const BLOCK: Duration = Duration::from_secs(10);
/// The frames the process plays at a time, whatever stretches the app asks for, and how far the sound it gives back lies
/// behind: while a stretch sounds here, the next ones are played there, so nobody waits for the other.
const CHUNK: usize = 256;
pub const DELAY: usize = 3 * CHUNK;

/// How long the sound waits for a plugin that is late before it goes on without it, in microseconds.
static PATIENCE: AtomicU64 = AtomicU64::new(6_000);

/// Sets how long the sound may wait for a late plugin: longer where it is played ahead of the output.
pub fn set_patience(wait: Duration) {
    PATIENCE.store(wait.as_micros() as u64, Ordering::Relaxed);
}

/// What [`Plugin::stopped`] says once the process is gone.
const GONE: u32 = 0xE057_1CED;

/// A running process that holds plugins. It ends with the last library and instance.
pub struct Bridge {
    listener: TcpListener,
    token: String,
    control: Mutex<TcpStream>,
    child: Mutex<Child>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Ok(child) = self.child.get_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Bridge {
    /// Starts the process with `spawn`, given the port and the token to tell it, and waits until it is there.
    pub fn start(spawn: impl FnOnce(u16, &str) -> io::Result<Child>) -> Result<Arc<Self>, String> {
        let failed = |e: io::Error| format!("the plugin process did not start: {e}");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let token = token();
        let mut child = spawn(port, &token).map_err(failed)?;
        let control = match accept(&listener, &token, START, Some(&mut child)) {
            Ok(control) => control,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(e));
            }
        };
        Ok(Arc::new(Self {
            listener,
            token,
            control: Mutex::new(control),
            child: Mutex::new(child),
        }))
    }

    /// Whether the process is still there.
    pub fn alive(&self) -> bool {
        let child = self.child.lock();
        child.is_ok_and(|mut child| matches!(child.try_wait(), Ok(None)))
    }

    /// Loads plugin file `path`: the plugins in it, or why there are none.
    pub fn load(self: &Arc<Self>, path: &Path, format: Format) -> Result<Arc<Remote>, String> {
        // An answer that comes too late would be taken for the next one's: the process goes.
        let ended = |e: io::Error| {
            if let Ok(mut child) = self.child.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
            format!("the plugin process ended while loading it ({e})")
        };
        let mut control = self
            .control
            .lock()
            .map_err(|_| "the plugin process ended")?;
        let mut ask = Out::new(wire::SCAN);
        ask.str(format.as_str());
        ask.str(&path.to_string_lossy());
        ask.send(&mut *control).map_err(ended)?;
        let mut answer = In::default();
        answer.read(&mut *control).map_err(ended)?;
        if answer.u8() == 0 {
            return Err(answer.str());
        }
        let plugins = (0..answer.u32().min(10_000)).map(|_| {
            let [id, name, vendor, version, features] = [(); 5].map(|()| answer.str());
            Descriptor {
                format,
                id,
                name,
                vendor,
                version,
                features: (features.split('|').filter(|f| !f.is_empty()))
                    .map(str::to_owned)
                    .collect(),
                kind: match answer.u8() {
                    1 => Kind::Instrument,
                    2 => Kind::Effect,
                    _ => Kind::Other,
                },
                path: path.to_owned(),
            }
        });
        Ok(Arc::new(Remote {
            path: path.to_owned(),
            plugins: plugins.collect(),
            bridge: self.clone(),
        }))
    }
}

/// Unguessable enough for a port no other app is told of.
fn token() -> String {
    use std::hash::{BuildHasher, RandomState};
    let word = || RandomState::new().hash_one(std::process::id());
    format!("{:016x}{:016x}", word(), word())
}

/// The process's next connection, one that knows `token`; a `child` that ended is not waited for.
fn accept(
    listener: &TcpListener,
    token: &str,
    within: Duration,
    mut child: Option<&mut Child>,
) -> io::Result<TcpStream> {
    let end = Instant::now() + within;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_nodelay(true)?;
                stream.set_read_timeout(Some(ANSWER))?;
                let mut hello = In::default();
                if hello.read(&mut stream)? == wire::HELLO && hello.str() == token {
                    return Ok(stream);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
        if let Some(child) = &mut child
            && let Some(status) = child.try_wait()?
        {
            return Err(io::Error::other(format!("it ended at once ({status})")));
        }
        if Instant::now() > end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A plugin file the process has loaded.
pub struct Remote {
    path: PathBuf,
    plugins: Vec<Descriptor>,
    bridge: Arc<Bridge>,
}

impl Library for Remote {
    fn path(&self) -> &Path {
        &self.path
    }

    fn plugins(&self) -> &[Descriptor] {
        &self.plugins
    }

    fn create(self: Arc<Self>, id: &str) -> Result<SharedPlugin, String> {
        let desc = (self.plugins.iter().find(|p| p.id == id))
            .ok_or("the file has no such plugin")?
            .clone();
        let ended = |e: io::Error| format!("{}: the plugin process ended ({e})", desc.name);
        let mut stream = {
            let mut control =
                (self.bridge.control.lock()).map_err(|_| "the plugin process ended".to_owned())?;
            Out::new(wire::CREATE).send(&mut *control).map_err(ended)?;
            accept(&self.bridge.listener, &self.bridge.token, ANSWER, None).map_err(ended)?
        };
        let mut ask = Out::new(wire::CREATE);
        ask.str(desc.format.as_str());
        ask.str(&self.path.to_string_lossy());
        ask.str(id);
        ask.send(&mut stream).map_err(ended)?;
        let mut about = In::default();
        about.read(&mut stream).map_err(ended)?;
        if about.u8() == 0 {
            return Err(about.str());
        }
        let glide = match about.u8() {
            0 => Glide::PerNote,
            1 => Glide::Bend,
            _ => Glide::Notes,
        };
        let (sidechain, latency) = (about.u8() != 0, about.u32());
        let (mut params, mut values) = (Vec::new(), Vec::new());
        for _ in 0..about.u32().min(100_000) {
            let id = about.u32();
            let [name, unit, group] = [(); 3].map(|()| about.str());
            let [min, max, default] = [(); 3].map(|()| about.f64());
            let (steps, flags) = (about.u32(), about.u8());
            let on = |i: u8| flags & 1 << i != 0;
            params.push(ParamInfo {
                id,
                name,
                unit,
                group,
                min,
                max,
                default,
                steps,
                automatable: on(0),
                read_only: on(1),
                hidden: on(2),
                bypass: on(3),
                enumerated: on(4),
            });
            values.push(about.f64());
        }
        Ok(Arc::new(Mutex::new(Instance {
            desc,
            glide,
            sidechain,
            latency,
            params,
            values,
            rate: 0,
            wanted: 0,
            transport: None,
            events: Out(Vec::new()),
            count: 0,
            filled: 0,
            input: std::array::from_fn(|_| vec![0.0; CHUNK]),
            offline: false,
            active: false,
            voices: 0,
            stopped: None,
            link: Mutex::new(Link {
                stream,
                out: Out::default(),
                answer: In::default(),
                inbox: Vec::new(),
                gone: false,
                waiting: 0,
                owed: 0,
                ready: std::array::from_fn(|_| VecDeque::from(vec![0.0; DELAY])),
                scratch: vec![0.0; CHUNK],
                report: Report::default(),
            }),
            _library: self,
        })))
    }
}

/// What the process said of a plugin with its last block.
#[derive(Clone, Copy, Default)]
struct Report {
    active: bool,
    voices: u32,
    latency: u32,
    stopped: u32,
}

/// An instance's connection.
struct Link {
    stream: TcpStream,
    out: Out,
    answer: In,
    /// The bytes that came and were not read as a frame yet.
    inbox: Vec<u8>,
    gone: bool,
    /// The blocks sent whose sound is not here yet.
    waiting: u32,
    /// The frames that went by in silence as their sound was late: it is dropped when it comes.
    owed: usize,
    /// The sound here and not played yet, left and right.
    ready: [VecDeque<f32>; 2],
    scratch: Vec<f32>,
    report: Report,
}

impl Link {
    /// The next whole frame that came, waiting for it up to `within`; `false` when none did.
    fn frame(&mut self, within: Duration) -> bool {
        use std::os::fd::AsRawFd;
        let end = Instant::now() + within;
        let mut chunk = [0; 16 * 1024];
        while !self.gone {
            if self.answer.take_from(&mut self.inbox) {
                return true;
            }
            let left = end.saturating_duration_since(Instant::now());
            let mut poll = libc::pollfd {
                fd: self.stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // Whole milliseconds, rounded up: the last wait is no busy one.
            let wait = left.as_micros().div_ceil(1000).min(60_000) as libc::c_int;
            // SAFETY: one descriptor that is open, for the length of the call.
            let ready = unsafe { libc::poll(&mut poll, 1, wait) };
            match ready {
                0 if left.is_zero() => return false,
                0 => continue,
                1.. => {}
                _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
                _ => {
                    self.gone = true;
                    return false;
                }
            }
            match self.stream.read(&mut chunk) {
                Ok(n) if n > 0 => self.inbox.extend(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => self.gone = true,
            }
        }
        false
    }

    /// Takes in the sound of one block sent; `false` when it did not come within `within`.
    fn receive(&mut self, within: Duration) -> bool {
        if !self.frame(within) {
            return false;
        }
        self.waiting -= 1;
        let answer = &mut self.answer;
        let flags = answer.u8();
        self.report = Report {
            active: flags & 2 != 0,
            voices: answer.u32(),
            latency: answer.u32(),
            stopped: answer.u32(),
        };
        let late = self.owed.min(CHUNK);
        self.owed -= late;
        for ready in &mut self.ready {
            match flags & 1 != 0 {
                true => answer.samples(&mut self.scratch),
                false => self.scratch.fill(0.0),
            }
            ready.extend(&self.scratch[late..]);
        }
        true
    }

    /// Sends what is in `out` and waits for its answer, after the sound still on its way. `None` once the process is
    /// gone.
    fn ask(&mut self, within: Duration) -> Option<&mut In> {
        let out = std::mem::take(&mut self.out);
        while self.waiting > 0 {
            if !self.receive(within) {
                self.gone = true;
                return None;
            }
        }
        self.out = out;
        self.tell()?;
        if !self.frame(within) {
            self.gone = true;
            return None;
        }
        Some(&mut self.answer)
    }

    fn tell(&mut self) -> Option<()> {
        if !self.gone && self.out.send(&mut self.stream).is_err() {
            self.gone = true;
        }
        (!self.gone).then_some(())
    }
}

/// A plugin in the process.
struct Instance {
    desc: Descriptor,
    glide: Glide,
    sidechain: bool,
    latency: u32,
    params: Vec<ParamInfo>,
    values: Vec<f64>,
    /// The rate it is active at, and the one the sound asks for.
    rate: u32,
    wanted: u32,
    transport: Option<TransportInfo>,
    /// The events of the next block, the sound that goes into it (left, right and the sidechain's), and how much of it
    /// went by.
    events: Out,
    count: u32,
    filled: usize,
    input: [Vec<f32>; 4],
    /// A render, which waits for every plugin.
    offline: bool,
    active: bool,
    voices: usize,
    stopped: Option<u32>,
    link: Mutex<Link>,
    _library: Arc<Remote>,
}

impl Instance {
    fn event(&mut self, kind: u8, offset: u32, key: u32) -> &mut Out {
        self.count += 1;
        self.events.u8(kind);
        self.events
            .u32((self.filled as u32 + offset).min(CHUNK as u32 - 1));
        self.events.u32(key);
        &mut self.events
    }

    /// Asks with the fields `write` adds, and has the answer read by `read`.
    fn ask<T>(
        &self,
        kind: u8,
        write: impl FnOnce(&mut Out),
        read: impl FnOnce(&mut In) -> T,
    ) -> Option<T> {
        let mut link = self.link.lock().ok()?;
        link.out.restart(kind);
        write(&mut link.out);
        link.ask(ANSWER).map(read)
    }

    /// Asks for what may change every param, and takes their values from the answer: whether it was done.
    fn changed(&mut self, kind: u8, write: impl FnOnce(&mut Out)) -> bool {
        let read = |answer: &mut In| {
            let (on, latency) = (answer.u8() != 0, answer.u32());
            let count = answer.u32().min(100_000);
            let values: Vec<f64> = (0..count).map(|_| answer.f64()).collect();
            (on, latency, values)
        };
        let Some((on, latency, values)) = self.ask(kind, write, read) else {
            self.stopped = Some(GONE);
            return false;
        };
        if values.len() == self.values.len() {
            self.values = values;
        }
        self.latency = latency;
        on
    }

    /// Plays `left` and `right` from the sound that is ready and hands on what goes in, a [`CHUNK`] at a time.
    fn play(
        &mut self,
        effect: bool,
        rate: u32,
        left: &mut [f32],
        right: &mut [f32],
        key: Option<(&[f32], &[f32])>,
    ) -> bool {
        self.wanted = rate;
        if self.rate != rate || self.stopped.is_some() {
            return false;
        }
        let key = key.filter(|_| self.sidechain);
        let patience = match self.offline {
            true => BLOCK,
            false => Duration::from_micros(PATIENCE.load(Ordering::Relaxed)),
        };
        let end = Instant::now() + patience;
        let mut at = 0;
        while at < left.len() {
            let n = (left.len() - at).min(CHUNK - self.filled);
            let (here, there) = (at..at + n, self.filled..self.filled + n);
            let silence = |into: &mut [f32]| into.fill(0.0);
            match effect {
                true => {
                    self.input[0][there.clone()].copy_from_slice(&left[here.clone()]);
                    self.input[1][there.clone()].copy_from_slice(&right[here.clone()]);
                }
                false => (self.input[..2].iter_mut()).for_each(|i| silence(&mut i[there.clone()])),
            }
            match key {
                Some((l, r)) => {
                    self.input[2][there.clone()].copy_from_slice(&l[here.clone()]);
                    self.input[3][there].copy_from_slice(&r[here.clone()]);
                }
                None => (self.input[2..].iter_mut()).for_each(|i| silence(&mut i[there.clone()])),
            }
            let Ok(link) = self.link.get_mut() else {
                return false;
            };
            while link.ready[0].len() < n && link.waiting > 0 {
                if !link.receive(end.saturating_duration_since(Instant::now())) {
                    break;
                }
            }
            if link.gone {
                self.stopped = Some(GONE);
                return false;
            }
            link.owed += n.saturating_sub(link.ready[0].len());
            for (ready, out) in link.ready.iter_mut().zip([&mut *left, &mut *right]) {
                for s in &mut out[here.clone()] {
                    *s = ready.pop_front().unwrap_or(0.0);
                }
            }
            let report = link.report;
            (self.active, self.voices) = (report.active, report.voices as usize);
            self.latency = report.latency;
            self.stopped = Some(report.stopped).filter(|code| *code != 0);
            self.filled += n;
            at += n;
            if self.filled == CHUNK {
                self.filled = 0;
                if !self.send(effect, key.is_some()) {
                    return false;
                }
            }
        }
        true
    }

    /// Sends the block that is full, with its events.
    fn send(&mut self, effect: bool, key: bool) -> bool {
        let sounds = |s: &[f32]| s.iter().any(|s| *s != 0.0);
        let input = effect && (sounds(&self.input[0]) || sounds(&self.input[1]));
        let Ok(link) = self.link.get_mut() else {
            return false;
        };
        let out = &mut link.out;
        out.restart(wire::PROCESS);
        out.u32(self.rate);
        out.u32(CHUNK as u32);
        let flags = [effect, input, key, self.transport.is_some()];
        out.u8((flags.iter().enumerate()).fold(0, |bits, (i, &on)| bits | u8::from(on) << i));
        if let Some(t) = self.transport.take() {
            out.u8(u8::from(t.playing));
            out.f64(t.tempo);
            out.u64(t.frame);
            out.f64(t.beats);
            out.f64(t.bar_start);
            out.u32(t.bar as u32);
            out.u32(t.numerator.into());
            out.u32(t.denominator.into());
        }
        out.u32(self.count);
        out.0.extend(&self.events.0);
        self.events.0.clear();
        self.count = 0;
        if input {
            out.samples(&self.input[0]);
            out.samples(&self.input[1]);
        }
        if key {
            out.samples(&self.input[2]);
            out.samples(&self.input[3]);
        }
        if link.tell().is_none() {
            self.stopped = Some(GONE);
            return false;
        }
        link.waiting += 1;
        true
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.params.iter().position(|p| p.id == id)
    }

    /// An event moved param `index` of the list.
    fn moved(&mut self, index: u32, value: f64) {
        if let Some(v) = self.values.get_mut(index as usize) {
            *v = value;
        }
    }
}

impl Instrument for Instance {
    fn note_on(&mut self, offset: u32, key: u8, velocity: f32) {
        self.note_start(offset, key, velocity, 0.0, NoteLevels::default());
    }

    fn note_off(&mut self, offset: u32, key: u8) {
        self.event(wire::NOTE_OFF, offset, key.into());
    }

    fn note_on_from(&mut self, offset: u32, key: u8, velocity: f32, start: f32) {
        self.note_start(offset, key, velocity, start, NoteLevels::default());
    }

    fn note_start(&mut self, offset: u32, key: u8, velocity: f32, start: f32, levels: NoteLevels) {
        let out = self.event(wire::NOTE_START, offset, key.into());
        for v in [velocity, start, levels.pan, levels.mod_x, levels.mod_y] {
            out.f32(v);
        }
    }

    fn choke(&mut self, offset: u32, key: u8) {
        self.event(wire::CHOKE, offset, key.into());
    }

    fn tune(&mut self, offset: u32, key: u8, semitones: f32) {
        self.event(wire::TUNE, offset, key.into()).f32(semitones);
    }

    fn process(&mut self, rate: u32, left: &mut [f32], right: &mut [f32]) {
        if !self.play(false, rate, left, right, None) {
            left.fill(0.0);
            right.fill(0.0);
        }
    }

    fn active(&self) -> bool {
        let busy = |link: &Link| {
            link.waiting > 0 || (link.ready.iter()).any(|r| r.iter().any(|s| *s != 0.0))
        };
        self.active || self.count > 0 || self.link.lock().is_ok_and(|link| busy(&link))
    }

    fn voices(&self) -> usize {
        self.voices
    }

    fn reset(&mut self) {
        self.event(wire::RESET, 0, 0);
    }

    fn param(&mut self, offset: u32, index: u32, value: f64) {
        self.moved(index, value);
        self.event(wire::PARAM, offset, index).f64(value);
    }

    fn transport(&mut self, info: &TransportInfo) {
        // A block has one: where it starts.
        if self.filled == 0 || self.transport.is_none() {
            self.transport = Some(*info);
        }
    }

    fn midi(&mut self, offset: u32, [a, b, c]: [u8; 3]) {
        self.event(wire::MIDI, offset, u32::from_le_bytes([a, b, c, 0]));
    }
}

impl HostedEffect for Instance {
    fn process_fx(&mut self, rate: u32, left: &mut [f32], right: &mut [f32]) {
        self.process_fx_keyed(rate, left, right, None);
    }

    fn process_fx_keyed(
        &mut self,
        rate: u32,
        left: &mut [f32],
        right: &mut [f32],
        key: Option<(&[f32], &[f32])>,
    ) {
        self.play(true, rate, left, right, key);
    }

    fn reset_fx(&mut self) {
        self.event(wire::RESET, 0, 0);
    }

    fn param_fx(&mut self, offset: u32, index: u32, value: f64) {
        self.param(offset, index, value);
    }

    fn transport_fx(&mut self, info: &TransportInfo) {
        Instrument::transport(self, info);
    }
}

impl Plugin for Instance {
    fn desc(&self) -> &Descriptor {
        &self.desc
    }

    fn activate(&mut self, rate: u32) -> bool {
        let done = self.ask(
            wire::ACTIVATE,
            |out| out.u32(rate),
            |answer| (answer.u8() != 0, answer.u32()),
        );
        let Some((on, latency)) = done else {
            self.stopped = Some(GONE);
            return false;
        };
        (self.rate, self.latency) = (if on { rate } else { 0 }, latency);
        on
    }

    /// The process looks after its plugins itself; here only a rate the sound asked for is taken up.
    fn idle(&mut self) {
        if self.stopped.is_none() && self.wanted != 0 && self.wanted != self.rate {
            let wanted = std::mem::take(&mut self.wanted);
            self.activate(wanted);
        }
    }

    fn has_editor(&self) -> bool {
        false
    }

    fn editor_open(&self) -> bool {
        false
    }

    fn open_editor(&mut self, _: *mut c_void, _: f32) -> Result<(u32, u32), String> {
        Err("a phone has no plugin windows".into())
    }

    fn editor_size(&self) -> Option<(u32, u32)> {
        None
    }

    fn close_editor(&mut self) {}

    fn save_state(&self) -> Option<Vec<u8>> {
        self.ask(
            wire::SAVE,
            |_| {},
            |answer| (answer.u8() != 0).then(|| answer.bytes().to_vec()),
        )?
    }

    fn load_state(&mut self, data: &[u8]) -> bool {
        self.changed(wire::LOAD, |out| out.bytes(data))
    }

    fn presets(&self) -> Vec<String> {
        let names = self.ask(
            wire::PRESETS,
            |_| {},
            |answer| {
                let count = answer.u32().min(100_000);
                (0..count).map(|_| answer.str()).collect()
            },
        );
        let names: Vec<String> = names.unwrap_or_default();
        match os_host::preset_param(self).filter(|_| names.is_empty()) {
            Some((id, steps)) => os_host::preset_names(self, id, steps),
            None => names,
        }
    }

    fn load_preset(&mut self, index: usize) -> bool {
        if self.changed(wire::PRESET, |out| out.u32(index as u32)) {
            return true;
        }
        let param = os_host::preset_param(self).filter(|&(_, steps)| index <= steps as usize);
        param.is_some_and(|(id, steps)| self.set_param(id, index as f64 / f64::from(steps)))
    }

    fn refresh(&mut self) {
        self.changed(wire::VALUES, |_| {});
    }

    fn latency(&self) -> u32 {
        self.latency + DELAY as u32
    }

    fn sidechain(&self) -> bool {
        self.sidechain
    }

    fn glide(&self) -> Glide {
        self.glide
    }

    fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
        if let Ok(mut link) = self.link.lock() {
            link.out.restart(wire::OFFLINE);
            link.out.u8(offline.into());
            link.tell();
        }
    }

    fn param_count(&self) -> usize {
        self.params.len()
    }

    fn param_info(&self, index: usize) -> Option<ParamInfo> {
        self.params.get(index).cloned()
    }

    fn param_value(&self, id: u32) -> Option<f64> {
        self.values.get(self.index(id)?).copied()
    }

    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        self.ask(
            wire::TEXT,
            |out| {
                out.u32(id);
                out.f64(value);
            },
            |answer| (answer.u8() != 0).then(|| answer.str()),
        )?
    }

    fn set_param(&mut self, id: u32, value: f64) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        self.values[index] = value;
        if let Ok(mut link) = self.link.lock() {
            link.out.restart(wire::SET_PARAM);
            link.out.u32(id);
            link.out.f64(value);
            link.tell();
        }
        true
    }

    fn stopped(&self) -> Option<u32> {
        self.stopped
    }
}
