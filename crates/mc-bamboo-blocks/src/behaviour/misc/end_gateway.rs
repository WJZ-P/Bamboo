//! 末地折跃门的方块实体和光束事件。
//!
//! End gateway block entity and beam events.

use std::any::Any;

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;

use crate::{
    BlockEntity, BlockState, World, archive, behaviour::Behaviour,
    entity::mob::spawn::is_in_spawnable_bounds,
};

const COOLDOWN: i32 = 40;
const EVENT_COOLDOWN: i32 = 1;

pub(super) struct EndGateway;

impl Behaviour for EndGateway {
    fn on_place(&self, _state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if !old.is(blocks::END_GATEWAY) {
            world.set_block_entity(Box::new(EndGatewayBlockEntity::new(pos)));
        }
    }

    fn trigger_event(
        &self,
        _state: BlockState,
        world: &mut World,
        pos: BlockPos,
        param_a: i32,
        _param_b: i32,
    ) -> bool {
        param_a == EVENT_COOLDOWN
            && world
                .with_block_entity::<EndGatewayBlockEntity, _>(pos, |gateway, _| {
                    gateway.teleport_cooldown = COOLDOWN;
                })
                .is_some()
    }
}

/// 折跃门的年龄、冷却和出口。
///
/// The gateway's age, cooldown, and exit.
#[derive(Debug)]
pub struct EndGatewayBlockEntity {
    pos: BlockPos,
    age: i64,
    teleport_cooldown: i32,
    exit: Option<BlockPos>,
    exact: bool,
}

impl EndGatewayBlockEntity {
    /// 以默认值创建一个折跃门。
    ///
    /// Create a gateway with its constructor defaults.
    pub fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            age: 0,
            teleport_cooldown: 0,
            exit: None,
            exact: false,
        }
    }

    /// 从存档或方块实体数据读取持久字段。
    ///
    /// Read persisted fields from a save or block entity data.
    pub fn read(pos: BlockPos, raw: &Tag) -> Self {
        Self {
            age: match archive::tag::field(raw, "Age") {
                Some(Tag::Double(value)) => value.floor() as i64,
                _ => archive::tag::long_or(raw, "Age", 0),
            },
            exit: archive::tag::field(raw, "exit_portal")
                .and_then(decode_exit)
                .filter(|&exit| is_in_spawnable_bounds(exit)),
            exact: archive::tag::field(raw, "ExactTeleport")
                .and_then(numeric_int)
                .is_some_and(|value| value as i8 != 0),
            ..Self::new(pos)
        }
    }

    /// `saveAdditional` 和 `getUpdateTag` 共用的字段。
    ///
    /// Fields shared by `saveAdditional` and `getUpdateTag`.
    pub fn additional(&self) -> Vec<(String, Tag)> {
        let mut out = vec![("Age".to_owned(), Tag::Long(self.age))];
        if let Some(exit) = self.exit {
            out.push((
                "exit_portal".to_owned(),
                Tag::IntArray(vec![exit.x, exit.y, exit.z]),
            ));
        }
        if self.exact {
            out.push(("ExactTeleport".to_owned(), Tag::Byte(1)));
        }
        out
    }

    /// 已配置的出口和精确传送标志。
    ///
    /// The configured exit and exact-teleport flag.
    pub fn exit(&self) -> (Option<BlockPos>, bool) {
        (self.exit, self.exact)
    }

    /// 更新出口和精确传送标志。
    ///
    /// Update the exit and exact-teleport flag.
    pub fn set_exit(&mut self, exit: BlockPos, exact: bool) {
        self.exit = Some(exit);
        self.exact = exact;
    }

    /// 门当前是否处于冷却中。
    ///
    /// Whether the gateway is cooling down.
    pub fn is_cooling_down(&self) -> bool {
        self.teleport_cooldown > 0
    }

    /// 接受一次进入，立即触发门的冷却。
    ///
    /// Accept one entry and start the gateway cooldown immediately.
    pub fn enter(world: &mut World, pos: BlockPos) -> bool {
        if world
            .block_entity::<Self>(pos)
            .is_none_or(Self::is_cooling_down)
        {
            return false;
        }
        world
            .with_block_entity::<Self, _>(pos, |gateway, world| gateway.trigger_cooldown(world))
            .is_some()
    }

    fn trigger_cooldown(&mut self, world: &mut World) {
        self.teleport_cooldown = COOLDOWN;
        let state = world.block_state(self.pos);
        world.block_event(self.pos, state.block(), EVENT_COOLDOWN, 0);
    }
}

fn numeric_int(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Float(value) => Some(mc_bamboo_core::mth::floor(f64::from(*value))),
        Tag::Double(value) => Some(mc_bamboo_core::mth::floor(*value)),
        _ => archive::tag::java_i32(tag).ok(),
    }
}

fn decode_exit(tag: &Tag) -> Option<BlockPos> {
    let (x, y, z) = match tag {
        Tag::IntArray(coords) => {
            let [x, y, z, ..] = *coords.as_slice() else {
                return None;
            };
            (x, y, z)
        }
        Tag::ByteArray(coords) => {
            let [x, y, z, ..] = *coords.as_slice() else {
                return None;
            };
            (i32::from(x), i32::from(y), i32::from(z))
        }
        Tag::LongArray(coords) => {
            let [x, y, z, ..] = *coords.as_slice() else {
                return None;
            };
            (x as i32, y as i32, z as i32)
        }
        Tag::List(coords) => {
            let [x, y, z, rest @ ..] = coords.as_slice() else {
                return None;
            };
            if rest.iter().any(|tag| archive::tag::java_i32(tag).is_err()) {
                return None;
            }
            (
                archive::tag::java_i32(x).ok()?,
                archive::tag::java_i32(y).ok()?,
                archive::tag::java_i32(z).ok()?,
            )
        }
        _ => return None,
    };
    Some(BlockPos::new(x, y, z))
}

impl BlockEntity for EndGatewayBlockEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, world: &mut World) {
        let was_cooling = self.is_cooling_down();
        self.age = self.age.wrapping_add(1);
        if was_cooling {
            self.teleport_cooldown -= 1;
        } else if self.age % 2400 == 0 {
            self.trigger_cooldown(world);
        }
    }

    /// 官方 `portalTick` 只在出生动画或冷却开始、结束时 `setChanged`，`Age` 每刻加一不算。
    /// Vanilla `portalTick` calls `setChanged` only when spawning or cooling down flips.
    fn saved_stamp(&self) -> Option<u64> {
        Some(u64::from(self.age < 200) | u64::from(self.is_cooling_down()) << 1)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, archive::Error> {
        Ok(self.additional())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, Effect, testing::TestLevel};

    #[test]
    fn gateway_beam_events_and_cooldown_have_the_expected_lifetime() {
        let pos = BlockPos::new(4, 70, 6);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block_and_update(pos, BlockState(blocks::END_GATEWAY));
        world
            .with_block_entity::<EndGatewayBlockEntity, _>(pos, |gateway, _| {
                gateway.age = 2399;
            })
            .unwrap();
        world.tick_block_entities();
        world.run_block_events();
        assert!(world.drain_effects().iter().any(|effect| matches!(
            effect, Effect::BlockEvent { pos: at, param_a: 1, param_b: 0, .. } if *at == pos
        )));
        let gateway = world.block_entity::<EndGatewayBlockEntity>(pos).unwrap();
        assert_eq!(gateway.age, 2400);
        assert_eq!(gateway.teleport_cooldown, 40);
        let saved = Tag::Compound(gateway.additional());
        let loaded = EndGatewayBlockEntity::read(pos, &saved);
        assert_eq!(loaded.age, gateway.age);
        assert!(!loaded.is_cooling_down());
        for _ in 0..39 {
            world.tick_block_entities();
        }
        assert!(!EndGatewayBlockEntity::enter(&mut world, pos));
        world.tick_block_entities();
        assert!(EndGatewayBlockEntity::enter(&mut world, pos));
        assert!(!EndGatewayBlockEntity::enter(&mut world, pos));
    }
}
