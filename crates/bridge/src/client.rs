//! The app's side: a [`Bridge`] is a running `wl-bridge` process, a [`Remote`] library a plugin file in it, and each of
//! its instances an `os_host::Plugin` as any other.

use std::ffi::c_void;
use std::io;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Child;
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
            active: false,
            voices: 0,
            stopped: None,
            link: Mutex::new(Link {
                stream,
                out: Out::default(),
                answer: In::default(),
                within: ANSWER,
                gone: false,
            }),
            _library: self,
        })))
    }
}

/// An instance's connection.
struct Link {
    stream: TcpStream,
    out: Out,
    answer: In,
    within: Duration,
    gone: bool,
}

impl Link {
    /// Sends what is in `out`; with an answer expected, waits for it. `None` once the process is gone.
    fn ask(&mut self, within: Duration) -> Option<&mut In> {
        self.tell()?;
        if self.within != within {
            self.within = within;
            let _ = self.stream.set_read_timeout(Some(within));
        }
        if self.answer.read(&mut self.stream).is_err() {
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
    /// The events of the next block.
    events: Out,
    count: u32,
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
        self.events.u32(offset);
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
        let sounds = |s: &[f32]| s.iter().any(|s| *s != 0.0);
        let input = effect && (sounds(left) || sounds(right));
        let key = key.filter(|_| self.sidechain);
        let Ok(mut link) = self.link.lock() else {
            return false;
        };
        let out = &mut link.out;
        out.restart(wire::PROCESS);
        out.u32(rate);
        out.u32(left.len() as u32);
        let flags = [effect, input, key.is_some(), self.transport.is_some()];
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
            out.samples(left);
            out.samples(right);
        }
        if let Some((l, r)) = key {
            out.samples(l);
            out.samples(r);
        }
        let Some(answer) = link.ask(BLOCK) else {
            self.stopped = Some(GONE);
            return false;
        };
        let flags = answer.u8();
        self.active = flags & 2 != 0;
        self.voices = answer.u32() as usize;
        self.latency = answer.u32();
        self.stopped = Some(answer.u32()).filter(|code| *code != 0);
        if flags & 1 != 0 {
            answer.samples(left);
            answer.samples(right);
        } else {
            left.fill(0.0);
            right.fill(0.0);
        }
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
        self.active || self.count > 0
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
        self.transport = Some(*info);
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
        self.transport = Some(*info);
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
        let loaded = self.ask(
            wire::LOAD,
            |out| out.bytes(data),
            |answer| {
                let (on, latency) = (answer.u8() != 0, answer.u32());
                let count = answer.u32().min(100_000);
                (on, latency, (0..count).map(|_| answer.f64()).collect())
            },
        );
        let Some((on, latency, values)) = loaded else {
            self.stopped = Some(GONE);
            return false;
        };
        let values: Vec<f64> = values;
        if values.len() == self.values.len() {
            self.values = values;
        }
        self.latency = latency;
        on
    }

    fn latency(&self) -> u32 {
        self.latency
    }

    fn sidechain(&self) -> bool {
        self.sidechain
    }

    fn glide(&self) -> Glide {
        self.glide
    }

    fn set_offline(&mut self, offline: bool) {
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
