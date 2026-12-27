//! Sound rendered ahead of the device (WL Studio): a thread of its own keeps up to [`FRAMES`] of finished sound
//! queued, and the device's callback only copies it out. A moment in which the song takes longer to render than to play,
//! or the app keeps the processor busy, uses up the queue instead of breaking the sound. What it costs is that changes
//! are heard that much later while the song plays, so it is a setting ([`set`]), and the queue is short ([`SHORT`]) while
//! the transport stands or something records ([`set_short`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// Queued while the transport runs, frames: 512 ms at 48 kHz.
pub const FRAMES: usize = 24_576;
/// The most queued: a queue that ran out grows by half, up to this (0.85 s at 48 kHz), which the output clock's ring
/// holds beside a device's own latency (`device::LATENCY_SLOTS`).
pub const MOST: usize = 40_960;
/// The least kept queued, frames: 43 ms at 48 kHz (and two of the device's callbacks, where those are longer).
pub const SHORT: usize = 2048;
/// The frames the old sound fades out over when the queue is dropped ([`Queue::drop_queued`]).
const FADE: usize = 256;

static ON: AtomicBool = AtomicBool::new(false);
static KEEP_SHORT: AtomicBool = AtomicBool::new(false);

/// Whether the outputs opened from now on render ahead.
pub fn set(on: bool) {
    ON.store(on && cfg!(not(target_arch = "wasm32")), Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Keeps the queue short also while the transport runs: a recording hears itself.
pub fn set_short(short: bool) {
    KEEP_SHORT.store(short, Ordering::Relaxed);
}

pub(crate) fn short() -> bool {
    KEEP_SHORT.load(Ordering::Relaxed)
}

thread_local! {
    static AHEAD: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// How long this thread may wait for something now, as it renders ahead: until the queue runs low. `None` on any other
/// thread, a device's callback too, which must not wait.
pub fn patience() -> Option<Duration> {
    AHEAD.get()
}

pub(crate) fn set_patience(queued: Duration) {
    AHEAD.set(Some(queued.mul_f32(0.6)));
}

/// The queue of interleaved samples: one thread writes, one reads, neither waits.
pub(crate) struct Queue {
    samples: Box<[AtomicU32]>,
    channels: usize,
    /// Samples written and read so far.
    written: AtomicU64,
    read: AtomicU64,
    /// The reader goes on from here, past what was queued before.
    from: AtomicU64,
    /// The device's largest callback so far, frames.
    callback: AtomicU32,
    /// The frames to queue while the transport runs: [`FRAMES`], more once that ran out.
    long: AtomicUsize,
}

impl Queue {
    pub fn new(channels: usize) -> Self {
        Self {
            samples: (0..(2 * MOST * channels).next_power_of_two())
                .map(|_| AtomicU32::new(0))
                .collect(),
            channels: channels.max(1),
            written: AtomicU64::new(0),
            read: AtomicU64::new(0),
            from: AtomicU64::new(0),
            callback: AtomicU32::new(0),
            long: AtomicUsize::new(FRAMES),
        }
    }

    fn at(&self, sample: u64) -> &AtomicU32 {
        &self.samples[(sample & (self.samples.len() as u64 - 1)) as usize]
    }

    /// The frames queued to be heard.
    pub fn queued(&self) -> usize {
        let from = (self.read.load(Ordering::Acquire)).max(self.from.load(Ordering::Relaxed));
        (self.written.load(Ordering::Relaxed).saturating_sub(from)) as usize / self.channels
    }

    /// The frames to keep queued now: long while the transport is `rolling`.
    pub fn target(&self, rolling: bool) -> usize {
        let least = SHORT.max(2 * self.callback.load(Ordering::Relaxed) as usize);
        match rolling && !short() {
            true => self.long.load(Ordering::Relaxed).max(least),
            false => least,
        }
        .min(self.samples.len() / self.channels / 2)
    }

    /// Writer: queues `samples`. What does not fit is dropped; the writer keeps to [`Self::target`], so all fits.
    pub fn write(&self, samples: &[f32]) {
        let at = self.written.load(Ordering::Relaxed);
        let used = at - self.read.load(Ordering::Acquire);
        let room = self.samples.len() - used as usize;
        let samples = &samples[..samples.len().min(room / self.channels * self.channels)];
        for (i, s) in samples.iter().enumerate() {
            self.at(at + i as u64).store(s.to_bits(), Ordering::Relaxed);
        }
        self.written
            .store(at + samples.len() as u64, Ordering::Release);
    }

    /// Writer: what is queued is not heard any more (Stop, a seek); the reader fades out of it.
    pub fn drop_queued(&self) {
        let at = self.written.load(Ordering::Relaxed);
        self.from.store(at, Ordering::Release);
    }

    /// Reader: the next `output`, silence where the queue is short. Whether it was, once anything had been queued.
    pub fn read(&self, output: &mut [f32]) -> bool {
        let frames = (output.len() / self.channels) as u32;
        self.callback.fetch_max(frames, Ordering::Relaxed);
        // Before `written`, which is then no less.
        let from = self.from.load(Ordering::Acquire);
        let written = self.written.load(Ordering::Acquire);
        let old = self.read.load(Ordering::Relaxed);
        let at = old.max(from);
        let n = (written.saturating_sub(at) as usize).min(output.len());
        for (i, o) in output.iter_mut().enumerate() {
            *o = match i < n {
                true => f32::from_bits(self.at(at + i as u64).load(Ordering::Relaxed)),
                false => 0.0,
            };
        }
        // Out of the sound dropped, and into the new one.
        let fade = ((at - old) as usize / self.channels).min(FADE);
        for (i, o) in (output.iter_mut().enumerate()).take(fade * self.channels) {
            let k = (i / self.channels) as f32 / fade as f32;
            let was = f32::from_bits(self.at(old + i as u64).load(Ordering::Relaxed));
            *o = *o * k + was * (1.0 - k);
        }
        self.read.store(at + n as u64, Ordering::Release);
        let short = n < output.len() && written > 0;
        // It ran out: keep more from now on.
        if short {
            let long = self.long.load(Ordering::Relaxed);
            (self.long).store((long + long / 2).min(MOST), Ordering::Relaxed);
        }
        short
    }
}

/// The render thread of a stream: ends, and is waited for, when dropped with the stream's callback.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Thread {
    pub queue: Arc<Queue>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Thread {
    /// Runs `step` over and over on a thread of its own: it renders one block into the queue, or says that the queue is
    /// full (`false`), and the thread sleeps until the device has read some ([`Self::wake`]).
    pub fn start(
        queue: Arc<Queue>,
        mut step: impl FnMut(&Queue) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, written) = (stop.clone(), queue.clone());
        let handle = std::thread::Builder::new()
            .name("wl-render-ahead".into())
            .spawn(move || {
                AHEAD.set(Some(Duration::ZERO));
                raise_priority();
                while !stopped.load(Ordering::Acquire) {
                    if !step(&written) {
                        std::thread::park_timeout(Duration::from_millis(100));
                    }
                }
            })?;
        Ok(Self {
            queue,
            stop,
            handle: Some(handle),
        })
    }

    pub fn wake(&self) {
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Thread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Puts this thread before the app's drawing, as far as the system lets it: a refusal changes nothing.
#[cfg(not(target_arch = "wasm32"))]
fn raise_priority() {
    // SAFETY: both calls only set the calling thread's own scheduling.
    #[cfg(any(target_os = "android", target_os = "linux"))]
    unsafe {
        // Android's audio thread priority.
        libc::setpriority(libc::PRIO_PROCESS, 0, -16);
    }
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_keeps_its_order_and_a_drop_fades_into_what_follows() {
        let queue = Queue::new(2);
        let mut out = vec![9.0; 8];
        assert!(!queue.read(&mut out), "nothing queued yet is no underrun");
        assert_eq!(out, [0.0; 8]);
        queue.write(&[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(queue.queued(), 2);
        assert!(queue.read(&mut out), "short");
        assert_eq!(out[..5], [1.0, 2.0, 3.0, 4.0, 0.0]);
        // Dropped: the old sound fades out over FADE frames, into the new.
        queue.write(&vec![1.0; 4 * FADE]);
        queue.drop_queued();
        assert_eq!(queue.queued(), 0);
        queue.write(&vec![0.0; 4 * FADE]);
        let mut out = vec![9.0; 4 * FADE];
        assert!(!queue.read(&mut out));
        assert_eq!((out[0], out[FADE], out[2 * FADE]), (1.0, 0.5, 0.0));
        assert_eq!(queue.queued(), 0);
    }

    #[test]
    fn the_queue_wraps_and_never_overruns() {
        let queue = Queue::new(1);
        let mut out = vec![0.0; 700];
        for round in 0..200 {
            queue.write(&vec![round as f32; 700]);
            assert!(!queue.read(&mut out));
            assert!(out.iter().all(|&s| s == round as f32), "{round}");
        }
        for _ in 0..200 {
            queue.write(&vec![5.0; 1000]);
        }
        assert_eq!(queue.queued(), queue.samples.len());
    }

    #[test]
    fn it_queues_far_ahead_only_while_the_transport_rolls() {
        let queue = Queue::new(2);
        assert_eq!((queue.target(false), queue.target(true)), (SHORT, FRAMES));
        // Running out makes it queue more, up to a limit.
        queue.write(&[0.0; 2]);
        for more in [FRAMES * 3 / 2, MOST, MOST] {
            assert!(queue.read(&mut [0.0; 8]));
            assert_eq!(queue.target(true), more);
        }
        queue.read(&mut vec![0.0; 2 * 3000]);
        assert_eq!(queue.target(false), 6000);
    }

    /// Blocks that take longer than they play, now and then, reach the device unbroken.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn slow_blocks_do_not_break_the_sound() {
        use std::time::Instant;
        let queue = Arc::new(Queue::new(1));
        let mut n = 0u32;
        let thread = Thread::start(queue.clone(), move |queue| {
            assert!(patience().is_some());
            if queue.queued() >= queue.target(true) {
                return false;
            }
            // A stall of 100 ms every 200th block (2 s of sound).
            if n % (200 * 512) == 100 * 512 {
                std::thread::sleep(Duration::from_millis(100));
            }
            let block: Vec<f32> = (0..512).map(|i| (n + i) as f32).collect();
            n += 512;
            queue.write(&block);
            true
        })
        .unwrap();
        while queue.queued() < FRAMES {
            std::thread::sleep(Duration::from_millis(1));
        }
        // 2.6 s of 10 ms callbacks at 48 kHz.
        let (start, mut expected) = (Instant::now(), 0u32);
        let mut out = [0.0; 480];
        for i in 0..260u32 {
            assert!(
                !thread.queue.read(&mut out),
                "callback {i} found too little"
            );
            thread.wake();
            for s in out {
                assert_eq!(s, expected as f32);
                expected += 1;
            }
            let next = start + Duration::from_millis(10) * (i + 1);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
}
