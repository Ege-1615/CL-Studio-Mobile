//! WL Studio's own effects ([`honeydew_audio::melon`]): their params and value texts.

use honeydew_audio::melon as m;

use super::{Display, ModuleSpec, ParamSpec as P};

const fn names(table: [(f64, &'static str); 4]) -> [&'static str; 4] {
    [table[0].1, table[1].1, table[2].1, table[3].1]
}

const SLICES: &[&str] = &names(m::SLICES);
const RATES: &[&str] = &names(m::RATES);
const EVERY: &[&str] = &names(m::EVERY);
const LENGTHS: &[&str] = &names(m::LENGTHS);

const fn percent(name: &'static str, default: f32) -> P {
    P::cont(name, default, Display::linear(0.0, 100.0, 0, " %"))
}

static CRUSH: [P; m::PARAMS] = [
    P::ENABLE,
    P::cont("Bits", 0.5, Display::linear(16.0, 2.0, 1, "")),
    percent("Rate", 0.3),
    P::cont("Drive", 0.1, Display::linear(0.0, 36.0, 1, " dB")),
    percent("Mix", 1.0),
];
static STUTTER: [P; m::PARAMS] = [
    P::ENABLE,
    P::menu("Slice", 2.0 / 3.0, SLICES),
    P::menu("Every", 2.0 / 3.0, EVERY),
    percent("Amount", 0.25),
    percent("Mix", 1.0),
];
static PUMP: [P; m::PARAMS] = [
    P::ENABLE,
    P::menu("Rate", 1.0 / 3.0, RATES),
    percent("Depth", 0.8),
    percent("Curve", 0.5),
    percent("Length", 0.75),
];
static RING: [P; m::PARAMS] = [
    P::ENABLE,
    percent("Frequency", 0.5),
    percent("Spread", 0.1),
    percent("Shape", 0.0),
    percent("Mix", 0.5),
];
static JUICE: [P; m::PARAMS] = [
    P::ENABLE,
    percent("Amount", 0.4),
    percent("Bass", 0.5),
    percent("Air", 0.5),
    percent("Mix", 1.0),
];
static REVERSE: [P; m::PARAMS] = [
    P::ENABLE,
    P::menu("Length", 0.0, LENGTHS),
    percent("Smooth", 0.3),
    percent("Feedback", 0.0),
    percent("Mix", 1.0),
];

/// The modules, by id. Not in [`super::modules`]: that is FL Studio Mobile's effects.
pub static MODULES: [ModuleSpec; 6] = [
    ModuleSpec::effect(m::CRUSH, "Rind Crusher", "Rind Crusher", false, &CRUSH, &[]),
    ModuleSpec::effect(
        m::STUTTER,
        "Seed Stutter",
        "Seed Stutter",
        false,
        &STUTTER,
        &[],
    ),
    ModuleSpec::effect(m::PUMP, "Slice Pump", "Slice Pump", false, &PUMP, &[]),
    ModuleSpec::effect(m::RING, "Vine Ring", "Vine Ring", false, &RING, &[]),
    ModuleSpec::effect(m::JUICE, "Juicer", "Juicer", false, &JUICE, &[]),
    ModuleSpec::effect(m::REVERSE, "Backspin", "Backspin", false, &REVERSE, &[]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_specs_match_the_engine() {
        for spec in &MODULES {
            assert_eq!(m::name(spec.id), Some(spec.display_name));
            let defaults: Vec<f32> = spec.params.iter().map(|p| p.default).collect();
            assert_eq!(defaults, m::defaults(spec.id), "{}", spec.display_name);
        }
    }
}
