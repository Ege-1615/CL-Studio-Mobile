//! WL Studio's own plugins: a time and volume pattern effect, more effects, and synthesizers. Each is a table of settings
//! and a sound over Lemon Studio's small effect framework (`lemon_small_fx`: the params, the saved state and the editor),
//! and stands in for a plugin of FL Studio's where a project uses one (`honeydew::flp::natives`). Nothing of FL Studio's is
//! in them: the sounds, the patterns and the looks are WL Studio's; where a state is laid out as FL's, it is so that a
//! project's settings carry over.

pub mod dsp;
pub mod fx;
pub mod more;
pub mod pattern;
pub mod plugin;
pub mod synth;
pub mod unit;

pub use plugin::{Engine, Param, Song, Stock, StockKind};

#[cfg(test)]
mod tests;
