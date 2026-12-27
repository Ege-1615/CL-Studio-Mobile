//! WL Studio's own effects (`honeydew_audio::melon`), UIHeight 6 U: a spinner or knob for each param, in order.

use honeydew_audio::melon as m;

use crate::panels::build::*;

pub(in crate::panels) fn panels() -> [(u16, Panel); 6] {
    let knobs = |names: [&'static str; 4]| {
        Panel::new(hstack([
            knob(1, names[0]).p(1),
            knob(2, names[1]).p(2),
            knob(3, names[2]).p(3),
            knob(4, names[3]).p(4),
        ]))
    };
    let timed = |names: [&'static str; 4]| {
        Panel::new(hstack([
            spinner(1, names[0]).p(1),
            knob(2, names[1]).p(2),
            knob(3, names[2]).p(3),
            knob(4, names[3]).p(4),
        ]))
    };
    [
        (m::CRUSH, knobs(["Bits", "Rate", "Drive", "Mix"])),
        (
            m::STUTTER,
            Panel::new(hstack([
                spinner(1, "Slice").p(1),
                spinner(2, "Every").p(2),
                knob(3, "Amount").p(3),
                knob(4, "Mix").p(4),
            ])),
        ),
        (m::PUMP, timed(["Rate", "Depth", "Curve", "Length"])),
        (m::RING, knobs(["Frequency", "Spread", "Shape", "Mix"])),
        (m::JUICE, knobs(["Amount", "Bass", "Air", "Mix"])),
        (m::REVERSE, timed(["Length", "Smooth", "Feedback", "Mix"])),
    ]
}
