//! One of the plugins: its table of settings as a [`Spec`], and the nih-plug plugin over its [`Engine`].

use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use lemon_small_fx::params::{self, FxParams};
use lemon_small_fx::{Control, MAX, Setting, Shared, Spec, editor};
use nih_plug::prelude::*;

use crate::unit::Unit;

/// A setting: its id, name, caption, range, start and how it reads.
pub struct Param {
    pub id: &'static str,
    pub name: &'static str,
    pub caption: &'static str,
    pub range: (i32, i32),
    pub start: i32,
    pub unit: Unit,
}

pub const fn param(
    id: &'static str,
    name: &'static str,
    caption: &'static str,
    range: (i32, i32),
    start: i32,
    unit: Unit,
) -> Param {
    Param {
        id,
        name,
        caption,
        range,
        start,
        unit,
    }
}

pub const fn settings<const N: usize>(table: &[Param; N]) -> [Setting; N] {
    let mut out = [const {
        Setting {
            id: "",
            name: "",
            range: (0, 1),
            start: 0,
            magnet: None,
        }
    }; N];
    let mut i = 0;
    while i < N {
        let p = &table[i];
        // A knob with a middle lands on it.
        let magnet = match p.unit {
            Unit::Balance => Some((p.range.0 + p.range.1) / 2),
            _ => None,
        };
        out[i] = Setting {
            id: p.id,
            name: p.name,
            range: p.range,
            start: p.start,
            magnet,
        };
        i += 1;
    }
    out
}

/// A tile's size and the gap between two, and the edge.
const TILE: (f32, f32) = (140.0, 46.0);
const GAP: f32 = 6.0;
const EDGE: f32 = 8.0;

/// The settings as a grid of tiles, `columns` across, under `top` pixels for a display.
pub const fn tiles<const N: usize>(table: &[Param; N], columns: usize, top: f32) -> [Control; N] {
    let mut out = [const {
        Control::Tile {
            id: "",
            x0: 0.0,
            y0: 0.0,
            x1: 0.0,
            y1: 0.0,
            caption: "",
        }
    }; N];
    let mut i = 0;
    while i < N {
        let x0 = EDGE + (TILE.0 + GAP) * (i % columns) as f32;
        let y0 = EDGE + top + (TILE.1 + GAP) * (i / columns) as f32;
        out[i] = Control::Tile {
            id: table[i].id,
            x0,
            y0,
            x1: x0 + TILE.0 - 1.0,
            y1: y0 + TILE.1 - 1.0,
            caption: table[i].caption,
        };
        i += 1;
    }
    out
}

/// The editor's width for `columns` tiles.
pub const fn width(columns: usize) -> f32 {
    2.0 * EDGE + (TILE.0 + GAP) * columns as f32 - GAP
}

/// Where the hint's line starts under `rows` rows of tiles and a display of `top` pixels.
pub const fn foot(rows: usize, top: f32) -> f32 {
    EDGE + top + (TILE.1 + GAP) * rows as f32 + 2.0
}

/// Where the song is for a block: its tempo, and its beat while it plays.
#[derive(Clone, Copy)]
pub struct Song {
    pub tempo: f64,
    pub beat: Option<f64>,
}

/// The sound of a plugin.
pub trait Engine: Send {
    /// New settings, in the table's order: they act from this block on.
    fn set(&mut self, v: &[i32]);
    /// The saved state, where it holds more than the settings.
    fn state(&mut self, _state: &[u8]) {}
    fn reset(&mut self);
    fn process(&mut self, left: &mut [f32], right: &mut [f32], song: Song);
    fn note_on(&mut self, _key: u8, _velocity: f32) {}
    fn note_off(&mut self, _key: u8) {}
    /// The notes of `key` sound this many semitones off it.
    fn tune(&mut self, _key: u8, _semitones: f32) {}
    fn bend(&mut self, _semitones: f32) {}
    /// Something still sounds.
    fn sounds(&self) -> bool {
        true
    }
}

pub trait StockKind: 'static + Send + Sync {
    const SPEC: &'static Spec;
    const CLAP_ID: &'static str;
    const ABOUT: &'static str;
    const INSTRUMENT: bool;
    fn engine(rate: f32) -> Box<dyn Engine>;
}

pub struct Stock<K: StockKind> {
    params: Arc<FxParams>,
    shared: Arc<Shared>,
    engine: Option<Box<dyn Engine>>,
    rate: f32,
    raw: Vec<u8>,
    raw_seen: u64,
    kind: PhantomData<K>,
}

impl<K: StockKind> Default for Stock<K> {
    fn default() -> Self {
        Self {
            params: Arc::new(FxParams::new(K::SPEC)),
            shared: Arc::new(Shared::default()),
            engine: None,
            rate: 0.0,
            raw: params::default_state(K::SPEC),
            raw_seen: u64::MAX,
            kind: PhantomData,
        }
    }
}

impl<K: StockKind> Stock<K> {
    /// The settings as they stand reach the engine, the saved state too where it changed.
    fn update(&mut self) {
        let version = self.params.raw_version.load(Ordering::Acquire);
        let fresh = version != self.raw_seen;
        if fresh && let Ok(raw) = self.params.raw.try_read() {
            self.raw.clone_from(&raw);
            self.raw_seen = version;
        }
        let values: [i32; MAX] = self.params.settings(&self.raw);
        if let Some(engine) = &mut self.engine {
            if fresh {
                engine.state(&self.raw);
            }
            engine.set(&values[..K::SPEC.settings.len()]);
        }
    }
}

impl<K: StockKind> Plugin for Stock<K> {
    const NAME: &'static str = K::SPEC.name;
    const VENDOR: &'static str = "WL Studio";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: if K::INSTRUMENT {
            None
        } else {
            NonZeroU32::new(2)
        },
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];
    const MIDI_INPUT: MidiConfig = if K::INSTRUMENT {
        MidiConfig::MidiCCs
    } else {
        MidiConfig::None
    };
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let (params, shared) = (self.params.clone(), self.shared.clone());
        Some(Box::new(editor::FxEditor::new(K::SPEC, params, shared)))
    }

    fn initialize(
        &mut self,
        _: &AudioIOLayout,
        config: &BufferConfig,
        _: &mut impl InitContext<Self>,
    ) -> bool {
        self.shared
            .rate
            .store(config.sample_rate.round() as u32, Ordering::Relaxed);
        if self.engine.is_none() || self.rate != config.sample_rate {
            self.rate = config.sample_rate;
            self.engine = Some(K::engine(config.sample_rate));
        }
        self.raw_seen = u64::MAX;
        self.update();
        true
    }

    fn reset(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _: &mut AuxiliaryBuffers,
        ctx: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.update();
        let Some(engine) = &mut self.engine else {
            return ProcessStatus::Normal;
        };
        let transport = ctx.transport();
        let mut song = Song {
            tempo: transport.tempo.unwrap_or(120.0).clamp(10.0, 999.0),
            beat: (transport.pos_beats()).filter(|_| transport.playing),
        };
        let beats = song.tempo / 60.0 / f64::from(self.rate);
        let frames = buffer.samples();
        let [left, right, ..] = buffer.as_slice() else {
            return ProcessStatus::Normal;
        };
        let mut at = 0;
        let mut play = |engine: &mut Box<dyn Engine>, at: &mut usize, to: usize| {
            if to > *at {
                engine.process(&mut left[*at..to], &mut right[*at..to], song);
                song.beat = song.beat.map(|b| b + (to - *at) as f64 * beats);
                *at = to;
            }
        };
        while let Some(event) = ctx.next_event() {
            play(engine, &mut at, (event.timing() as usize).min(frames));
            match event {
                NoteEvent::NoteOn { note, velocity, .. } => engine.note_on(note, velocity),
                NoteEvent::NoteOff { note, .. } => engine.note_off(note),
                NoteEvent::Choke { .. } | NoteEvent::MidiCC { cc: 120 | 123, .. } => engine.reset(),
                NoteEvent::PolyTuning { note, tuning, .. } => engine.tune(note, tuning),
                NoteEvent::MidiPitchBend { value, .. } => engine.bend(4.0 * value - 2.0),
                _ => {}
            }
        }
        play(engine, &mut at, frames);
        match engine.sounds() {
            true => ProcessStatus::KeepAlive,
            false => ProcessStatus::Normal,
        }
    }
}

impl<K: StockKind> ClapPlugin for Stock<K> {
    const CLAP_ID: &'static str = K::CLAP_ID;
    const CLAP_DESCRIPTION: Option<&'static str> = Some(K::ABOUT);
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = if K::INSTRUMENT {
        &[
            ClapFeature::Instrument,
            ClapFeature::Synthesizer,
            ClapFeature::Stereo,
        ]
    } else {
        &[ClapFeature::AudioEffect, ClapFeature::Stereo]
    };
}

/// A plugin of the table: its module with `SPEC`, the plugin type and its CLAP entry.
#[macro_export]
macro_rules! stock {
    (
        $module:ident, $name:literal, $word:literal, $id:literal, $about:literal,
        instrument: $instrument:expr, columns: $columns:expr, top: $top:expr,
        version: $version:expr, fields: $fields:expr, tail: $tail:expr,
        blank: $blank:expr, display: $display:expr,
        table: [$($param:expr),+ $(,)?],
        engine: $engine:expr $(,)?
    ) => {
        pub mod $module {
            #[allow(unused_imports)]
            use super::*;
            use lemon_small_fx::{Mark, Spec};
            use $crate::plugin::{self, Param};

            const N: usize = [$(stringify!($param)),+].len();
            pub const TABLE: [Param; N] = [$($param),+];
            const COLUMNS: usize = $columns;
            const ROWS: usize = N.div_ceil(COLUMNS);
            const WIDTH: f32 = plugin::width(COLUMNS);
            const FOOT: f32 = plugin::foot(ROWS, $top);

            pub const SPEC: &Spec = &Spec {
                name: $name,
                word: $word,
                about: $about,
                settings: &const { plugin::settings(&TABLE) },
                version: $version,
                any_version: true,
                fields: $fields,
                tail: $tail,
                blank: $blank,
                locate: None,
                size: (WIDTH as u32, (FOOT + 30.0) as u32),
                cards: &[],
                controls: &const { plugin::tiles(&TABLE, COLUMNS, $top) },
                display: $display,
                mark: Mark { x: WIDTH - 8.0, y: FOOT + 11.0, anchor: 1.0, stacked: false },
                hint: Some(os_ui::Rect::new(8.0, FOOT, WIDTH - 16.0, 22.0)),
                labels: &[],
                text: |k, v| TABLE[k].unit.text(v, TABLE[k].range),
                parse: |k, typed| TABLE[k].unit.parse(typed, TABLE[k].range),
                sound: |_, _| unreachable!("the plugin has its own engine"),
                rings: true,
            };

            pub struct Kind;

            impl $crate::plugin::StockKind for Kind {
                const SPEC: &'static Spec = SPEC;
                const CLAP_ID: &'static str = $id;
                const ABOUT: &'static str = $about;
                const INSTRUMENT: bool = $instrument;
                fn engine(rate: f32) -> Box<dyn $crate::plugin::Engine> {
                    ($engine)(rate)
                }
            }

            pub type Plugin = $crate::plugin::Stock<Kind>;
            os_plugkit::linked_clap_entry!(Plugin);

            /// Setting `id`'s place.
            pub fn at(id: &str) -> usize {
                SPEC.index(id).expect("a setting of the table")
            }

            /// A plugin state with `values` (by id) over the starts.
            pub fn state(values: &[(&str, i32)]) -> Vec<u8> {
                let mut raw = lemon_small_fx::params::default_state(SPEC);
                for &(id, v) in values {
                    let k = at(id);
                    let (lo, hi) = TABLE[k].range;
                    lemon_small_fx::params::set_setting(SPEC, &mut raw, k, v.clamp(lo, hi));
                }
                state_from_fl(&raw)
            }

            /// A plugin state from a saved state laid out as the original's.
            pub fn state_from_fl(raw: &[u8]) -> Vec<u8> {
                lemon_small_fx::params::plugin_state_from_fl(SPEC, raw)
            }
        }
    };
}
