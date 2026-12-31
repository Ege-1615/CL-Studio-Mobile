//! A hosted plugin as the engine drives it: [`PluginInstrument`] (an engine instrument) and [`PluginEffect`] (an
//! external effect). The instance is shared with the app ([`super::host`]) and outlives engines; the audio thread only
//! tries its lock with a shared, bounded wait for the whole audio callback. If the deadline passes, an instrument
//! keeps its notes for the next block and plays silence; an effect passes the sound through. Nothing here allocates.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::sync::{MutexGuard, TryLockError};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

use honeydew_audio::instrument::Instrument;
use honeydew_audio::{ExternalEffect, ProcessContext};
use os_engine::TransportInfo;
use os_host::{Glide, SharedPlugin};

static LOCK_MISSES: AtomicU64 = AtomicU64::new(0);
static RECOVERED_WAITS: AtomicU64 = AtomicU64::new(0);

/// Cumulative plugin calls that missed the lock and those recovered after contention.
pub(crate) fn lock_stats() -> (u64, u64) {
    (
        LOCK_MISSES.load(Ordering::Relaxed),
        RECOVERED_WAITS.load(Ordering::Relaxed),
    )
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static LOCK_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Restores the previous thread-local deadline even if a render unwinds.
pub(crate) struct CallbackWait {
    #[cfg(not(target_arch = "wasm32"))]
    previous: Option<Instant>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for CallbackWait {
    fn drop(&mut self) {
        LOCK_DEADLINE.set(self.previous);
    }
}

/// Start one shared wait window for every plugin used by this render callback.
pub(crate) fn begin_callback(frames: usize, sample_rate: f32) -> CallbackWait {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let limit = wait_limit(frames, sample_rate);
        let deadline = Instant::now().checked_add(limit);
        // A Windows plugin's sound is asked for ahead: it is waited for longer only where there is a queue to spare.
        #[cfg(bridged)]
        wl_bridge::client::set_patience(
            limit.clamp(Duration::from_millis(6), Duration::from_millis(60)),
        );
        let previous = LOCK_DEADLINE.replace(deadline);
        CallbackWait { previous }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (frames, sample_rate);
        CallbackWait {}
    }
}

/// The wait window under way on this thread, for the workers that process its racks ([`share_wait`]).
#[cfg_attr(not(multi_core), allow(dead_code))]
#[derive(Clone, Copy)]
pub(crate) struct Wait(#[cfg(not(target_arch = "wasm32"))] Option<Instant>);

#[cfg_attr(not(multi_core), allow(dead_code))]
pub(crate) fn wait_window() -> Wait {
    Wait(
        #[cfg(not(target_arch = "wasm32"))]
        LOCK_DEADLINE.get(),
    )
}

/// Gives this thread the window `wait` until the guard goes.
#[cfg_attr(not(multi_core), allow(dead_code))]
pub(crate) fn share_wait(wait: Wait) -> CallbackWait {
    let _ = wait;
    CallbackWait {
        #[cfg(not(target_arch = "wasm32"))]
        previous: LOCK_DEADLINE.replace(wait.0),
    }
}

/// At most 3 ms, and at most a quarter of the device buffer's duration.
#[cfg(not(target_arch = "wasm32"))]
fn wait_limit(frames: usize, sample_rate: f32) -> Duration {
    if frames == 0 || !sample_rate.is_finite() || sample_rate <= 0.0 {
        return Duration::ZERO;
    }
    // Rendered ahead of the device, there is time to wait for a plugin its window or a save holds.
    if let Some(patience) = honeydew_audio::ahead::patience() {
        return patience.max(Duration::from_millis(3));
    }
    Duration::from_secs_f64((frames as f64 / f64::from(sample_rate) / 4.0).min(0.003))
}

/// A first uncontended attempt is free. Once contested, all plugins share the same callback deadline.
fn lock_plugin<T: ?Sized>(plugin: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    let mut contended = false;
    loop {
        match plugin.try_lock() {
            Ok(guard) => {
                if contended {
                    RECOVERED_WAITS.fetch_add(1, Ordering::Relaxed);
                }
                return Some(guard);
            }
            Err(TryLockError::Poisoned(_)) => break,
            Err(TryLockError::WouldBlock) => contended = true,
        }
        #[cfg(not(target_arch = "wasm32"))]
        let can_wait = LOCK_DEADLINE
            .with(|deadline| deadline.get().is_some_and(|until| Instant::now() < until));
        #[cfg(target_arch = "wasm32")]
        let can_wait = false;
        if !can_wait {
            break;
        }
        // Rendering ahead it may be long: the thread that holds the plugin may need this core.
        #[cfg(not(target_arch = "wasm32"))]
        if honeydew_audio::ahead::on() {
            std::thread::sleep(Duration::from_micros(200));
        }
        std::hint::spin_loop();
    }
    LOCK_MISSES.fetch_add(1, Ordering::Relaxed);
    None
}

/// The plugin's params as the engine sets them: a param is sent only when its value differs from the last one sent
/// (or that the plugin reported), so an engine build's initial writes cost nothing for params that did not change.
/// Written by the app thread and the audio thread; a race costs at most one value sent twice.
pub(crate) struct ParamShared {
    sent: Box<[AtomicU32]>,
    pending: Box<[AtomicU32]>,
    dirty: Box<[AtomicBool]>,
    any: AtomicBool,
    /// The channel's controllers as last sent, channel params 4 (Pitch Bend), 5 (Aftertouch), 6 (none) and 7 + n
    /// (MIDI CC #n): a controller goes to the plugin only when it moves. They start at rest (bend centred, the rest 0),
    /// so a CC the song never moves is never sent: a plugin's own default stays (an expression CC #11 at 0 would mute
    /// it).
    controllers: [AtomicU32; CONTROLLERS],
    /// The plugin's slide range as the user set it, semitones ([`super::SLIDE_RANGES`]); 0: automatic.
    slide_range: AtomicU8,
    /// Where its slides have the plugin, which outlives an engine build as the plugin does. Taken only with the plugin's
    /// lock held, so nothing waits for it.
    bend: Mutex<Bend>,
    /// Its window is open: it may sound by itself (a key clicked there), so it never rests ([`Rest`]).
    awake: AtomicBool,
    /// An export plays the instance ([`Lent`]): no other engine calls it.
    lent: AtomicBool,
    /// It was played by an export since: its notes and tails go before anything else plays.
    stale: AtomicBool,
}

/// A plugin's running instance lent to an export's engine (WL Studio), until this goes. A fresh instance would render
/// what the plugin plays before its samples are loaded (a sampler loads them in its own time, while an export runs
/// faster than any song): silence. The song's own instance has them, as in other DAWs' exports.
pub(crate) struct Lent {
    plugin: SharedPlugin,
    params: Arc<ParamShared>,
    /// The params as the song has them, which it gets back.
    values: Box<[f32]>,
}

impl Lent {
    /// The instance `plugin`, to render at `rate` with the song's `values`; `None` when it is not running.
    pub(crate) fn take(
        plugin: &SharedPlugin,
        params: &Arc<ParamShared>,
        values: &[f32],
        rate: u32,
    ) -> Option<Self> {
        if params.lent.swap(true, Ordering::AcqRel) {
            return None;
        }
        let lent = Self {
            plugin: plugin.clone(),
            params: params.clone(),
            values: values.into(),
        };
        // From here on no other engine is in it. Dropped, `lent` gives it back.
        let mut p = plugin.lock().ok()?;
        if p.stopped().is_some() || !p.activate(rate) {
            drop(p);
            return None;
        }
        p.set_offline(true);
        drop(p);
        Some(lent)
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Ok(mut plugin) = self.plugin.lock() {
            plugin.set_offline(false);
        }
        for (index, &value) in self.values.iter().enumerate() {
            self.params.set(index, value);
        }
        self.params.stale.store(true, Ordering::Release);
        self.params.lent.store(false, Ordering::Release);
    }
}

/// How an engine has a plugin's instance.
pub(crate) enum Hold {
    /// The song's, in the engine that plays live.
    Live,
    /// An export's own.
    Own,
    /// The song's, lent to an export.
    Lent(#[allow(dead_code)] Lent),
}

impl Hold {
    /// This engine may not call the instance now: an export has it.
    fn waits(&self, params: &ParamShared) -> bool {
        matches!(self, Self::Live) && params.lent.load(Ordering::Acquire)
    }

    /// The instance, for a block: an export waits for it however long, live play for its share of the block.
    fn lock<'a, T: ?Sized>(&self, plugin: &'a Mutex<T>) -> Option<MutexGuard<'a, T>> {
        match self {
            Self::Live => lock_plugin(plugin),
            _ => plugin.lock().ok(),
        }
    }
}

/// `Smooth sound` (WL Studio): a plugin that has been silent for a while, with nothing to do, is not run until it has: its
/// share of the processor goes to those that sound.
#[derive(Default)]
struct Rest {
    /// Off in a render, which leaves out nothing.
    allowed: bool,
    /// One of the built-in plugins, which are known to stay silent: it rests with `Smooth sound` off too.
    ours: bool,
    /// The frames it has been silent for.
    silent: u64,
}

impl Rest {
    /// Silent this long, seconds, it rests.
    const AFTER: u64 = 4;

    fn rests(&self, params: &ParamShared, rate: u32) -> bool {
        self.allowed
            && (self.ours || honeydew_audio::ahead::on())
            && self.silent > Self::AFTER * u64::from(rate)
            && !params.any.load(Ordering::Relaxed)
            && !params.awake.load(Ordering::Relaxed)
    }

    /// A block of `left` and `right` went by.
    fn heard(&mut self, left: &[f32], right: &[f32]) {
        match left.iter().chain(right).all(|s| s.abs() < 1e-5) {
            true => self.silent += left.len() as u64,
            false => self.silent = 0,
        }
    }
}

/// Channel params 4..=134: Pitch Bend, Aftertouch, an unused one and the 128 MIDI CCs.
const CONTROLLERS: usize = 131;

impl ParamShared {
    /// For a plugin whose params are `values` now.
    pub(crate) fn new(values: &[f32]) -> Self {
        let atomics = |v: &[f32]| v.iter().map(|v| AtomicU32::new(v.to_bits())).collect();
        Self {
            sent: atomics(values),
            pending: atomics(values),
            dirty: values.iter().map(|_| AtomicBool::new(false)).collect(),
            any: AtomicBool::new(false),
            controllers: std::array::from_fn(|i| {
                AtomicU32::new(if i == 0 { 0.5f32 } else { 0.0 }.to_bits())
            }),
            slide_range: AtomicU8::new(0),
            bend: Mutex::new(Bend::new()),
            awake: AtomicBool::new(false),
            lent: AtomicBool::new(false),
            stale: AtomicBool::new(false),
        }
    }

    pub(crate) fn set_awake(&self, awake: bool) {
        self.awake.store(awake, Ordering::Relaxed);
    }

    pub(crate) fn lent(&self) -> bool {
        self.lent.load(Ordering::Relaxed)
    }

    pub(crate) fn set_slide_range(&self, semitones: u8) {
        self.slide_range.store(semitones, Ordering::Relaxed);
    }

    /// Whether channel param `index` moved from what was last sent to `value` (and is now sent).
    fn controller_moved(&self, index: usize, value: f32) -> bool {
        let Some(sent) = index.checked_sub(4).and_then(|i| self.controllers.get(i)) else {
            return false;
        };
        sent.swap(value.to_bits(), Ordering::Relaxed) != value.to_bits()
    }

    /// Param `index` is to be `value`: queued for the next block when the plugin has another value.
    fn set(&self, index: usize, value: f32) {
        let (Some(sent), Some(pending), Some(dirty)) = (
            self.sent.get(index),
            self.pending.get(index),
            self.dirty.get(index),
        ) else {
            return;
        };
        if sent.load(Ordering::Relaxed) == value.to_bits() && !dirty.load(Ordering::Relaxed) {
            return;
        }
        pending.store(value.to_bits(), Ordering::Relaxed);
        dirty.store(true, Ordering::Release);
        self.any.store(true, Ordering::Release);
    }

    /// The plugin has `value` for param `index` (set on the app thread, or reported by its editor).
    pub(crate) fn known(&self, index: usize, value: f32) {
        if let Some(sent) = self.sent.get(index) {
            sent.store(value.to_bits(), Ordering::Relaxed);
        }
    }

    /// Hands each queued param to `send` (index, value).
    fn flush(&self, mut send: impl FnMut(u32, f64)) {
        if !self.any.swap(false, Ordering::Acquire) {
            return;
        }
        for (i, dirty) in self.dirty.iter().enumerate() {
            if dirty.swap(false, Ordering::Acquire) {
                let bits = self.pending[i].load(Ordering::Relaxed);
                self.sent[i].store(bits, Ordering::Relaxed);
                send(i as u32, f64::from(f32::from_bits(bits)));
            }
        }
    }
}

/// The song position a plugin sees for a block at `context` (a transport call while it plays).
fn transport(context: &ProcessContext, numerator: u16) -> TransportInfo {
    let tempo = f64::from(context.tempo_bpm.max(1.0));
    let beats = context.start_beat.max(0.0);
    let bar_len = f64::from(numerator.max(1));
    let bar = (beats / bar_len).floor();
    TransportInfo {
        playing: true,
        tempo,
        frame: (beats * 60.0 / tempo * f64::from(context.sample_rate)) as u64,
        beats,
        bar_start: bar * bar_len,
        bar: bar as i32,
        numerator: numerator.max(1),
        denominator: 4,
        looping: None,
    }
}

/// A note event waiting for the next block.
#[derive(Clone, Copy)]
enum Pending {
    On(u8, f32),
    Off(u8),
    Midi([u8; 3]),
}

/// Most note events a block keeps while the instance is busy; later ones are dropped.
const QUEUE: usize = 512;

/// An instrument plugin in the engine.
pub(crate) struct PluginInstrument {
    plugin: SharedPlugin,
    params: Arc<ParamShared>,
    rate: u32,
    /// The song's beats per bar (TDIV byte 1), for the plugin's transport.
    numerator: u16,
    queue: [Pending; QUEUE],
    queued: usize,
    held: [bool; 128],
    /// #125: the keys started since the plugin last had no voices, held or ringing: a slide tunes their voices.
    ringing: [bool; 128],
    /// The slide's pitch offset in semitones the engine last set ([`Instrument::set_slide`]), until a block sends it.
    slide: Option<f32>,
    /// The song's master pitch, and the last slide's offset: together what the plugin's voices are tuned to.
    tuning: f32,
    slid: f32,
    /// The frames its sound lies behind.
    latency: usize,
    /// How the plugin takes a slide.
    glide: Glide,
    rest: Rest,
    hold: Hold,
    /// It has had a note: one that has not may play by itself, with the transport.
    played: bool,
    reset: bool,
    /// It takes the sustain pedal itself ([`Instrument::takes_pedal`]).
    pedal: bool,
    left: Vec<f32>,
    right: Vec<f32>,
}

/// Slides of a plugin without a tuning per note (WL Studio): pitch bend over the plugin's range. A slide that leaves the
/// range starts its notes again on a nearer key, where the bend has room, and glides on; so any plugin ends on the
/// slide's pitch, and one whose range covers the slide glides without a break. One that takes no bend steps by key.
struct Bend {
    /// The key each held key sounds on now.
    on: [u8; 128],
    velocity: [f32; 128],
    /// The keys the slide under way moves, by their semitones: those held when it began.
    base: i32,
    /// The bend last sent, −1 … 1 of the range.
    sent: f32,
    /// The range the plugin was last told ([`Bend::RANGE`]), 0 none.
    told: u8,
}

impl Bend {
    /// The range a plugin that says nothing has, by the MIDI standard.
    const DEFAULT: f32 = 2.0;

    fn new() -> Self {
        Self {
            on: std::array::from_fn(|k| k as u8),
            velocity: [0.0; 128],
            base: 0,
            sent: 0.0,
            told: 0,
        }
    }

    /// The semitones the plugin's bend spans each way: the user's setting, else the standard's.
    fn span(glide: Glide, set: u8) -> f32 {
        match (glide, set) {
            (Glide::Notes, 0) => 0.0,
            (_, 0) => Self::DEFAULT,
            (_, set) => f32::from(set),
        }
    }

    fn send(&mut self, plugin: &mut dyn os_host::Plugin, bend: f32) {
        if bend != self.sent {
            self.sent = bend;
            let v = ((bend * 8192.0).round() as i32 + 8192).clamp(0, 16383) as u16;
            plugin.midi(0, [0xE0, (v & 0x7F) as u8, (v >> 7) as u8]);
        }
    }

    /// Tells the plugin the range the user set, as MIDI does (RPN 0); a plugin that ignores it needs the same range set
    /// in its own window.
    fn tell(&mut self, plugin: &mut dyn os_host::Plugin, set: u8) {
        if set != self.told {
            self.told = set;
            let range = if set == 0 { Self::DEFAULT as u8 } else { set };
            for [cc, value] in [
                [101, 0],
                [100, 0],
                [6, range],
                [38, 0],
                [101, 127],
                [100, 127],
            ] {
                plugin.midi(0, [0xB0, cc, value]);
            }
        }
    }

    /// A new note starts unbent, and the slide before it is over.
    fn note_on(&mut self, plugin: &mut dyn os_host::Plugin, key: u8, velocity: f32) {
        self.send(plugin, 0.0);
        self.base = 0;
        // Its last note, slid to another key and not let go yet.
        let from = self.on[usize::from(key)];
        if from != key {
            plugin.note_off(0, from);
        }
        (self.on[usize::from(key)], self.velocity[usize::from(key)]) = (key, velocity);
    }

    /// The `held` keys glide to `pitch` semitones above their own.
    fn slide(
        &mut self,
        plugin: &mut dyn os_host::Plugin,
        held: &[bool; 128],
        pitch: f32,
        span: f32,
    ) {
        if (pitch - self.base as f32).abs() > span + 1e-3 {
            // As far ahead as the bend still reaches back from, so that the glide goes on without another start for long.
            let ahead = span.floor() * (pitch - self.base as f32).signum();
            self.base = (pitch + ahead).round() as i32;
            // Rounding may leave it just out of reach.
            if (pitch - self.base as f32).abs() > span {
                self.base = pitch.round() as i32;
            }
            let bend = if span > 0.0 {
                (pitch - self.base as f32) / span
            } else {
                0.0
            };
            self.send(plugin, bend.clamp(-1.0, 1.0));
            for key in (0..128u8).filter(|&k| held[usize::from(k)]) {
                let k = usize::from(key);
                let to = (i32::from(key) + self.base).clamp(0, 127) as u8;
                if to != self.on[k] {
                    let from = std::mem::replace(&mut self.on[k], to);
                    // The new note first: a legato patch glides on without a new attack.
                    plugin.note_on(0, to, self.velocity[k]);
                    plugin.note_off(0, from);
                }
            }
        } else if span > 0.0 {
            self.send(plugin, ((pitch - self.base as f32) / span).clamp(-1.0, 1.0));
        }
    }
}

impl PluginInstrument {
    pub(crate) fn new(
        plugin: SharedPlugin,
        params: Arc<ParamShared>,
        rate: u32,
        numerator: u16,
        max_block: usize,
        pedal: bool,
    ) -> Self {
        let (glide, latency) =
            (plugin.lock()).map_or((Glide::PerNote, 0), |p| (p.glide(), p.latency() as usize));
        Self {
            glide,
            tuning: 0.0,
            slid: 0.0,
            latency,
            rest: Rest::default(),
            hold: Hold::Live,
            played: false,
            plugin,
            params,
            rate,
            numerator,
            pedal,
            queue: [Pending::Off(0); QUEUE],
            queued: 0,
            held: [false; 128],
            ringing: [false; 128],
            slide: None,
            reset: false,
            left: vec![0.0; max_block.max(1)],
            right: vec![0.0; max_block.max(1)],
        }
    }

    /// Lets it rest while it is silent ([`Rest`]).
    pub(crate) fn resting(mut self, allowed: bool, ours: bool) -> Self {
        (self.rest.allowed, self.rest.ours) = (allowed, ours);
        self
    }

    /// Has the instance as `hold` says: one lent starts silent.
    pub(crate) fn held(mut self, hold: Hold) -> Self {
        self.reset = matches!(hold, Hold::Lent(_));
        self.hold = hold;
        self
    }

    fn push(&mut self, event: Pending) {
        if self.queued < QUEUE {
            self.queue[self.queued] = event;
            self.queued += 1;
        }
    }
}

impl Instrument for PluginInstrument {
    /// Param 0 is the module's Enable; `index` ≥ 1 is the plugin's param `index − 1`.
    fn set_parameter(&mut self, index: usize, value: f32) {
        if let Some(i) = index.checked_sub(1) {
            self.params.set(i, value);
        }
    }

    fn note_on(&mut self, key: u8, velocity: f32, _pan: f32) {
        let key = key.min(127);
        self.held[usize::from(key)] = true;
        self.ringing[usize::from(key)] = true;
        self.played = true;
        self.push(Pending::On(key, velocity.clamp(0.0, 1.0)));
    }

    fn note_off(&mut self, key: u8) {
        let key = key.min(127);
        self.held[usize::from(key)] = false;
        self.push(Pending::Off(key));
    }

    fn all_notes_off(&mut self) {
        for key in 0..128u8 {
            if std::mem::take(&mut self.held[usize::from(key)]) {
                self.push(Pending::Off(key));
            }
        }
    }

    fn reset(&mut self) {
        self.queued = 0;
        self.held = [false; 128];
        self.ringing = [false; 128];
        self.slide = None;
        self.reset = true;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], context: ProcessContext) {
        if self.hold.waits(&self.params) {
            self.queued = 0;
            return;
        }
        let idle = self.queued == 0 && self.slide.is_none() && !self.held.contains(&true);
        if idle && self.played && self.rest.rests(&self.params, self.rate) {
            return;
        }
        let Some(mut plugin) = self.hold.lock(&self.plugin) else {
            return;
        };
        self.reset |= self.params.stale.swap(false, Ordering::AcqRel);
        let mut bend = (self.params.bend.lock()).unwrap_or_else(|e| e.into_inner());
        if std::mem::take(&mut self.reset) {
            plugin.reset();
            bend.send(&mut *plugin, 0.0);
            *bend = Bend {
                told: bend.told,
                ..Bend::new()
            };
        }
        let range = self.params.slide_range.load(Ordering::Relaxed);
        // A range set by the user: its slides bend, also where the plugin says it tunes its notes.
        let bends = self.glide != Glide::PerNote || range != 0;
        if bends {
            bend.tell(&mut *plugin, range);
        }
        self.params.flush(|i, v| plugin.param(0, i, v));
        let mut started = false;
        for event in &self.queue[..self.queued] {
            match *event {
                Pending::On(key, velocity) => {
                    if bends {
                        bend.note_on(&mut *plugin, key, velocity);
                    }
                    self.slid = 0.0;
                    plugin.note_on(0, key, velocity);
                    // Out of tune with the song until the pitch below is sent.
                    if self.tuning != 0.0 {
                        match bends {
                            true => started = true,
                            false => plugin.tune(0, key, self.tuning),
                        }
                    }
                }
                // On the key it slid to.
                Pending::Off(key) => {
                    let at = &mut bend.on[usize::from(key)];
                    plugin.note_off(0, std::mem::replace(at, key));
                }
                Pending::Midi(message) => plugin.midi(0, message),
            }
        }
        self.queued = 0;
        // Slides as the built-in synths take them: each voice sounding is tuned to the offset, a new one starts at 0.
        if started && self.slide.is_none() {
            self.slide = Some(self.slid);
        }
        if let Some(pitch) = self.slide.take() {
            self.slid = pitch;
            let pitch = pitch + self.tuning;
            if bends {
                let span = Bend::span(self.glide, range);
                bend.slide(&mut *plugin, &self.held, pitch, span);
            } else {
                for key in (0..128u8).filter(|&k| self.ringing[usize::from(k)]) {
                    plugin.tune(0, key, pitch);
                }
            }
        }
        for (out_l, out_r) in left
            .chunks_mut(self.left.len())
            .zip(right.chunks_mut(self.right.len()))
        {
            if context.playing {
                plugin.transport(&transport(&context, self.numerator));
            }
            let n = out_l.len();
            let (l, r) = (&mut self.left[..n], &mut self.right[..n]);
            l.fill(0.0);
            r.fill(0.0);
            plugin.process(self.rate, l, r);
            self.rest.heard(l, r);
            for (o, s) in out_l.iter_mut().zip(l.iter()) {
                *o += s;
            }
            for (o, s) in out_r.iter_mut().zip(r.iter()) {
                *o += s;
            }
        }
        if plugin.voices() == 0 {
            self.ringing = self.held;
        }
    }

    /// Pitch Bend (4), Aftertouch (5) and MIDI CC #n (7 + n) as MIDI messages, each when it moves.
    fn set_controller(&mut self, index: usize, value: f32) {
        let value = value.clamp(0.0, 1.0);
        if !self.params.controller_moved(index, value) {
            return;
        }
        let byte = (value * 127.0).round() as u8;
        let message = match index {
            4 => {
                let bend = (value * 16383.0).round() as u16;
                [0xE0, (bend & 0x7F) as u8, (bend >> 7) as u8]
            }
            5 => [0xD0, byte, 0],
            7..=134 => [0xB0, (index - 7) as u8, byte],
            _ => return,
        };
        self.push(Pending::Midi(message));
    }

    fn set_tuning(&mut self, semitones: f32) {
        if semitones != self.tuning {
            self.tuning = semitones;
            self.slide.get_or_insert(self.slid);
        }
    }

    fn latency(&self) -> usize {
        self.latency
    }

    /// CC #64 reaches it as any CC (the engine sends it only to an instrument that takes the pedal).
    fn takes_pedal(&self) -> bool {
        self.pedal
    }

    /// #125: the pitch offset tunes the plugin's voices (`tune`, a tuning expression) at the next block, or bends them
    /// where the plugin has no such tuning ([`Bend`]). A plugin
    /// has no per-voice velocity, and a voice's pan only at its start, so a slide's pan and velocity are not sent.
    fn set_slide(&mut self, pitch: f32, _pan: f32, _velocity: f32) {
        if pitch.is_finite() {
            self.slide = Some(pitch);
        }
    }
}

/// An effect plugin in the engine.
pub(crate) struct PluginEffect {
    plugin: SharedPlugin,
    params: Arc<ParamShared>,
    rate: u32,
    numerator: u16,
    reset: bool,
    /// A controller plugin's output 0 as its last block left it ([`ExternalEffect::control`]).
    control: Option<f32>,
    rest: Rest,
    hold: Hold,
    latency: usize,
}

impl PluginEffect {
    pub(crate) fn new(
        plugin: SharedPlugin,
        params: Arc<ParamShared>,
        rate: u32,
        numerator: u16,
    ) -> Self {
        let latency = plugin.lock().map_or(0, |p| p.latency() as usize);
        Self {
            latency,
            plugin,
            params,
            rate,
            numerator,
            reset: false,
            control: None,
            rest: Rest::default(),
            hold: Hold::Live,
        }
    }

    /// As [`PluginInstrument::held`].
    pub(crate) fn held(mut self, hold: Hold) -> Self {
        self.reset = matches!(hold, Hold::Lent(_));
        self.hold = hold;
        self
    }

    /// Lets it rest while it is silent ([`Rest`]).
    pub(crate) fn resting(mut self, allowed: bool, ours: bool) -> Self {
        (self.rest.allowed, self.rest.ours) = (allowed, ours);
        self
    }
}

impl ExternalEffect for PluginEffect {
    fn set_parameter(&mut self, index: usize, value: f32) {
        if let Some(i) = index.checked_sub(1) {
            self.params.set(i, value);
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32], context: ProcessContext) {
        self.process_keyed(left, right, None, context);
    }

    /// The key goes to the plugin's sidechain input (`os_host::Plugin::sidechain`).
    fn process_keyed(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        key: Option<(&[f32], &[f32])>,
        context: ProcessContext,
    ) {
        if self.hold.waits(&self.params) {
            return;
        }
        // Sound going in wakes it; silent on both sides it may rest.
        let silent = |s: &[f32]| s.iter().all(|s| s.abs() < 1e-5);
        let quiet = silent(left) && silent(right) && key.is_none_or(|k| silent(k.0) && silent(k.1));
        if !quiet {
            self.rest.silent = 0;
        } else if self.control.is_none() && self.rest.rests(&self.params, self.rate) {
            return;
        }
        let Some(mut plugin) = self.hold.lock(&self.plugin) else {
            return;
        };
        self.reset |= self.params.stale.swap(false, Ordering::AcqRel);
        if std::mem::take(&mut self.reset) {
            plugin.reset_fx();
        }
        self.params.flush(|i, v| plugin.param_fx(0, i, v));
        if context.playing {
            plugin.transport_fx(&transport(&context, self.numerator));
        }
        plugin.process_fx_keyed(self.rate, left, right, key);
        self.control = plugin.control_fx(0);
        if quiet {
            self.rest.heard(left, right);
        }
    }

    fn reset(&mut self) {
        self.reset = true;
    }

    fn latency(&self) -> usize {
        self.latency
    }

    fn control(&self) -> Option<f32> {
        self.control
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod wait_tests {
    use super::*;

    /// A plugin that keeps what it is told: notes on and off, bends, tunings and controllers.
    struct Told(Glide, Vec<String>);

    impl os_engine::Instrument for Told {
        fn note_on(&mut self, _: u32, key: u8, _: f32) {
            self.1.push(format!("on {key}"));
        }
        fn note_off(&mut self, _: u32, key: u8) {
            self.1.push(format!("off {key}"));
        }
        fn tune(&mut self, _: u32, key: u8, semitones: f32) {
            self.1.push(format!("tune {key} {semitones}"));
        }
        fn midi(&mut self, _: u32, [status, a, b]: [u8; 3]) {
            let bend = (i32::from(b) << 7 | i32::from(a)) - 8192;
            self.1.push(match status {
                0xE0 => format!("bend {bend}"),
                _ => format!("cc {a} {b}"),
            });
        }
        fn process(&mut self, _: u32, _: &mut [f32], _: &mut [f32]) {}
        fn active(&self) -> bool {
            true
        }
        fn voices(&self) -> usize {
            1
        }
        fn reset(&mut self) {}
    }
    impl os_engine::HostedEffect for Told {
        fn process_fx(&mut self, _: u32, _: &mut [f32], _: &mut [f32]) {}
        fn reset_fx(&mut self) {}
    }
    impl os_host::Plugin for Told {
        fn desc(&self) -> &os_host::Descriptor {
            unreachable!()
        }
        fn glide(&self) -> Glide {
            self.0
        }
        fn activate(&mut self, _: u32) -> bool {
            true
        }
        fn idle(&mut self) {}
        fn has_editor(&self) -> bool {
            false
        }
        fn editor_open(&self) -> bool {
            false
        }
        fn open_editor(&mut self, _: *mut std::ffi::c_void, _: f32) -> Result<(u32, u32), String> {
            Err(String::new())
        }
        fn editor_size(&self) -> Option<(u32, u32)> {
            None
        }
        fn close_editor(&mut self) {}
        fn save_state(&self) -> Option<Vec<u8>> {
            Some(self.1.join(", ").into_bytes())
        }
        fn load_state(&mut self, _: &[u8]) -> bool {
            self.1.clear();
            true
        }
    }

    /// What a plugin that glides by `glide` is told for note 60 and its slides to `pitches`, one a block, then its end
    /// and another note, with the user's range `range`.
    fn slid(glide: Glide, range: u8, pitches: &[f32]) -> String {
        let plugin: SharedPlugin = Arc::new(Mutex::new(Told(glide, Vec::new())));
        let params = Arc::new(ParamShared::new(&[]));
        params.set_slide_range(range);
        let mut played = PluginInstrument::new(plugin.clone(), params, 48_000, 4, 64, true);
        let mut block = |f: &mut dyn FnMut(&mut PluginInstrument)| {
            f(&mut played);
            let context = ProcessContext {
                sample_rate: 48_000.0,
                tempo_bpm: 120.0,
                start_beat: 0.0,
                playing: false,
            };
            played.process(&mut [0.0; 64], &mut [0.0; 64], context);
        };
        block(&mut |p| p.note_on(60, 1.0, 0.5));
        for &pitch in pitches {
            block(&mut |p| p.set_slide(pitch, 0.0, 0.0));
        }
        block(&mut |p| p.note_off(60));
        block(&mut |p| p.note_on(62, 1.0, 0.5));
        String::from_utf8(plugin.lock().unwrap().save_state().unwrap()).unwrap()
    }

    #[test]
    fn a_plugin_that_tunes_its_notes_gets_each_slide_as_a_tuning() {
        let told = slid(Glide::PerNote, 0, &[6.0, 12.0]);
        assert_eq!(told, "on 60, tune 60 6, tune 60 12, off 60, on 62");
    }

    /// Within its 2 semitones the bend alone glides, and the next note starts unbent. Past them the note starts again on
    /// a key the bend reaches the slide from, and its end is that key's.
    #[test]
    fn a_plugin_without_tunings_bends_and_ends_on_the_slides_pitch() {
        let told = slid(Glide::Bend, 0, &[1.0, 2.0]);
        assert_eq!(told, "on 60, bend 4096, bend 8191, off 60, bend 0, on 62");
        let told = slid(Glide::Bend, 0, &[1.0, 3.0, 5.0, 7.0]);
        assert_eq!(
            told,
            "on 60, bend 4096, bend -8192, on 65, off 60, bend 0, bend 8191, off 65, bend 0, on 62"
        );
    }

    /// The range the user set: the plugin is told it (RPN 0), and an octave glides without another start.
    #[test]
    fn a_set_slide_range_bends_a_whole_octave() {
        let told = slid(Glide::Bend, 12, &[6.0, 12.0]);
        let rpn = "cc 101 0, cc 100 0, cc 6 12, cc 38 0, cc 101 127, cc 100 127";
        assert_eq!(
            told,
            format!("{rpn}, on 60, bend 4096, bend 8191, off 60, bend 0, on 62")
        );
        assert!(slid(Glide::PerNote, 12, &[12.0]).contains("bend 8191"));
    }

    /// WL Studio: an export plays the song's own instance. Meanwhile the live engine neither calls it nor keeps notes for
    /// later, and afterwards the instance has the song's params again and starts afresh.
    #[test]
    fn an_export_borrows_the_running_plugin_and_gives_it_back() {
        let plugin: SharedPlugin = Arc::new(Mutex::new(Told(Glide::PerNote, Vec::new())));
        let params = Arc::new(ParamShared::new(&[0.25, 0.5]));
        let new = || PluginInstrument::new(plugin.clone(), params.clone(), 48_000, 4, 64, true);
        let context = ProcessContext {
            sample_rate: 48_000.0,
            tempo_bpm: 120.0,
            start_beat: 0.0,
            playing: false,
        };
        let block = |of: &mut PluginInstrument| of.process(&mut [0.0; 64], &mut [0.0; 64], context);
        let told = || String::from_utf8(plugin.lock().unwrap().save_state().unwrap()).unwrap();
        let mut live = new();
        let lent = Lent::take(&plugin, &params, &[0.25, 0.5], 48_000).unwrap();
        assert!(Lent::take(&plugin, &params, &[], 48_000).is_none(), "once");
        let mut export = new().held(Hold::Lent(lent));
        live.note_on(40, 1.0, 0.5);
        block(&mut live);
        assert_eq!(told(), "");
        export.note_on(60, 1.0, 0.5);
        export.set_parameter(1, 0.9);
        block(&mut export);
        assert_eq!(told(), "on 60");
        drop(export);
        assert_eq!(
            f32::from_bits(params.pending[0].load(Ordering::Relaxed)),
            0.25
        );
        assert!(
            params.dirty[0].load(Ordering::Relaxed) && !params.dirty[1].load(Ordering::Relaxed)
        );
        assert!(params.stale.load(Ordering::Relaxed));
        live.note_on(41, 1.0, 0.5);
        block(&mut live);
        assert_eq!(told(), "on 60, on 41", "the note from before is gone");
        assert!(!params.stale.load(Ordering::Relaxed));
    }

    /// The workers wait for a plugin as the thread they render for does.
    #[test]
    fn a_shared_wait_window_lasts_as_long_as_its_guard() {
        let callback = begin_callback(1024, 48_000.0);
        let wait = wait_window();
        std::thread::spawn(move || {
            assert_eq!(LOCK_DEADLINE.get(), None);
            let guard = share_wait(wait);
            assert_eq!(LOCK_DEADLINE.get(), wait.0);
            drop(guard);
            assert_eq!(LOCK_DEADLINE.get(), None);
        })
        .join()
        .unwrap();
        drop(callback);
    }

    #[test]
    fn a_plugin_rests_only_after_seconds_of_silence_with_nothing_to_do() {
        honeydew_audio::ahead::set(true);
        let params = ParamShared::new(&[0.5]);
        let mut rest = Rest {
            allowed: true,
            ours: false,
            silent: 0,
        };
        rest.heard(&[0.0; 512], &[0.0; 512]);
        assert!(!rest.rests(&params, 48_000));
        rest.silent = 5 * 48_000;
        assert!(rest.rests(&params, 48_000));
        params.set(0, 0.7);
        assert!(!rest.rests(&params, 48_000), "a param moved");
        params.flush(|_, _| {});
        params.set_awake(true);
        assert!(!rest.rests(&params, 48_000), "its window is open");
        params.set_awake(false);
        rest.heard(&[0.5; 512], &[0.0; 512]);
        assert!(!rest.rests(&params, 48_000), "it sounded");
        rest = Rest {
            allowed: false,
            ours: true,
            silent: 5 * 48_000,
        };
        assert!(!rest.rests(&params, 48_000), "never in a render");
        honeydew_audio::ahead::set(false);
    }

    #[test]
    fn a_plugin_that_takes_neither_steps_by_key() {
        let told = slid(Glide::Notes, 0, &[0.4, 1.0, 2.0]);
        assert_eq!(told, "on 60, on 61, off 60, on 62, off 61, off 62, on 62");
    }

    #[test]
    fn budget_is_shared_and_scales_down_for_small_buffers() {
        assert_eq!(wait_limit(1024, 48_000.0), Duration::from_millis(3));
        assert!(wait_limit(128, 48_000.0) < Duration::from_millis(1));
        assert!(wait_limit(128, 48_000.0) > Duration::ZERO);
        assert_eq!(wait_limit(0, 48_000.0), Duration::ZERO);
        assert_eq!(wait_limit(1024, 0.0), Duration::ZERO);

        let callback = begin_callback(1024, 48_000.0);
        let deadline = LOCK_DEADLINE.get();
        assert!(deadline.is_some());
        assert_eq!(LOCK_DEADLINE.get(), deadline);
        drop(callback);
        assert_eq!(LOCK_DEADLINE.get(), None);
    }
}
