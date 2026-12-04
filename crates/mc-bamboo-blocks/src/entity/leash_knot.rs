//! 拴绳结实体，官方的 `LeashFenceKnotEntity`。
//!
//! 只有挂着的栅栏位置，没有别的状态。每刻检查脚下栅栏还在不在；被拆掉或所有绳子
//! 都断了就消失。
//!
//! A fence leash knot (`LeashFenceKnotEntity`): just the fence position. Each tick it
//! checks the fence still exists; it vanishes when the fence breaks or no rope remains.

use mc_bamboo_core::{BlockPos, Vec3};

use super::{Entity, EntityKind, EntityUid, LeashKnot, ctx::EntityCtx, mob::leash};
use crate::{
    InteractionResult,
    game_event::{GameEvent, dispatch::EventContext},
    world::World,
};

/// `LeashFenceKnotEntity` 挂着的世界位置（栅栏那一格的上方 0.375 格处）。
pub fn knot_position(pos: BlockPos) -> mc_bamboo_core::Vec3 {
    mc_bamboo_core::Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.375,
        f64::from(pos.z) + 0.5,
    )
}

/// 新建一个拴绳结，放在 `pos` 那一格上。
pub fn create(world: &mut World, pos: BlockPos) -> EntityUid {
    world.spawn_entity(Entity::leash_knot(pos))
}

/// `getKnot`：在 `pos` 附近一格里找已经存在的拴绳结。
pub fn get(world: &World, pos: BlockPos) -> Option<EntityUid> {
    for entity in world.live_entities() {
        if let EntityKind::LeashKnot(knot) = &entity.kind
            && knot.pos == pos
        {
            return Some(entity.id);
        }
    }
    None
}

/// `getOrCreateKnot`：有就用，没有就造一个。
pub fn get_or_create(world: &mut World, pos: BlockPos) -> EntityUid {
    get(world, pos).unwrap_or_else(|| create(world, pos))
}

/// `BlockAttachedEntity.tick`：栅栏不在了就消失。
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let EntityKind::LeashKnot(knot) = &me.kind else {
        return;
    };
    if !survives(ctx, knot.pos) {
        let position = me.position;
        me.discard();
        // `LeashFenceKnotEntity.dropItem`：`playSound(LEAD_UNTIED, 1, 1)`（只放音不掉拴绳）。
        ctx.emit(
            crate::entity::ctx::Command::LeashKnotUntied { position },
            me,
        );
    }
}

/// `survives()`：`blockState(pos).is(#fences)`。
pub fn survives(ctx: &dyn EntityCtx, pos: BlockPos) -> bool {
    ctx.blocks()
        .block_state(pos)
        .is_tagged(mc_bamboo_data::tags::block_tags::FENCES)
}

/// `Entity.leash_knot` 构造：位置是 `pos` 那一格的上方 0.375 格。
impl Entity {
    pub fn leash_knot(pos: BlockPos) -> Self {
        Self::new(EntityKind::LeashKnot(LeashKnot { pos }), knot_position(pos))
    }
}

/// `LeadItem.bindPlayerMobs`：把玩家牵着的生物都转到 `pos` 这一格的拴绳结上。
pub fn bind_player_mobs(world: &mut World, player: EntityUid, pos: BlockPos) -> InteractionResult {
    let center = mc_bamboo_core::Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    );
    // `leashableInArea(level, center, holder == player)`。
    let mut mobs = Vec::new();
    for entity in world.live_entities() {
        if let Some(mob) = leash::of(&entity.kind)
            && leash::leash_holder(mob) == Some(player)
            && leash::in_leashable_area(entity.bounding_box(), center)
        {
            mobs.push(entity.id);
        }
    }
    if mobs.is_empty() {
        return InteractionResult::Pass;
    }
    let existing = get(world, pos);
    let knot = existing.unwrap_or_else(|| create(world, pos));
    let now = world.game_time();
    let mut tied = false;
    for uid in mobs {
        let mut attached = false;
        world.with_entity_mut(uid, &mut |entity| {
            let position = entity.position;
            let height = entity.dimensions.1;
            entity.with_leashable(|me, mob| {
                if leash::can_have_a_leash_attached_to(
                    mob,
                    &me.passengers,
                    position,
                    height,
                    knot_position(pos),
                    0.5,
                    now,
                ) {
                    leash::set_leashed_to(mob, knot, leash::LeashDelayed::Knot(pos));
                    attached = true;
                }
            });
        });
        tied |= attached;
    }
    if tied {
        // `playPlacementSound`：`playSound(LEAD_TIED, 1, 1)`。
        world.play_sound(
            knot_position(pos),
            mc_bamboo_data::sound_event("minecraft:item.lead.tied"),
            mc_bamboo_data::sounds::NEUTRAL,
            1.0,
            1.0,
            false,
        );
        InteractionResult::SuccessServer
    } else {
        // 一个都没拴上，而且这个结是新建的：拆掉。
        if existing.is_none() {
            world.remove_entity(knot);
        }
        InteractionResult::Pass
    }
}

/// `LeashFenceKnotEntity.interact`：先试把玩家牵着的生物拴到结上；一个都没拴上且没
/// 潜行时，把结上的生物转回玩家。`shears` 分支由调用方（生物交互）处理。
pub fn interact(
    world: &mut World,
    knot: EntityUid,
    pos: BlockPos,
    player: EntityUid,
    player_uuid: [u8; 16],
    sneaking: bool,
) -> InteractionResult {
    // 第一圈：玩家牵着的生物 → 结。
    let mut tied = false;
    for entity in world.live_entities() {
        let Some(mob) = leash::of(&entity.kind) else {
            continue;
        };
        if leash::leash_holder(mob) != Some(player) {
            continue;
        }
        let position = entity.position;
        let height = entity.dimensions.1;
        let can = leash::can_have_a_leash_attached_to(
            mob,
            &entity.passengers,
            position,
            height,
            knot_position(pos),
            0.5,
            world.game_time(),
        );
        if can {
            world.with_entity_mut(entity.id, &mut |e| {
                e.with_leashable(|_, m| {
                    leash::set_leashed_to(m, knot, leash::LeashDelayed::Knot(pos))
                });
            });
            tied = true;
        }
    }
    let mut untied = false;
    if !tied && !sneaking {
        // 第二圈：结上的生物 → 玩家。
        for entity in world.live_entities() {
            let Some(mob) = leash::of(&entity.kind) else {
                continue;
            };
            if leash::leash_holder(mob) != Some(knot) {
                continue;
            }
            world.with_entity_mut(entity.id, &mut |e| {
                e.with_leashable(|_, m| {
                    leash::set_leashed_to(m, player, leash::LeashDelayed::Entity(player_uuid));
                });
            });
            untied = true;
        }
    }
    if untied {
        // `setLeashedTo` 的 `notifyLeasheeRemoved`：都解走后结消失。
        notify_leashee_removed(world, knot);
    }
    if tied || untied {
        world.play_sound(
            knot_position(pos),
            mc_bamboo_data::sound_event("minecraft:item.lead.tied"),
            mc_bamboo_data::sounds::NEUTRAL,
            1.0,
            1.0,
            false,
        );
        InteractionResult::Success
    } else {
        InteractionResult::Pass
    }
}

/// `notifyLeasheeRemoved`：`holder` 是拴绳结且没有生物还拴在它身上时，结消失。
pub fn notify_leashee_removed(world: &mut World, holder: EntityUid) {
    if !is_knot(world, holder) {
        return;
    }
    let empty = !world.live_entities().iter().any(|entity| {
        leash::of(&entity.kind).is_some_and(|mob| leash::leash_holder(mob) == Some(holder))
    });
    if empty {
        world.remove_entity(holder);
    }
}

/// `holder` 是不是拴绳结。
fn is_knot(world: &World, uid: EntityUid) -> bool {
    world
        .live_entities()
        .iter()
        .any(|entity| entity.id == uid && matches!(entity.kind, EntityKind::LeashKnot(_)))
}

/// `Leashable.leashableLeashedTo(holder)` 里的每个生物 `dropLeash()`，返回有没有掉。
/// 剪刀剪结和烟花的 `dropAllLeashConnections(null)` 都用它。
pub fn drop_all_leashed_to(world: &mut World, holder: EntityUid) -> bool {
    let mut mobs = Vec::new();
    for entity in world.live_entities() {
        if let Some(mob) = leash::of(&entity.kind)
            && leash::leash_holder(mob) == Some(holder)
        {
            mobs.push(entity.id);
        }
    }
    // `with_entity_mut` 借着 `world`，掉落物 / 结的移除要等闭包返回后再落地。
    let mut drops = Vec::new();
    for uid in mobs {
        let mut drop = None;
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_leashable(|me, mob| {
                drop = leash::begin_drop_leash(me, mob);
            });
        });
        if let Some(drop) = drop {
            drops.push(drop);
        }
    }
    let dropped = !drops.is_empty();
    for drop in drops {
        leash::finish_drop_leash(world, drop);
    }
    dropped
}

/// `Entity.dropAllLeashConnections(player)` 收尾的 `gameEvent(GameEvent.SHEAR, player)`。
///
/// 字节码在 `dropped` 后无条件调用，没有 `player != null` 判断；`LevelAccessor` 把
/// `null` 也包成 `GameEvent.Context(null, null)`，`VibrationSystem.User` 接受空源实体。
/// 烟花 `use` 传 `None` 表示字节码里的 `null` 源，剪刀路径传 `Some(player)`。
pub fn shear_game_event(
    world: &mut World,
    source: Vec3,
    player: Option<EntityUid>,
    sneaking: bool,
) {
    let (spectator, sneaking) = match player.and_then(|uid| {
        world
            .player_views()
            .into_iter()
            .find(|view| view.uid == uid)
    }) {
        Some(view) => (view.spectator, view.sneaking),
        None => (false, sneaking),
    };
    world.game_event(
        GameEvent::Shear,
        source,
        EventContext {
            sneaking,
            spectator,
            source_player: player,
            source_entity: player,
            ..Default::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlockTicks,
        entity::mob::{MobType, interact::MobInteractRequest},
        testing::TestLevel,
    };
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::item::ItemStack;

    fn lead_count(world: &World) -> usize {
        world
            .live_entities()
            .iter()
            .filter(|entity| {
                matches!(&entity.kind, EntityKind::Item(item) if item.stack.item == items::LEAD)
            })
            .count()
    }

    fn shear_request() -> MobInteractRequest {
        MobInteractRequest {
            player_uid: 7,
            player_uuid: [7; 16],
            hand: Hand::Main,
            held: ItemStack::new(items::SHEARS, 1),
            creative: false,
            position: Vec3::new(0.5, 64.0, 0.5),
            player_height: 1.8,
            sneaking: false,
            difficulty: 2,
            hit_pos: None,
            spectator: false,
        }
    }

    fn leashed_cow(
        world: &mut World,
        holder: EntityUid,
        attachment: leash::LeashDelayed,
        position: Vec3,
    ) -> EntityUid {
        let uid = world.spawn_entity(Entity::by_mob_type(MobType::Cow, position));
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_leashable(|_, mob| {
                leash::set_leashed_to(mob, holder, attachment.clone());
            });
        });
        uid
    }

    #[test]
    fn shears_on_a_knot_drop_one_lead_per_leashed_mob() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let pos = BlockPos::new(8, 64, 0);
        let knot = create(&mut world, pos);
        for i in 0..2 {
            leashed_cow(
                &mut world,
                knot,
                leash::LeashDelayed::Knot(pos),
                Vec3::new(0.5 + f64::from(i), 64.0, 0.5),
            );
        }
        assert_eq!(lead_count(&world), 0, "起步没有拴绳掉落物");

        let shears = ItemStack::new(items::SHEARS, 1);
        assert_eq!(
            world.interact_knot(knot, 7, [7; 16], &shears, Hand::Main, false),
            InteractionResult::Success
        );
        assert_eq!(lead_count(&world), 2, "两头牛各掉一根拴绳");
    }

    #[test]
    fn shears_on_a_leashed_mob_drop_leads_for_self_and_others() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let pos = BlockPos::new(8, 64, 0);
        let knot = create(&mut world, pos);
        let target = leashed_cow(
            &mut world,
            knot,
            leash::LeashDelayed::Knot(pos),
            Vec3::new(0.5, 64.0, 0.5),
        );
        // 另一头牛拴在目标牛身上：`dropAllLeashConnections` 两端都掉。
        leashed_cow(
            &mut world,
            target,
            leash::LeashDelayed::Entity([1; 16]),
            Vec3::new(1.5, 64.0, 0.5),
        );
        assert_eq!(lead_count(&world), 0, "起步没有拴绳掉落物");

        assert_eq!(
            world.interact_mob(target, &shear_request()).result,
            InteractionResult::Success
        );
        assert_eq!(lead_count(&world), 2, "自己 + 拴在自己身上的牛各掉一根");
    }
}
