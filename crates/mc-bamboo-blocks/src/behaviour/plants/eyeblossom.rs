//! `EyeblossomBlock`：张开和闭合的眼眸花是两个方块，随 `EYEBLOSSOM_OPEN` 环境属性互相转换。
//!
//! 随机刻和计划刻都调 `tryChangingState`：属性和当前方块不一致时换成另一种、发
//! `BLOCK_CHANGE`、飘一缕粒子，再给周围 7×5×7 里和原来一样的眼眸花按距离排计划刻，
//! 于是一片花从中间往外依次翻转。蜜蜂碰到张开的眼眸花中毒在实体那边
//! （`entity::mob::motion::entity_inside`）。
//!
//! `EyeblossomBlock`: open and closed eyeblossoms are two blocks that turn into each other
//! following the `EYEBLOSSOM_OPEN` environment attribute. Both random and scheduled ticks
//! call `tryChangingState`, which swaps the block, emits `BLOCK_CHANGE`, sends a trail
//! particle and schedules matching eyeblossoms in the surrounding 7×5×7 box by distance.

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, sounds::sound_event};

use super::vegetation::Vegetation;
use crate::{
    behaviour::{Behaviour, common::vegetation_update_shape},
    game_event::GameEvent,
    level::Effect,
    state::BlockState,
    world::World,
};

/// `tryChangingState` 往外找同类眼眸花的水平半径。
const SPREAD_HORIZONTAL: i32 = 3;
/// 竖直半径。
const SPREAD_VERTICAL: i32 = 2;
/// 计划刻延迟的下限是距离乘这个数（取整）。
const DELAY_PER_BLOCK_MIN: f64 = 5.0;
/// 上限是距离乘这个数。
const DELAY_PER_BLOCK_MAX: f64 = 10.0;
/// `EyeblossomBlock.Type.OPEN.particleColor`。
const OPEN_PARTICLE_COLOR: i32 = 16_545_810;
/// `EyeblossomBlock.Type.CLOSED.particleColor`。
const CLOSED_PARTICLE_COLOR: i32 = 6_250_335;
/// 粒子的飞行时长是 `20 × 距离系数` 刻。
const TRAIL_TICKS_PER_UNIT: f64 = 20.0;

/// `EyeblossomBlock`。
pub(super) struct Eyeblossom;

/// `EyeblossomBlock.Type`：张开还是闭合，和它对应的方块、声音、粒子颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Closed,
}

impl Kind {
    fn of(state: BlockState) -> Option<Self> {
        if state.is(blocks::OPEN_EYEBLOSSOM) {
            Some(Self::Open)
        } else if state.is(blocks::CLOSED_EYEBLOSSOM) {
            Some(Self::Closed)
        } else {
            None
        }
    }

    /// `Type.open`。
    const fn open(self) -> bool {
        matches!(self, Self::Open)
    }

    /// `Type.transform()`。
    const fn transform(self) -> Self {
        match self {
            Self::Open => Self::Closed,
            Self::Closed => Self::Open,
        }
    }

    /// `Type.state()`：对应方块的默认状态。
    const fn state(self) -> BlockState {
        match self {
            Self::Open => BlockState(blocks::OPEN_EYEBLOSSOM),
            Self::Closed => BlockState(blocks::CLOSED_EYEBLOSSOM),
        }
    }

    /// `Type.longSwitchSound`：随机刻翻转时播。
    fn long_switch_sound(self) -> u16 {
        sound_event(match self {
            Self::Open => "minecraft:block.eyeblossom.open_long",
            Self::Closed => "minecraft:block.eyeblossom.close_long",
        })
    }

    /// `Type.shortSwitchSound`：计划刻（被邻居带着）翻转时播。
    fn short_switch_sound(self) -> u16 {
        sound_event(match self {
            Self::Open => "minecraft:block.eyeblossom.open",
            Self::Closed => "minecraft:block.eyeblossom.close",
        })
    }

    /// `Type.particleColor`。
    const fn particle_color(self) -> i32 {
        match self {
            Self::Open => OPEN_PARTICLE_COLOR,
            Self::Closed => CLOSED_PARTICLE_COLOR,
        }
    }

    /// `Type.spawnTransformParticle`：从方块中心往上方随机一点飘一缕 `trail`。
    /// 先取距离系数，再取三个偏移，一共四个 `nextDouble`。
    fn spawn_transform_particle(self, world: &mut World, pos: BlockPos) {
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        let random = world.random();
        let scale = 0.5 + random.next_double();
        let offset_x = random.next_double() - 0.5;
        let offset_y = random.next_double() + 1.0;
        let offset_z = random.next_double() - 0.5;
        let target = Vec3::new(
            center.x + offset_x * scale,
            center.y + offset_y * scale,
            center.z + offset_z * scale,
        );
        world.push_effect(Effect::TrailParticle {
            forced: false,
            position: center,
            target,
            color: self.particle_color(),
            duration: (TRAIL_TICKS_PER_UNIT * scale) as i32,
        });
    }
}

impl Eyeblossom {
    /// `tryChangingState`：属性和这朵花一致就什么都不做（返回假）。
    fn try_changing_state(state: BlockState, world: &mut World, pos: BlockPos) -> Option<Kind> {
        let kind = Kind::of(state)?;
        let open = world.eyeblossom_open(pos).unwrap_or(kind.open());
        if open == kind.open() {
            return None;
        }
        let other = kind.transform();
        world.set_block_and_update(pos, other.state());
        world.game_event_at_block(GameEvent::BlockChange, pos, None, Some(state));
        other.spawn_transform_particle(world, pos);
        Self::schedule_neighbours(state, world, pos);
        Some(other)
    }

    /// `findBlocksIn(pos - (3, 2, 3), pos + (3, 2, 3)).filterState(s -> s == state)` 逐格
    /// 排计划刻，延迟在 `[(int)(d × 5), (int)(d × 10)]` 里均匀取，`d` 是到这朵花的距离。
    ///
    /// 顺序照官方 `BlockScanUtils.sectionBasedScan`：区段 x、区段 z、区段 y，区段里 y、z、x。
    /// 世界外的格子只有空气，和这朵花的状态不可能相等，不用扫。
    fn schedule_neighbours(state: BlockState, world: &mut World, pos: BlockPos) {
        let from = BlockPos::new(
            pos.x - SPREAD_HORIZONTAL,
            pos.y - SPREAD_VERTICAL,
            pos.z - SPREAD_HORIZONTAL,
        );
        let to = BlockPos::new(
            pos.x + SPREAD_HORIZONTAL,
            pos.y + SPREAD_VERTICAL,
            pos.z + SPREAD_HORIZONTAL,
        );
        let min_y = from.y.max(world.min_y());
        let max_y = to.y.min(world.max_y());
        if min_y > max_y {
            return;
        }
        let block = state.block();
        for section_x in (from.x >> 4)..=(to.x >> 4) {
            for section_z in (from.z >> 4)..=(to.z >> 4) {
                for section_y in (min_y >> 4)..=(max_y >> 4) {
                    let (x0, x1) = clamp_to_section(section_x, from.x, to.x);
                    let (y0, y1) = clamp_to_section(section_y, min_y, max_y);
                    let (z0, z1) = clamp_to_section(section_z, from.z, to.z);
                    for y in y0..=y1 {
                        for z in z0..=z1 {
                            for x in x0..=x1 {
                                let target = BlockPos::new(x, y, z);
                                if world.block_state(target) != state {
                                    continue;
                                }
                                let dx = f64::from(x - pos.x);
                                let dy = f64::from(y - pos.y);
                                let dz = f64::from(z - pos.z);
                                let distance = (dx * dx + dy * dy + dz * dz).sqrt();
                                let delay = world.random().next_int_between_inclusive(
                                    (distance * DELAY_PER_BLOCK_MIN) as i32,
                                    (distance * DELAY_PER_BLOCK_MAX) as i32,
                                );
                                world.schedule_tick(target, block, delay);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `FlowerPotBlock.randomTick` 的眼眸花分支：盆里的花和 `EYEBLOSSOM_OPEN` 不一致时换成
/// 另一种花盆（`setBlockAndUpdate`），飘一缕粒子，播长版的开合声。不发游戏事件，也不带动
/// 周围的花。别的花盆不随机刻，这里什么都不做。
///
/// The eyeblossom branch of `FlowerPotBlock.randomTick`: when the potted flower disagrees
/// with `EYEBLOSSOM_OPEN` the pot becomes the other one, sends a trail particle and plays
/// the long switch sound. No game event and no spreading. Other pots do not random tick.
pub(in crate::behaviour) fn potted_random_tick(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
) {
    let open = if state.is(blocks::POTTED_OPEN_EYEBLOSSOM) {
        true
    } else if state.is(blocks::POTTED_CLOSED_EYEBLOSSOM) {
        false
    } else {
        return;
    };
    if world.eyeblossom_open(pos).unwrap_or(open) == open {
        return;
    }
    let (opposite, now) = if open {
        (blocks::POTTED_CLOSED_EYEBLOSSOM, Kind::Closed)
    } else {
        (blocks::POTTED_OPEN_EYEBLOSSOM, Kind::Open)
    };
    world.set_block_and_update(pos, BlockState(opposite));
    now.spawn_transform_particle(world, pos);
    world.play_block_sound(pos, now.long_switch_sound(), 1.0, 1.0);
}

/// 区段 `section` 和 `[from, to]` 的交集，方块坐标。
fn clamp_to_section(section: i32, from: i32, to: i32) -> (i32, i32) {
    let base = section << 4;
    (base.max(from), (base + 15).min(to))
}

impl Behaviour for Eyeblossom {
    fn can_survive(&self, state: BlockState, world: &World, pos: BlockPos) -> bool {
        Vegetation.can_survive(state, world, pos)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _direction: Direction,
        _neighbor_pos: BlockPos,
        _neighbor: BlockState,
    ) -> BlockState {
        vegetation_update_shape(state, world, pos)
    }

    /// `randomTick`：翻转成功就在方块中心播长版的开合声。
    fn random_tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if let Some(changed) = Self::try_changing_state(state, world, pos) {
            world.play_block_sound(pos, changed.long_switch_sound(), 1.0, 1.0);
        }
    }

    /// `tick`：被邻居排上的计划刻，翻转成功播短版的开合声。
    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if let Some(changed) = Self::try_changing_state(state, world, pos) {
            world.play_block_sound(pos, changed.short_switch_sound(), 1.0, 1.0);
        }
    }
}
