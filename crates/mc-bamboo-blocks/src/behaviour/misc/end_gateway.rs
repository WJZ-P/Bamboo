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
            age: archive::tag::long_or(raw, "Age", 0),
            exit: archive::tag::field(raw, "exit_portal")
                .and_then(decode_exit)
                .filter(|&exit| is_in_spawnable_bounds(exit)),
            exact: archive::tag::bool_or(raw, "ExactTeleport", false),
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

    /// 当前能否响应实体进入。
    ///
    /// Whether an entity can enter now.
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

fn decode_exit(tag: &Tag) -> Option<BlockPos> {
    let coords = match tag {
        Tag::IntArray(coords) => {
            let [x, y, z] = *coords.as_slice() else {
                return None;
            };
            [x, y, z]
        }
        Tag::List(coords) => {
            let [x, y, z] = coords.as_slice() else {
                return None;
            };
            [
                archive::tag::java_i32(x).ok()?,
                archive::tag::java_i32(y).ok()?,
                archive::tag::java_i32(z).ok()?,
            ]
        }
        _ => return None,
    };
    Some(BlockPos::new(coords[0], coords[1], coords[2]))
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
