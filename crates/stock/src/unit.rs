//! How a setting's stored value reads, and what a typed one gives.

use lemon_small_fx::params::leading_number;

#[derive(Clone, Copy)]
pub enum Unit {
    /// A number as it is, with a unit behind it.
    Int(&'static str),
    /// The range as 0 to 100 %.
    Percent,
    /// The range as -100 to 100 %.
    Balance,
    /// The range as these decibels, silence at the bottom.
    Db(f64, f64),
    /// The range as these hertz, by ratio.
    Hz(f64, f64),
    /// The range as these milliseconds, by ratio.
    Ms(f64, f64),
    /// Value over this, with two decimals and a unit.
    Over(f64, &'static str),
    Names(&'static [&'static str]),
}

impl Unit {
    /// What value `v` of `lo..=hi` stands for.
    pub fn number(self, v: i32, (lo, hi): (i32, i32)) -> f64 {
        let x = f64::from(v - lo) / f64::from((hi - lo).max(1));
        match self {
            Unit::Int(_) | Unit::Names(_) => f64::from(v),
            Unit::Percent => 100.0 * x,
            Unit::Balance => 200.0 * x - 100.0,
            Unit::Db(a, b) => a + (b - a) * x,
            Unit::Hz(a, b) | Unit::Ms(a, b) => a * (b / a).powf(x),
            Unit::Over(by, _) => f64::from(v) / by,
        }
    }

    pub fn text(self, v: i32, range: (i32, i32)) -> String {
        let n = self.number(v, range);
        match self {
            Unit::Int(unit) => format!("{v}{unit}"),
            Unit::Percent | Unit::Balance => format!("{n:.1}%"),
            Unit::Db(..) if v == range.0 => "-INFdB".into(),
            Unit::Db(..) => format!("{n:.1}dB"),
            Unit::Hz(..) if n >= 1000.0 => format!("{:.2}kHz", n / 1000.0),
            Unit::Hz(..) => format!("{n:.1}Hz"),
            Unit::Ms(..) if n >= 1000.0 => format!("{:.2}s", n / 1000.0),
            Unit::Ms(..) => format!("{n:.1}ms"),
            Unit::Over(_, unit) => format!("{n:.2}{unit}"),
            Unit::Names(names) => {
                let at = (v - range.0).clamp(0, names.len() as i32 - 1) as usize;
                names[at].into()
            }
        }
    }

    pub fn parse(self, typed: &str, range: (i32, i32)) -> Option<i32> {
        let typed = typed.trim().to_lowercase();
        // The text of a value gives it back.
        let same = |v: &i32| self.text(*v, range).to_lowercase() == typed;
        if let Some(v) = (range.0..=range.1).find(same) {
            return Some(v);
        }
        if let Unit::Names(names) = self {
            let at = names
                .iter()
                .position(|n| n.to_lowercase().starts_with(&typed));
            return at.filter(|_| !typed.is_empty()).map(|i| range.0 + i as i32);
        }
        let mut want = leading_number(&typed)?;
        if typed.contains("khz")
            || (matches!(self, Unit::Ms(..)) && !typed.contains("ms") && typed.ends_with('s'))
        {
            want *= 1000.0;
        }
        let off = |v: &i32| (self.number(*v, range) - want).abs();
        (range.0..=range.1).min_by(|a, b| off(a).total_cmp(&off(b)))
    }
}
