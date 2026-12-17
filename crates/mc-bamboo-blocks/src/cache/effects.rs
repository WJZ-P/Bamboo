//! Lossless encoding for runs of block updates. A storage wakeup, an applied
//! write and its navigation update often describe the same position. Keep
//! their order and full parameters, without storing three large enums.

use super::{BlockPos, BlockState, ReplayEffect};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Effects {
    origin: BlockPos,
    steps: Box<[Step]>,
    other: Box<[ReplayEffect]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    delta: [i8; 3],
    flags: u8,
    old: u16,
    new: u16,
}

impl Step {
    // A flag byte of 255 escapes to the next unmodified effect.
    const OTHER: Self = Self {
        delta: [0; 3],
        flags: u8::MAX,
        old: 0,
        new: 0,
    };

    fn encode(origin: BlockPos, effects: &[ReplayEffect]) -> Option<Self> {
        let [
            ReplayEffect::NotifyStorage(wake),
            ReplayEffect::Block {
                pos,
                state,
                flags,
                applied: true,
            },
            ReplayEffect::Navigation { pos: nav, old, new },
            ..,
        ] = effects
        else {
            return None;
        };
        if wake != pos || nav != pos || new != state || *flags >= u32::from(u8::MAX) {
            return None;
        }
        let delta = |a: i32, b: i32| i8::try_from(a.checked_sub(b)?).ok();
        Some(Self {
            delta: [
                delta(pos.x, origin.x)?,
                delta(pos.y, origin.y)?,
                delta(pos.z, origin.z)?,
            ],
            flags: *flags as u8,
            old: u16::try_from(old.0).ok()?,
            new: u16::try_from(new.0).ok()?,
        })
    }
}

pub(crate) enum Action<'a> {
    Change(BlockPos, BlockState, BlockState, u32),
    Other(&'a ReplayEffect),
}

impl Effects {
    pub(super) fn new(origin: BlockPos, effects: &[ReplayEffect]) -> Self {
        let mut steps = Vec::new();
        let mut other = Vec::new();
        let mut remaining = effects;
        while let Some((first, rest)) = remaining.split_first() {
            if let Some(step) = Step::encode(origin, remaining) {
                steps.push(step);
                remaining = &remaining[3..];
            } else {
                steps.push(Step::OTHER);
                other.push(first.clone());
                remaining = rest;
            }
        }
        let packed = size_of_val(steps.as_slice()) + size_of_val(other.as_slice());
        if packed >= size_of_val(effects) {
            return Self {
                origin,
                steps: Box::default(),
                other: effects.into(),
            };
        }
        Self {
            origin,
            steps: steps.into_boxed_slice(),
            other: other.into_boxed_slice(),
        }
    }

    pub(super) fn bytes(&self) -> usize {
        size_of_val(&*self.steps) + size_of_val(&*self.other)
    }

    pub(crate) fn visit(&self, mut apply: impl FnMut(Action<'_>)) {
        if self.steps.is_empty() {
            for effect in &self.other {
                apply(Action::Other(effect));
            }
            return;
        }
        let mut other = self.other.iter();
        for step in &self.steps {
            if step.flags == u8::MAX {
                apply(Action::Other(other.next().expect("one effect per escape")));
            } else {
                let [x, y, z] = step.delta.map(i32::from);
                apply(Action::Change(
                    self.origin.offset(x, y, z),
                    BlockState(u32::from(step.old)),
                    BlockState(u32::from(step.new)),
                    u32::from(step.flags),
                ));
            }
        }
        debug_assert!(other.next().is_none());
    }

    pub(super) fn expand(&self) -> Vec<ReplayEffect> {
        let mut expanded = Vec::new();
        self.visit(|action| match action {
            Action::Change(pos, old, new, flags) => expanded.extend([
                ReplayEffect::NotifyStorage(pos),
                ReplayEffect::Block {
                    pos,
                    state: new,
                    flags,
                    applied: true,
                },
                ReplayEffect::Navigation { pos, old, new },
            ]),
            Action::Other(effect) => expanded.push(effect.clone()),
        });
        expanded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(pos: BlockPos, old: u32, new: u32, flags: u32) -> [ReplayEffect; 3] {
        [
            ReplayEffect::NotifyStorage(pos),
            ReplayEffect::Block {
                pos,
                state: BlockState(new),
                flags,
                applied: true,
            },
            ReplayEffect::Navigation {
                pos,
                old: BlockState(old),
                new: BlockState(new),
            },
        ]
    }

    #[test]
    fn packed_updates_round_trip_with_interleaved_notifications_and_outliers() {
        let anchor = BlockPos::new(-17, 220, 99);
        let pos = anchor.offset(-128, 0, 127);
        let mut raw = Vec::new();
        for i in 0..100 {
            raw.extend(write(pos, i, 65535, 254));
        }
        let compact = Effects::new(anchor, &raw);
        assert_eq!(compact.bytes(), 800);
        assert_eq!(compact.expand(), raw);

        let mut invalid = write(pos, 1, 2, 2);
        invalid[2] = ReplayEffect::Navigation {
            pos,
            old: BlockState(1),
            new: BlockState(3),
        };
        raw.extend(invalid);
        let mut refused = write(pos, 1, 2, 2);
        if let ReplayEffect::Block { applied, .. } = &mut refused[1] {
            *applied = false;
        }
        raw.extend(refused);
        raw.extend(write(pos, 65536, 65537, 2));
        raw.extend(write(pos, 1, 2, 255));
        raw.extend(write(pos, 1, 2, 256));
        raw.extend(write(anchor.offset(0, 128, 0), 1, 2, 2));
        raw.extend(write(BlockPos::new(i32::MAX, 60, 0), 1, 2, 2));
        raw.push(ReplayEffect::NotifyStorage(anchor));
        raw.extend(write(pos, 2, 1, 2));
        raw.push(ReplayEffect::Comparator {
            pos: anchor,
            signal: 7,
        });
        let mixed = Effects::new(anchor, &raw);
        assert!(!mixed.steps.is_empty());
        assert_eq!(mixed.expand(), raw);
        assert!(mixed.bytes() < size_of_val(raw.as_slice()));
    }

    #[test]
    fn no_triplets_keep_the_plain_sequence() {
        let origin = BlockPos::new(0, 0, 0);
        let mut mismatched = write(origin, 1, 2, 2);
        mismatched[0] = ReplayEffect::NotifyStorage(origin.offset(0, 1, 0));
        for raw in [&[][..], &mismatched[..], &mismatched[..2]] {
            let stored = Effects::new(origin, raw);
            assert!(stored.steps.is_empty());
            assert_eq!(stored.expand(), raw);
            assert_eq!(stored.bytes(), size_of_val(raw));
        }
    }
}
