//! 拴绳结实体，官方的 `LeashFenceKnotEntity`。
//!
//! 只有挂着的栅栏位置，没有别的状态。每刻检查脚下栅栏还在不在；被拆掉或所有绳子
//! 都断了就消失。
//!
//! A fence leash knot (`LeashFenceKnotEntity`): just the fence position. Each tick it
//! checks the fence still exists; it vanishes when the fence breaks or no rope remains.

use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_data::registries::entity_type;

use super::{
    Entity, EntityKind, EntityUid, KindPublic, KindState, LeashKnot, ctx::EntityCtx, mob::leash,
};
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

/// `getKnot`：`getEntitiesOfClass(LeashFenceKnotEntity.class, new AABB(x - 1, y - 1, z - 1,
/// x + 1, y + 1, z + 1))` 里第一个挂在 `pos` 上的结。挂在同一格的结所在段相同，段内按
/// uid，取到的就是 uid 最小的那个；只借读这个小盒子里的拴绳结。
///
/// `getKnot`: the first knot hanging on `pos` in `getEntitiesOfClass(
/// LeashFenceKnotEntity.class, new AABB(x - 1, y - 1, z - 1, x + 1, y + 1, z + 1))`. Knots
/// on one block share a home section, ordered by uid there, so this is the lowest uid;
/// only the knots in that small box are borrowed.
pub fn get(world: &World, pos: BlockPos) -> Option<EntityUid> {
    let area = Aabb::new(
        f64::from(pos.x) - 1.0,
        f64::from(pos.y) - 1.0,
        f64::from(pos.z) - 1.0,
        f64::from(pos.x) + 1.0,
        f64::from(pos.y) + 1.0,
        f64::from(pos.z) + 1.0,
    );
    let mut found = None;
    world.level().entities_table().for_each_row_by_home_section(
        area,
        Some(&[entity_type::LEASH_KNOT]),
        &mut |row| {
            if found.is_none()
                && matches!(&row.state.kind, KindState::LeashKnot(knot) if knot.pos == pos)
            {
                found = Some(row.public.uid);
            }
        },
    );
    found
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
            crate::entity::ctx::Command::LeashKnotUntied {
                position,
                killed: false,
            },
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
        Self::new(
            EntityKind::LeashKnot(LeashKnot {
                pos,
                invulnerable: false,
            }),
            knot_position(pos),
        )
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
    let mobs = leash::leashed_in_area(world.level(), center, player);
    if mobs.is_empty() {
        return InteractionResult::Pass;
    }
    let existing = get(world, pos);
    let knot = existing.unwrap_or_else(|| create(world, pos));
    let now = world.game_time();
    let mut tied = false;
    for uid in mobs {
        if world.watches(crate::block_hooks::LEASH)
            && can_attach_to(world, uid, knot_position(pos), 0.5)
            && world.vetoes_leash(player, uid, knot, knot_position(pos), true)
        {
            continue;
        }
        let controlled = leash::has_mob_rider(world.level(), uid);
        let mut attached = false;
        world.with_entity_mut(uid, &mut |entity| {
            let position = entity.position;
            let height = entity.dimensions.1;
            entity.with_leashable(|_, mob| {
                if leash::can_have_a_leash_attached_to(
                    mob,
                    controlled,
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
        // `level.gameEvent(BLOCK_ATTACH, pos, Context.of(player))`：在栅栏那一格的中心。
        // At the centre of the fence block.
        player_game_event(world, GameEvent::BlockAttach, center, Some(player), false);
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
    // 第一圈：`leashableLeashedTo(player)` 里 `canHaveALeashAttachedTo(knot)` 的 → 结。
    // First pass: each of `leashableLeashedTo(player)` that `canHaveALeashAttachedTo(knot)`.
    let mut tied = false;
    let mut refused = false;
    for uid in leash::leashed_to(world.level(), player) {
        if can_attach_to(world, uid, knot_position(pos), 0.5) {
            if world.vetoes_leash(player, uid, knot, knot_position(pos), true) {
                refused = true;
                continue;
            }
            world.with_entity_mut(uid, &mut |e| {
                e.with_leashable(|_, m| {
                    leash::set_leashed_to(m, knot, leash::LeashDelayed::Knot(pos))
                });
            });
            tied = true;
        }
    }
    let mut untied = false;
    if !tied && !sneaking && !refused {
        // 第二圈：`leashableLeashedTo(knot)` 里 `canHaveALeashAttachedTo(player)` 的 → 玩家。
        // Second pass: each of `leashableLeashedTo(knot)` that
        // `canHaveALeashAttachedTo(player)` goes back to the player.
        if let Some(view) = world.level().player_view(player) {
            for uid in leash::leashed_to(world.level(), knot) {
                if !can_attach_to(world, uid, view.position, view.height)
                    || world.vetoes_leash(player, uid, player, knot_position(pos), true)
                {
                    continue;
                }
                world.with_entity_mut(uid, &mut |e| {
                    e.with_leashable(|_, m| {
                        leash::set_leashed_to(m, player, leash::LeashDelayed::Entity(player_uuid));
                    });
                });
                untied = true;
            }
        }
    }
    if untied {
        // `setLeashedTo` 的 `notifyLeasheeRemoved`：都解走后结消失。
        notify_leashee_removed(world, knot);
    }
    if tied || untied {
        // `this.gameEvent(BLOCK_ATTACH, player)`：在结的位置，先于放音。
        // At the knot's position, before the sound.
        player_game_event(
            world,
            GameEvent::BlockAttach,
            knot_position(pos),
            Some(player),
            sneaking,
        );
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

/// `Leashable.canHaveALeashAttachedTo(holder)`：`uid` 这个可拴实体到牵引者（脚底
/// `holder_position`、高 `holder_height`）的碰撞盒中心距离不超过断绳距离，且现在可拴。
/// 只克隆这一个候选。
///
/// `Leashable.canHaveALeashAttachedTo(holder)` for the leashable `uid` against a holder
/// standing at `holder_position` with height `holder_height`. Clones this one
/// candidate only.
pub(crate) fn can_attach_to(
    world: &World,
    uid: EntityUid,
    holder_position: Vec3,
    holder_height: f32,
) -> bool {
    let Some(entity) = world.entity(uid) else {
        return false;
    };
    leash::of(&entity.kind).is_some_and(|mob| {
        leash::can_have_a_leash_attached_to(
            mob,
            leash::has_mob_rider(world.level(), uid),
            entity.position,
            entity.dimensions.1,
            holder_position,
            holder_height,
            world.game_time(),
        )
    })
}

/// `notifyLeasheeRemoved`：`holder` 是拴绳结且 `leashableLeashedTo(knot)` 为空时，结消失。
///
/// `notifyLeasheeRemoved`: a knot whose `leashableLeashedTo(knot)` is empty goes away.
pub fn notify_leashee_removed(world: &mut World, holder: EntityUid) {
    if !is_knot(world, holder) {
        return;
    }
    if leash::leashed_to(world.level(), holder).is_empty() {
        world.remove_entity(holder);
    }
}

/// `holder` 是不是表里的拴绳结。 / Whether `uid` is a leash knot in the table.
fn is_knot(world: &World, uid: EntityUid) -> bool {
    world
        .level()
        .entities_table()
        .public_at(uid)
        .is_some_and(|public| matches!(public.kind, KindPublic::LeashKnot { .. }))
}

/// `Leashable.leashableLeashedTo(holder)` 里的每个生物 `dropLeash()`，返回有没有掉。
/// 剪刀剪结和烟花的 `dropAllLeashConnections(null)` 都用它。
pub fn drop_all_leashed_to(world: &mut World, holder: EntityUid) -> bool {
    cut_leads(world, holder, None).unwrap_or(false)
}

pub(crate) fn cut_leads(
    world: &mut World,
    holder: EntityUid,
    player: Option<(EntityUid, Vec3)>,
) -> Option<bool> {
    let mut refused = false;
    let mobs = leash::leashed_to(world.level(), holder);
    // `with_entity_mut` 借着 `world`，掉落物 / 结的移除要等闭包返回后再落地。
    let mut drops = Vec::new();
    for uid in mobs {
        if player.is_some_and(|(id, at)| world.vetoes_leash(id, uid, holder, at, false)) {
            refused = true;
            continue;
        }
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
    (dropped || !refused).then_some(dropped)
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
    player_game_event(world, GameEvent::Shear, source, player, sneaking);
}

/// 以玩家为源的游戏事件（`GameEvent.Context.of(player)`）：潜行、旁观取玩家现在的状态，
/// 找不到玩家时潜行用 `sneaking`；`player` 为 `None` 是字节码里的 `null` 源。
///
/// A game event sourced by a player (`GameEvent.Context.of(player)`): sneaking and
/// spectator come from the player's current view, falling back to `sneaking` when the
/// player is not found; `None` is the bytecode's `null` source.
pub fn player_game_event(
    world: &mut World,
    event: GameEvent,
    at: Vec3,
    player: Option<EntityUid>,
    sneaking: bool,
) {
    let (spectator, sneaking) = match player.and_then(|uid| world.level().player_view(uid)) {
        Some(view) => (view.spectator, view.sneaking),
        None => (false, sneaking),
    };
    world.game_event(
        event,
        at,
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
            other_item: mc_bamboo_data::items::AIR,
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
    fn leash_veto_keeps_the_old_holder_and_skips_shear_fallback() {
        use crate::block_hooks::{
            LEASH, UNLEASH,
            tests::{listen, seen},
        };
        let at = Vec3::new(0.5, 64., 0.5);
        let mut level = level_with_player(at);
        let sink = listen(&mut level, LEASH | UNLEASH, None);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut request = shear_request();
        request.player_uid = PLAYER;
        request.held = ItemStack::new(items::LEAD, 1);
        let free = world.spawn_entity(Entity::by_mob_type(MobType::Cow, at));
        assert_eq!(
            world.interact_mob(free, &request).result,
            InteractionResult::Pass
        );
        assert_eq!(holder_of(&world, free), None);
        let cow = leashed_cow(&mut world, PLAYER, leash::LeashDelayed::Entity([7; 16]), at);
        request.held = ItemStack::empty();
        assert_eq!(
            world.interact_mob(cow, &request).result,
            InteractionResult::Pass
        );
        request.held = ItemStack::new(items::SHEARS, 1);
        let cut = world.interact_mob(cow, &request);
        assert_eq!(cut.result, InteractionResult::Pass);
        assert!(!cut.damage_held);
        let pos = BlockPos::new(2, 64, 0);
        assert_eq!(
            bind_player_mobs(&mut world, PLAYER, pos),
            InteractionResult::Pass
        );
        assert_eq!(get(&world, pos), None);
        let knot = create(&mut world, pos);
        let other = leashed_cow(&mut world, knot, leash::LeashDelayed::Knot(pos), at);
        assert_eq!(
            interact(&mut world, knot, pos, PLAYER, [7; 16], false),
            InteractionResult::Pass
        );
        assert_eq!(
            world.interact_knot(knot, PLAYER, [7; 16], &request.held, Hand::Main, false),
            InteractionResult::Pass
        );
        assert_eq!(holder_of(&world, cow), Some(PLAYER));
        assert_eq!(holder_of(&world, other), Some(knot));
        assert_eq!(lead_count(&world), 0);
        assert_eq!(
            seen(&sink),
            vec![LEASH, UNLEASH, UNLEASH, LEASH, LEASH, UNLEASH]
        );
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
    fn drop_veto_keeps_both_ends_of_a_sheared_chain_detached() {
        use crate::entity::hooks::{self, testing};
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, hooks::DROP_ITEM, true);
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let pos = BlockPos::new(8, 64, 0);
        let knot = create(&mut world, pos);
        let first = leashed_cow(
            &mut world,
            knot,
            leash::LeashDelayed::Knot(pos),
            Vec3::new(0.5, 64., 0.5),
        );
        let second = leashed_cow(
            &mut world,
            first,
            leash::LeashDelayed::Entity([1; 16]),
            Vec3::new(1.5, 64., 0.5),
        );
        assert_eq!(
            world.interact_mob(first, &shear_request()).result,
            InteractionResult::Success
        );
        assert_eq!(
            (holder_of(&world, first), holder_of(&world, second)),
            (None, None)
        );
        assert_eq!(lead_count(&world), 0);
        assert_eq!(
            testing::kinds(&sink),
            [mc_bamboo_data::registries::entity_type::COW; 2]
        );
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

    /// `Invulnerable` 的拴绳结：`BlockAttachedEntity.hurtServer` 先看 `isInvulnerableToBase`，
    /// 生存玩家打不掉，创造玩家和 `#bypasses_invulnerability`（`/kill`）照样打掉。改坏确认：
    /// 拴绳结受伤不看 `invulnerable` 时这条失败。
    ///
    /// An `Invulnerable` knot: `BlockAttachedEntity.hurtServer` checks `isInvulnerableToBase`
    /// first, so a survival player cannot break it while a creative player and
    /// `#bypasses_invulnerability` (`/kill`) still do.
    #[test]
    fn an_invulnerable_knot_only_breaks_for_creative_players_and_bypassing_damage() {
        use crate::entity::{
            hanging::HangingHurt,
            mob::{DamageKind, DamageSource},
        };

        let alive = |world: &World, uid: EntityUid| {
            world
                .level()
                .entity_public(uid)
                .is_some_and(|public| !public.removed)
        };
        for (kind, creative, breaks) in [
            (DamageKind::PlayerAttack, false, false),
            (DamageKind::Explosion, false, false),
            (DamageKind::PlayerAttack, true, true),
            (DamageKind::GenericKill, false, true),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let knot = create(&mut world, BlockPos::new(8, 64, 0));
            world.with_entity_mut(knot, &mut |entity| {
                if let EntityKind::LeashKnot(data) = &mut entity.kind {
                    data.invulnerable = true;
                }
            });
            let source = DamageSource {
                creative_player: creative,
                ..DamageSource::environment(kind)
            };
            let hurt = world.hurt_hanging(knot, HangingHurt::new(&source, 1.0));
            assert_eq!(
                (hurt, alive(&world, knot)),
                (breaks, !breaks),
                "{kind:?} {creative}"
            );
        }
    }

    const PLAYER: EntityUid = 900_000;

    fn level_with_player(position: Vec3) -> TestLevel {
        let mut level = TestLevel::new();
        level
            .players
            .push(crate::entity::mob::throttle::test_player(PLAYER, position));
        level
    }

    fn holder_of(world: &World, uid: EntityUid) -> Option<EntityUid> {
        world
            .entity(uid)
            .and_then(|entity| leash::of(&entity.kind).and_then(leash::leash_holder))
    }

    /// `leashableInArea` 按官方段顺序给出拴在牵引者身上的实体（先登记的在段 x = 0，
    /// 后登记的在段 x = -1），32 格盒子外的、拴在别人身上的都不算。
    ///
    /// `leashableInArea` lists the leashables of one holder in vanilla section order
    /// (the first one added sits in section x = 0, the later one in x = -1); those
    /// outside the 32-block box or tied to someone else do not count.
    #[test]
    fn leashables_in_area_come_in_vanilla_section_order() {
        let mut level = level_with_player(Vec3::new(0.5, 64.0, 0.5));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let to_player = leash::LeashDelayed::Entity([7; 16]);
        let east = leashed_cow(
            &mut world,
            PLAYER,
            to_player.clone(),
            Vec3::new(3.5, 64.0, 0.5),
        );
        let west = leashed_cow(
            &mut world,
            PLAYER,
            to_player.clone(),
            Vec3::new(-3.5, 64.0, 0.5),
        );
        leashed_cow(
            &mut world,
            PLAYER,
            to_player.clone(),
            Vec3::new(20.5, 64.0, 0.5),
        );
        leashed_cow(&mut world, PLAYER + 1, to_player, Vec3::new(1.5, 64.0, 0.5));
        assert_eq!(leash::leashed_to(world.level(), PLAYER), [west, east]);
        let center = Vec3::new(0.5, 64.9, 0.5);
        assert_eq!(
            leash::leashed_in_area(world.level(), center, PLAYER),
            [west, east]
        );
    }

    /// 结的第一圈只收玩家碰撞盒中心 32 格盒子里的：玩家牵着的牛站在 17 格外（离结只有
    /// 8 格，距离判定能过），官方不把它拴到结上。
    ///
    /// The knot's first pass only takes leashables in the 32-block box around the
    /// player's centre: a cow 17 blocks from the player (8 from the knot, close enough
    /// to attach) stays with the player as in vanilla.
    #[test]
    fn a_knot_only_takes_the_players_leashables_in_the_area() {
        let mut level = level_with_player(Vec3::new(0.5, 64.0, 0.5));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let pos = BlockPos::new(10, 64, 0);
        let knot = create(&mut world, pos);
        let cow = leashed_cow(
            &mut world,
            PLAYER,
            leash::LeashDelayed::Entity([7; 16]),
            Vec3::new(17.8, 64.0, 0.5),
        );
        assert_eq!(
            interact(&mut world, knot, pos, PLAYER, [7; 16], false),
            InteractionResult::Pass
        );
        assert_eq!(holder_of(&world, cow), Some(PLAYER));

        let near = leashed_cow(
            &mut world,
            PLAYER,
            leash::LeashDelayed::Entity([7; 16]),
            Vec3::new(5.5, 64.0, 0.5),
        );
        assert_eq!(
            interact(&mut world, knot, pos, PLAYER, [7; 16], false),
            InteractionResult::Success
        );
        assert_eq!(holder_of(&world, near), Some(knot));
        assert_eq!(holder_of(&world, cow), Some(PLAYER));
    }

    /// 结的第二圈要 `canHaveALeashAttachedTo(player)`：结上的牛离玩家超过断绳距离就
    /// 不转回玩家，结和绳子都留着。
    ///
    /// The knot's second pass needs `canHaveALeashAttachedTo(player)`: a cow on the
    /// knot that is beyond snapping distance from the player stays on the knot.
    #[test]
    fn a_knot_hands_back_only_leashables_within_reach_of_the_player() {
        let mut level = level_with_player(Vec3::new(-6.5, 64.0, 0.5));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let pos = BlockPos::new(0, 64, 0);
        let knot = create(&mut world, pos);
        let far = leashed_cow(
            &mut world,
            knot,
            leash::LeashDelayed::Knot(pos),
            Vec3::new(7.5, 64.0, 0.5),
        );
        assert_eq!(
            interact(&mut world, knot, pos, PLAYER, [7; 16], false),
            InteractionResult::Pass
        );
        assert_eq!(holder_of(&world, far), Some(knot));
        assert!(is_knot(&world, knot), "结上还有牛，结不消失");

        let close = leashed_cow(
            &mut world,
            knot,
            leash::LeashDelayed::Knot(pos),
            Vec3::new(-2.5, 64.0, 0.5),
        );
        assert_eq!(
            interact(&mut world, knot, pos, PLAYER, [7; 16], false),
            InteractionResult::Success
        );
        assert_eq!(holder_of(&world, close), Some(PLAYER));
        assert_eq!(holder_of(&world, far), Some(knot));
        assert_eq!(get(&world, pos), Some(knot));
    }

    /// 跨区段边界的被拴生物在 `nearby_leashed_to` 里只出现一次，不因重叠多个区段重复返回。
    ///
    /// A leashed entity straddling a section boundary appears once in `nearby_leashed_to`,
    /// not once per overlapping section.
    #[test]
    fn nearby_leashed_to_deduplicates_entity_straddling_section_boundary() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let holder = world.spawn_entity(Entity::by_mob_type(
            MobType::Cow,
            Vec3::new(15.5, 64.0, 0.5),
        ));
        // 牛宽 0.9，放在 x = 16.0 时碰撞盒 [15.55, 16.45] 横跨区段 0 和区段 1。
        // A cow has width 0.9, so at x = 16.0 its box [15.55, 16.45] overlaps sections 0 and 1.
        let straddler = leashed_cow(
            &mut world,
            holder,
            leash::LeashDelayed::Entity([2; 16]),
            Vec3::new(16.0, 64.0, 0.5),
        );
        let holder_entity = world.entity(holder).expect("holder exists");
        assert_eq!(world.nearby_leashed_to(&holder_entity), vec![straddler]);
    }

    /// `bind_player_mobs` 和 `interact_knot`（拴上 / 解开）都要发 `GameEvent::BlockAttach`，
    /// 附近的幽匿感测体在振动到达后进入激活态且频率为 10（`BLOCK_ATTACH` 的振动频率）。
    ///
    /// Both `bind_player_mobs` and `interact_knot` (tie and untie) emit `GameEvent::BlockAttach`
    /// and activate a nearby sculk sensor with frequency 10 (`BLOCK_ATTACH`'s vibration frequency).
    #[test]
    fn bind_and_knot_interact_emit_block_attach_and_trigger_sculk_sensor() {
        use crate::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            state::{BlockState, POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
        };
        use mc_bamboo_data::blocks;

        let mut level = level_with_player(Vec3::new(2.5, 64.0, 0.5));
        let fence = BlockPos::new(4, 64, 0);
        let sensor = BlockPos::new(6, 64, 0);
        let mut ticks = BlockTicks::new();
        ticks.set_time(100);
        let cow;
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block(fence, BlockState(blocks::OAK_FENCE).default_state(), 3);
            world.set_block(sensor, BlockState(blocks::SCULK_SENSOR).default_state(), 3);
            world.set_block_entity(create_block_entity(sensor, false));
            cow = leashed_cow(
                &mut world,
                PLAYER,
                leash::LeashDelayed::Entity([7; 16]),
                Vec3::new(2.5, 64.0, 0.5),
            );
            assert_eq!(
                bind_player_mobs(&mut world, PLAYER, fence),
                InteractionResult::SuccessServer
            );
        }
        // 振动从 (4.5, 64.5, 0.5) 传到 (6.5, 64.5, 0.5)，距离 2 格 = 2 刻后激活。
        let mut activated = false;
        for step in 1..=6 {
            let now = 100 + step;
            ticks.set_time(now);
            let _ = crate::run_due_ticks(&mut level, &mut ticks, now);
            let _ = crate::run_block_entity_tick(&mut level, &mut ticks);
            let world = World::new(&mut level, &mut ticks);
            let state = world.block_state(sensor);
            if state.get(SCULK_SENSOR_PHASE) == SculkSensorPhase::Active {
                assert_eq!(
                    world
                        .block_entity::<SculkSensorEntity>(sensor)
                        .expect("sensor be")
                        .last_frequency(),
                    10
                );
                assert!(state.get(POWER) > 0);
                activated = true;
                break;
            }
        }
        assert!(
            activated,
            "bind_player_mobs must trigger sculk sensor via BLOCK_ATTACH"
        );

        // 等感测体回待命后再右键结解开牛，同样发 `BLOCK_ATTACH` 再次激活。
        for step in 7..=60 {
            let now = 100 + step;
            ticks.set_time(now);
            let _ = crate::run_due_ticks(&mut level, &mut ticks, now);
            let _ = crate::run_block_entity_tick(&mut level, &mut ticks);
        }
        let knot;
        {
            let mut world = World::new(&mut level, &mut ticks);
            assert_eq!(
                world.block_state(sensor).get(SCULK_SENSOR_PHASE),
                SculkSensorPhase::Inactive
            );
            knot = get(&world, fence).expect("knot exists");
            assert_eq!(
                world.interact_knot(
                    knot,
                    PLAYER,
                    [7; 16],
                    &ItemStack::empty(),
                    Hand::Main,
                    false
                ),
                InteractionResult::Success
            );
            assert_eq!(holder_of(&world, cow), Some(PLAYER));
        }
        let mut reactivated = false;
        for step in 61..=68 {
            let now = 100 + step;
            ticks.set_time(now);
            let _ = crate::run_due_ticks(&mut level, &mut ticks, now);
            let _ = crate::run_block_entity_tick(&mut level, &mut ticks);
            let world = World::new(&mut level, &mut ticks);
            if world.block_state(sensor).get(SCULK_SENSOR_PHASE) == SculkSensorPhase::Active {
                assert_eq!(
                    world
                        .block_entity::<SculkSensorEntity>(sensor)
                        .expect("sensor be")
                        .last_frequency(),
                    10
                );
                reactivated = true;
                break;
            }
        }
        assert!(
            reactivated,
            "interact_knot untie must trigger sculk sensor via BLOCK_ATTACH"
        );
    }

    #[test]
    fn hurt_and_explosion_destroy_leash_knot_emit_entity_die_and_untie_cow() {
        use crate::{
            Effect,
            entity::{explosion::blast_entities_for_test, hanging::HangingHurt},
            state::BlockState,
        };
        use mc_bamboo_data::blocks;

        let fence = BlockPos::new(4, 64, 0);
        let mut level = TestLevel::new();
        level.set(fence, BlockState(blocks::OAK_FENCE).default_state());
        level.enable_game_event_log();
        let mut ticks = BlockTicks::new();
        ticks.set_time(200);

        // 玩家攻击（包含创造模式）：结消失、发 `ENTITY_DIE`、播 `LEAD_UNTIED`、牛下刻掉拴绳。
        for creative in [false, true] {
            let mut world = World::new(&mut level, &mut ticks);
            let knot = create(&mut world, fence);
            let cow = leashed_cow(
                &mut world,
                knot,
                leash::LeashDelayed::Knot(fence),
                Vec3::new(2.5, 64.0, 0.5),
            );
            world.drain_effects();
            assert!(world.hurt_hanging(knot, HangingHurt::player(creative).with_source(Some(7))));
            assert!(world.entity(knot).is_none());
            let effects = world.drain_effects();
            let untied_sound = i32::from(mc_bamboo_data::sound_event("minecraft:item.lead.untied"));
            assert!(
                effects
                    .iter()
                    .any(|e| matches!(e, Effect::Sound { sound, .. } if *sound == untied_sound))
            );
            let before_leads = lead_count(&world);
            world.tick_entities();
            assert_eq!(lead_count(&world), before_leads + 1);
            assert!(
                !world
                    .entity(cow)
                    .is_some_and(|e| e.kind.mob().is_some_and(|m| m.leash.is_some()))
            );
            world.remove_entity(cow);
        }
        let events = level.take_game_event_log();
        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .all(|(ev, at, _)| *ev == GameEvent::EntityDie && *at == knot_position(fence))
        );

        // 水下爆炸不伤结；干爆炸立刻摧毁结、发 `ENTITY_DIE`；`entity_drops=false` 时牛解绳不掉拴绳。
        level.rules.entity_drops = false;
        let mut world = World::new(&mut level, &mut ticks);
        let knot = create(&mut world, fence);
        let cow = leashed_cow(
            &mut world,
            knot,
            leash::LeashDelayed::Knot(fence),
            Vec3::new(2.5, 64.0, 0.5),
        );
        blast_entities_for_test(&mut world, Vec3::new(4.5, 64.5, 2.0), 4.0, true, true);
        assert!(
            world.entity(knot).is_some(),
            "water blast must spare leash knot"
        );
        blast_entities_for_test(&mut world, Vec3::new(4.5, 64.5, 2.0), 4.0, false, true);
        assert!(
            world.entity(knot).is_none(),
            "dry blast must destroy leash knot immediately"
        );
        let before_leads = lead_count(&world);
        world.tick_entities();
        assert_eq!(
            lead_count(&world),
            before_leads,
            "entity_drops=false must not drop lead"
        );
        assert!(
            !world
                .entity(cow)
                .is_some_and(|e| e.kind.mob().is_some_and(|m| m.leash.is_some()))
        );
        let blast_events = level.take_game_event_log();
        assert!(
            blast_events
                .iter()
                .any(|(ev, at, _)| *ev == GameEvent::EntityDie && *at == knot_position(fence))
        );
    }

    #[test]
    fn arrow_trident_and_snowball_destroy_leash_knot() {
        use crate::{
            Effect,
            entity::thrown_egg::{EggShot, ThrowableKind},
            state::BlockState,
        };
        use mc_bamboo_data::blocks;

        let fence = BlockPos::new(4, 64, 0);
        let target = knot_position(fence).add(Vec3::new(0.0, 0.25, 0.0));
        for kind in ["arrow", "trident", "snowball"] {
            let mut level = TestLevel::new();
            level.set(fence, BlockState(blocks::OAK_FENCE).default_state());
            level.enable_game_event_log();
            let mut ticks = BlockTicks::new();
            ticks.set_time(300);
            let mut world = World::new(&mut level, &mut ticks);
            let knot = create(&mut world, fence);
            match kind {
                "arrow" => {
                    let mut arrow = Entity::arrow(target.add(Vec3::new(0.0, 0.0, 1.0)));
                    arrow.delta = Vec3::new(0.0, 0.0, -2.0);
                    world.spawn_entity(arrow);
                }
                "trident" => {
                    let mut trident = Entity::trident(target.add(Vec3::new(0.0, 0.0, 1.0)));
                    trident.delta = Vec3::new(0.0, 0.0, -2.0);
                    world.spawn_entity(trident);
                }
                "snowball" => {
                    let mut ball = Entity::thrown_egg(&EggShot {
                        position: target.add(Vec3::new(0.0, 0.0, 1.0)),
                        direction: Vec3::new(0.0, 0.0, -1.0),
                        power: 1.5,
                        uncertainty: 0.0,
                        projectile: ThrowableKind::Snowball,
                        source_movement: None,
                        owner: None,
                        owner_uuid: None,
                        item: ItemStack::new(items::SNOWBALL, 1),
                    });
                    ball.delta = Vec3::new(0.0, 0.0, -2.0);
                    world.spawn_entity(ball);
                }
                _ => unreachable!(),
            }
            world.tick_entities();
            assert!(
                world.entity(knot).is_none(),
                "{kind} must destroy leash knot"
            );
            let effects = world.drain_effects();
            assert!(
                !effects
                    .iter()
                    .any(|e| matches!(e, Effect::KilledByArrow { .. })),
                "{kind} must not fire KilledByArrow on leash knot"
            );
            let events = level.take_game_event_log();
            assert!(
                events
                    .iter()
                    .any(|(ev, at, _)| *ev == GameEvent::EntityDie && *at == knot_position(fence)),
                "{kind} must emit ENTITY_DIE on leash knot"
            );
        }
    }
}
