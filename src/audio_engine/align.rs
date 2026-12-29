//! Plugins that answer late (WL Studio): a plugin says how many frames its sound lies behind (a look-ahead, or the
//! bridge a phone's plugins play through), and the channels beside it wait as long, so that all meet in time where they
//! are mixed. The app's own effects are left as they are: their few samples are part of their sound.

use honeydew_audio::mixer::{ChannelMix, OwnedStereoBuffer};

/// The longest wait, in frames: what says more than this is not believed.
const MOST: usize = 1 << 16;

/// A channel's wait: a ring of as many frames.
#[derive(Default)]
struct Line {
    ring: Vec<[f32; 2]>,
    at: usize,
}

/// Each channel's wait, behind its rack.
#[derive(Default)]
pub(super) struct Align {
    lines: Vec<Line>,
    /// How far the master's output lies behind the song.
    pub total: usize,
}

impl Align {
    /// For channels that lie `own` frames behind by their racks, mixed as `mixes` say in `order` (sources first).
    pub fn new(own: &[usize], mixes: &[ChannelMix], order: &[usize]) -> Self {
        if own.iter().all(|&n| n == 0) {
            return Self::default();
        }
        // What reaches each channel lies this far behind, the latest of its sources.
        let mut input = vec![0; own.len()];
        let behind = |input: &[usize], i: usize| input[i] + own[i].min(MOST);
        for &i in order {
            let out = behind(&input, i);
            for send in &mixes[i].sends {
                input[send.target] = input[send.target].max(out);
            }
        }
        let lines = (0..own.len()).map(|i| {
            // A channel that plays into several waits for its first.
            let wait = (mixes[i].sends.first())
                .map_or(0, |s| input[s.target].saturating_sub(behind(&input, i)));
            Line {
                ring: vec![[0.0; 2]; wait],
                at: 0,
            }
        });
        Self {
            lines: lines.collect(),
            total: behind(&input, 0),
        }
    }

    /// Channel `index`'s rack output waits its turn.
    pub fn wait(&mut self, index: usize, buffer: &mut OwnedStereoBuffer) {
        let Some(line) = (self.lines.get_mut(index)).filter(|l| !l.ring.is_empty()) else {
            return;
        };
        for (l, r) in buffer.left.iter_mut().zip(&mut buffer.right) {
            [*l, *r] = std::mem::replace(&mut line.ring[line.at], [*l, *r]);
            line.at = (line.at + 1) % line.ring.len();
        }
    }

    /// Channel `index` goes on with what waits in `old`'s channel `from`, where it waits as long.
    pub fn adopt(&mut self, index: usize, old: &mut Self, from: usize) {
        if let (Some(new), Some(old)) = (self.lines.get_mut(index), old.lines.get_mut(from))
            && new.ring.len() == old.ring.len()
        {
            std::mem::swap(new, old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeydew_audio::mixer::SendMix;

    /// A plain channel beside one whose plugin lies 3 frames behind, both through a bus: they meet there.
    #[test]
    fn a_channel_waits_for_the_plugin_beside_it() {
        let to = |target: Option<usize>| ChannelMix {
            level: 1.0,
            pan: 0.5,
            sends: (target.iter())
                .map(|&target| SendMix {
                    target,
                    enabled: 1.0,
                    level: 1.0,
                })
                .collect(),
            keys: Vec::new(),
        };
        let mixes = [to(None), to(Some(3)), to(Some(3)), to(Some(0)), to(Some(0))];
        let mut align = Align::new(&[0, 0, 3, 2, 0], &mixes, &[1, 2, 4, 3, 0]);
        let waits: Vec<_> = align.lines.iter().map(|l| l.ring.len()).collect();
        assert_eq!((waits, align.total), (vec![0, 3, 0, 0, 5], 5));
        let mut buffer = OwnedStereoBuffer {
            left: vec![1.0, 2.0, 3.0, 4.0, 5.0],
            right: vec![0.0; 5],
        };
        align.wait(1, &mut buffer);
        assert_eq!(buffer.left, [0.0, 0.0, 0.0, 1.0, 2.0]);
        align.wait(1, &mut buffer);
        assert_eq!(buffer.left, [3.0, 4.0, 5.0, 0.0, 0.0]);
    }
}
