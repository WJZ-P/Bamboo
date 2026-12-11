//! 考古刷子的射线和可刷方块实体。
//! Archaeology brush ray casts and brushable block entities.

use std::any::Any;

use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks, sounds::sound_event};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{ComponentPatch, archive::stack},
    item::ItemStack,
};

use crate::{
    Aabb, BlockEntity, BlockState, CollisionContext, EntityContext, World,
    archive::{Error, tag},
    context::{Actor, BlockHit},
    entity::{Entity, arrow},
    state::DUSTED,
    world::block_center_public,
};

/// 持续使用刷子的最长时间。
/// Maximum continuous brush use time.
pub const USE_DURATION: i32 = 200;

/// 当前视线能刷到的方块，碰撞体和挡在前面的实体都会截断射线。
/// The block along the brush ray, clipped against colliders and pickable entities.
pub fn hit(world: &World, actor: &Actor, powder_snow_walkable: bool) -> Option<BlockHit> {
    let (from, to) = actor.view_segment();
    let player = world.level().player_view(actor.uid);
    let context = CollisionContext::Entity(EntityContext {
        fall_distance: 0.0,
        bottom: actor.position.y,
        falling_block: false,
        descending: actor.secondary_use,
        placement: false,
        powder_snow_walkable,
        stands_on_lava: false,
    });
    let hit = arrow::clip_including_border(world, from, to, context)?;
    let delta = to.subtract(from);
    let (width, height) = player.map_or((0.6, 1.8), |p| (f64::from(p.width), f64::from(p.height)));
    let half = width * 0.5;
    let pos = actor.position;
    let search = Aabb::new(
        pos.x - half,
        pos.y,
        pos.z - half,
        pos.x + half,
        pos.y + height,
        pos.z + half,
    )
    .expanded_towards(delta.x, delta.y, delta.z)
    .inflated(1.0);

    let mut blocked = false;
    world.level().for_each_entity_in(search, &mut |entity| {
        blocked |= entity.is_pickable()
            && arrow::clip_entity(entity.bounding_box(), from, hit.location).is_some();
    });
    world.level().for_each_player(&mut |other| {
        if other.uid != actor.uid && other.game_mode != 3 {
            let pos = other.position;
            let half = f64::from(other.width) * 0.5;
            let bounds = Aabb::new(
                pos.x - half,
                pos.y,
                pos.z - half,
                pos.x + half,
                pos.y + f64::from(other.height),
                pos.z + half,
            );
            blocked |= search.intersects(bounds)
                && arrow::clip_entity(bounds, from, hit.location).is_some();
        }
    });
    (!blocked).then_some(hit)
}

/// `BrushItem.onUseTick` 命中方块时的刷动节拍。
/// Stroke cadence when `BrushItem.onUseTick` hits a block.
pub fn is_stroke(remaining: i32) -> bool {
    (USE_DURATION - remaining + 1) % 10 == 5
}

/// 结算一次刷动，刷完时损耗一格刷子耐久。
/// Apply a brush stroke, spending one point of durability on completion.
pub fn stroke(world: &mut World, hit: BlockHit, actor: &Actor, hand: Hand, tool: &ItemStack) {
    let state = world.block_state(hit.pos);
    // 服务端的 addParticle 不发包，但仍取数。客户端按使用动画自己生成这些粒子。
    // Server addParticle is a no-op, but still consumes draws. Clients generate the dust locally.
    if !state.is_air() && !state.is(blocks::BARRIER) {
        let count = 7 + world.random().next_int(5);
        for _ in 0..count {
            world.random().next_double();
            world.random().next_double();
        }
    }
    let sound = if state.is(blocks::SUSPICIOUS_SAND) {
        "minecraft:item.brush.brushing.sand"
    } else if state.is(blocks::SUSPICIOUS_GRAVEL) {
        "minecraft:item.brush.brushing.gravel"
    } else {
        "minecraft:item.brush.brushing.generic"
    };
    world.play_block_sound_except(hit.pos, sound_event(sound), 1.0, 1.0);
    if !state.is_a(BlockAncestor::BrushableBlock) {
        return;
    }
    let complete = world
        .with_block_entity::<BrushableBlockEntity, _>(hit.pos, |entity, world| {
            entity.brush(world, state, hit.face, actor.uid, tool)
        })
        .unwrap_or(false);
    if complete {
        crate::durability::hurt_hand(world, hand, 1);
    }
}

/// 可疑沙子和沙砾的战利品、露出面和刷扫进度。
/// Loot, exposed face, and progress for suspicious sand and gravel.
#[derive(Debug)]
pub struct BrushableBlockEntity {
    pos: BlockPos,
    loot: Option<(String, i64)>,
    item: ItemStack,
    direction: Option<Direction>,
    count: u8,
    reset_at: i64,
    cooldown_until: i64,
}

impl BrushableBlockEntity {
    /// 新放置的空可刷方块。
    /// A newly placed brushable block with no loot.
    pub fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            loot: None,
            item: ItemStack::empty(),
            direction: None,
            count: 0,
            reset_at: 0,
            cooldown_until: 0,
        }
    }

    /// 读取官方保存的内容。刷扫次数和时间只存在于运行时。
    /// Load vanilla data. Brush counts and timers live only in memory.
    pub fn read(pos: BlockPos, tag: &Tag) -> Self {
        let mut entity = Self::new(pos);
        entity.loot = tag::string_or(tag, "LootTable")
            .map(|table| (table.to_owned(), tag::long_or(tag, "LootTableSeed", 0)));
        if entity.loot.is_none()
            && let Some((item, count, patch)) =
                tag::field(tag, "item").and_then(|value| stack::decode_stack(value).ok())
        {
            let (added, removed) = patch.to_opaque();
            entity.item = ItemStack {
                added,
                removed,
                ..ItemStack::new(item, count)
            };
        }
        entity.direction = tag::field(tag, "hit_direction").and_then(|value| match value {
            Tag::Int(id) => Some(Direction::from_id(*id)),
            _ => None,
        });
        entity
    }

    /// 客户端渲染的露出面和物品。
    /// The exposed face and item used by the client renderer.
    pub fn update_tag(&self) -> Tag {
        let mut fields = Vec::new();
        if let Some(direction) = self.direction {
            fields.push(("hit_direction".into(), Tag::Int(direction.id())));
        }
        if let Ok(Some(item)) = self.item_tag() {
            fields.push(("item".into(), item));
        }
        Tag::Compound(fields)
    }

    fn item_tag(&self) -> Result<Option<Tag>, Error> {
        if self.item.is_empty() {
            return Ok(None);
        }
        let patch = ComponentPatch::from_opaque(&self.item)
            .map_err(|error| Error::new(error.to_string()))?;
        let tag = stack::encode_stack(self.item.item, self.item.count, &patch)
            .map_err(|error| Error::new(error.to_string()))?;
        Ok(Some(tag.to_tag()))
    }

    fn dusted(&self) -> i32 {
        match self.count {
            0 => 0,
            1..=2 => 1,
            3..=5 => 2,
            _ => 3,
        }
    }

    fn brush(
        &mut self,
        world: &mut World,
        state: BlockState,
        direction: Direction,
        player: i32,
        tool: &ItemStack,
    ) -> bool {
        let now = world.game_time();
        self.direction.get_or_insert(direction);
        self.reset_at = now.saturating_add(40);
        if now < self.cooldown_until {
            return false;
        }
        self.cooldown_until = now.saturating_add(10);
        if let Some((table, seed)) = self.loot.take() {
            if player < crate::entity::FIRST_ENTITY_ID {
                world.push_effect(crate::Effect::Advancement {
                    player,
                    event: crate::level::AdvancementEvent::GenerateLoot {
                        loot_table: table.clone(),
                    },
                });
            }
            self.item = world
                .level_mut()
                .brush_loot(self.pos, &table, seed, player, tool);
        }
        let before = self.dusted();
        self.count += 1;
        if self.count == 10 {
            if !self.item.is_empty() {
                let drop_pos = self.pos.relative(self.direction.unwrap_or(Direction::Up));
                let mut item = std::mem::replace(&mut self.item, ItemStack::empty());
                item.count = item.count.min(10 + world.random().next_int(21));
                let pos = block_center_public(drop_pos).add(Vec3::new(0.0, 0.125, 0.0));
                let id = world.spawn_entity(Entity::ground_item(pos, item));
                world.with_entity_mut(id, &mut |entity| entity.delta = Vec3::new(0.0, 0.0, 0.0));
            }
            world.level_event(3008, self.pos, state.0 as i32);
            let replacement = if state.is(blocks::SUSPICIOUS_SAND) {
                blocks::SAND
            } else {
                blocks::GRAVEL
            };
            world.set_block_and_update(self.pos, BlockState(replacement));
            return true;
        }
        world.schedule_tick(self.pos, state.block(), 2);
        if before != self.dusted() {
            world
                .level_mut()
                .set_brush_update_tag(self.pos, &self.update_tag());
            world.set_block_and_update(self.pos, state.with(DUSTED, self.dusted()));
        }
        false
    }

    /// 计划刻先检查刷数回退，再判断方块是否下落。
    /// The scheduled tick checks brush decay before deciding whether to fall.
    pub(crate) fn check_reset(&mut self, world: &mut World, state: BlockState) {
        let now = world.game_time();
        if self.count != 0 && now >= self.reset_at {
            let before = self.dusted();
            self.count = self.count.saturating_sub(2);
            if before != self.dusted() {
                if self.count == 0 {
                    self.direction = None;
                }
                world
                    .level_mut()
                    .set_brush_update_tag(self.pos, &self.update_tag());
                world.set_block_and_update(self.pos, state.with(DUSTED, self.dusted()));
            }
            self.reset_at = now.saturating_add(4);
        }
        if self.count == 0 {
            self.direction = None;
            self.reset_at = 0;
            self.cooldown_until = 0;
        } else {
            world.schedule_tick(self.pos, state.block(), 2);
        }
    }
}

impl BlockEntity for BrushableBlockEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, _world: &mut World) {}

    fn sleep_from(&mut self, _now: i64) -> Option<i64> {
        Some(i64::MAX)
    }

    fn rebase(&mut self, delta: i64) {
        if self.count != 0 {
            self.reset_at = self.reset_at.saturating_add(delta);
            self.cooldown_until = self.cooldown_until.saturating_add(delta);
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, Error> {
        let mut fields = Vec::new();
        if let Some((table, seed)) = &self.loot {
            fields.push(("LootTable".into(), Tag::String(table.clone())));
            if *seed != 0 {
                fields.push(("LootTableSeed".into(), Tag::Long(*seed)));
            }
        } else if let Some(item) = self.item_tag()? {
            fields.push(("item".into(), item));
        }
        Ok(fields)
    }
}
