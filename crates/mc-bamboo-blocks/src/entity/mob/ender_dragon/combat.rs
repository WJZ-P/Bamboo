//! 龙动世界的那几样：水晶回血（`checkCrystals`）、翅膀击退和头颈伤人（`knockBack` /
//! `hurt(List)`）、撞墙毁方块（`checkWalls`）、水晶被打掉（`onCrystalDestroyed`）。
//!
//! What the dragon does to the world: crystal healing, wing knockback, head
//! and neck damage, wall breaking and the crystal-destroyed callback.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::{registries::attribute, tags::block_tags};

use super::{BODY, HEAD, NECK, WING1, WING2, part_box, phases};
use crate::{
    entity::{
        Entity, EntityUid, KindPublic,
        ctx::{Command, EntityCtx},
        mob::{DamageKind, DamageSource, Mob, PostAttack},
        post_attack,
    },
    state::BlockState,
};

/// `checkCrystals`：记着的水晶没了就忘掉，还在时每 10 刻回 1 点血；然后十分之一的机会
/// 在 32 格内重新找最近的水晶。
///
/// `checkCrystals`.
pub(super) fn check_crystals(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
    if let Some(crystal) = mob.dragon.nearest_crystal {
        let alive = ctx
            .other(crystal)
            .is_some_and(|other| !other.removed && matches!(other.kind, KindPublic::EndCrystal(_)));
        if !alive {
            mob.dragon.nearest_crystal = None;
        } else if me.tick_count % 10 == 0 {
            let max = mob.attributes.value(attribute::MAX_HEALTH) as f32;
            if mob.health < max {
                mob.health = mth::clamp_f32(mob.health + 1.0, 0.0, max);
            }
        }
    }
    if me.random.next_int_bounded(10) == 0 {
        let area = me.bounding_box().inflated(32.0);
        let mut best = f64::MAX;
        let mut nearest = None;
        ctx.for_each_other_in(area, &mut |other| {
            if other.removed || !matches!(other.kind, KindPublic::EndCrystal(_)) {
                return;
            }
            let distance = other.position.distance_to_sqr(me.position);
            if distance < best {
                best = distance;
                nearest = Some(other.uid);
            }
        });
        mob.dragon.nearest_crystal = nearest;
    }
}

/// 一个能挨翅膀 / 头的活物：玩家或者生物。
#[derive(Debug, Clone, Copy)]
struct Victim {
    uid: EntityUid,
    position: Vec3,
    team: Option<u32>,
    recently_hurt: bool,
    is_player: bool,
}

fn living_in(me: &Entity, ctx: &dyn EntityCtx, area: Aabb) -> Vec<Victim> {
    let view = ctx.blocks();
    let mut out = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed || other.uid == me.id {
            return;
        }
        let KindPublic::Mob(public) = &other.kind else {
            return;
        };
        out.push(Victim {
            is_player: false,
            uid: other.uid,
            position: other.position,
            team: view.entity_team(&public.uuid),
            recently_hurt: public.last_hurt_by_mob_timestamp >= public.tick_count - 2,
        });
    });
    view.for_each_player(&mut |player| {
        if !player.alive || player.spectator || player.creative {
            return;
        }
        let half = f64::from(player.width / 2.0);
        let bb = Aabb::new(
            player.position.x - half,
            player.position.y,
            player.position.z - half,
            player.position.x + half,
            player.position.y + f64::from(player.height),
            player.position.z + half,
        );
        if bb.intersects(area) {
            out.push(Victim {
                is_player: true,
                uid: player.uid,
                position: player.position,
                team: player.team,
                recently_hurt: player.combat.last_hurt_by_mob_timestamp
                    >= player.combat.tick_count - 2,
            });
        }
    });
    out
}

/// `DamageSources.mobAttack(dragon)`。
fn mob_attack(me: &Entity, mob: &Mob) -> DamageSource {
    let mut source = DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
    source.attacker = Some(me.id);
    source.direct = Some(me.id);
    source.attacker_uuid = Some(mob.uuid);
    source.attacker_type = Some(mob.mob_type.entity_type());
    source.position = Some(me.position);
    source
}

/// `doTeamsAllowDamage(target)`：龙没有队伍，或者两队不是同盟，或者同盟但允许友伤。
fn teams_allow(ctx: &dyn EntityCtx, mob: &Mob, target_team: Option<u32>) -> bool {
    let view = ctx.blocks();
    view.teams_allow_damage(view.entity_team(&mob.uuid), target_team)
}

/// 打一个活物：玩家走 `hurt_player`，生物走 `hurt_mob_now`；然后不管打没打中都跑
/// `EnchantmentHelper.doPostAttackEffects`（官方把 `hurtServer` 的返回值丢掉了），被打者的
/// 荆棘会反打龙。并行驱动这一刻碰不到被打者，伤害带着 [`PostAttack::Always`] 由落地的一方补跑。
///
/// Hit a living thing: players through `hurt_player`, mobs through `hurt_mob_now`; then
/// run `EnchantmentHelper.doPostAttackEffects` whether or not it landed (vanilla discards the
/// `hurtServer` result), so the victim's Thorns hits the dragon back. The parallel driver
/// cannot reach the victim now; the damage carries [`PostAttack::Always`] and whoever lands it
/// runs the effects.
fn strike(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, victim: &Victim, amount: f32) {
    let mut source = mob_attack(me, mob);
    source.post_attack = PostAttack::Always;
    if victim.is_player {
        let attacker = {
            let mut whole = me.clone();
            whole.kind = crate::entity::EntityKind::Mob(Box::new(mob.clone()));
            whole.split().public
        };
        ctx.hurt_player(victim.uid, source, amount, me, &attacker);
    } else {
        let _ = ctx.hurt_mob_now(victim.uid, source, amount, None, me);
    }
    let hit = if victim.is_player {
        post_attack::Victim::Player(victim.uid)
    } else {
        post_attack::Victim::Mob(victim.uid)
    };
    post_attack::after_held_hit(me, mob, ctx, hit, &source);
}

/// `aiStep` 里 `!wasHurtRecently()` 那一段：两翼（新位置）的 `knockBack`，头和颈
/// （还是上一刻的位置）的 `hurt`。
pub(super) fn wing_knockback(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    for wing in [WING1, WING2] {
        let area = mob
            .dragon
            .part_box(wing)
            .inflate(4.0, 2.0, 4.0)
            .moved(0.0, -2.0, 0.0);
        let victims = living_in(me, ctx, area);
        knock_back(me, mob, ctx, &victims);
    }
    for part in [HEAD, NECK] {
        let area = mob.dragon.part_box(part).inflated(1.0);
        let victims = living_in(me, ctx, area);
        for victim in &victims {
            if teams_allow(ctx, mob, victim.team) {
                strike(me, mob, ctx, victim, 10.0);
            }
        }
    }
}

/// `knockBack(level, entities)`：以身体的水平中心往外推，`d = max(dx² + dz², 0.1)`，
/// `push(dx/d·4, 0.2, dz/d·4)`；不坐着、对方 2 刻内没被生物打过、队伍允许时再打 5 点。
fn knock_back(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, victims: &[Victim]) {
    let body = mob.dragon.part_box(BODY);
    let center_x = (body.min_x + body.max_x) / 2.0;
    let center_z = (body.min_z + body.max_z) / 2.0;
    for victim in victims {
        let position = victim.position;
        let dx = position.x - center_x;
        let dz = position.z - center_z;
        let d = (dx * dx + dz * dz).max(0.1);
        let push = Vec3::new(dx / d * 4.0, 0.200_000_002_980_232_24, dz / d * 4.0);
        ctx.emit(
            Command::SonicBoomPush {
                target: victim.uid,
                player: victim.is_player,
                push,
            },
            me,
        );
        if !phases::is_sitting(mob.dragon.phase)
            && !victim.recently_hurt
            && teams_allow(ctx, mob, victim.team)
        {
            strike(me, mob, ctx, victim, 5.0);
        }
    }
}

/// `checkWalls(level, box)`：盒子里每一格（x、y、z 由外到内），空气和
/// `#dragon_transparent` 跳过；`mob_griefing` 关着或 `#dragon_immune` 的方块只算撞墙；
/// 其余 `removeBlock(pos, false)`（换成这一格的流体）。真换掉了方块时在盒子里随机一格
/// 发 2008 号世界事件。返回撞没撞墙。
///
/// `removed` 记着这一刻前面几个盒子已经换掉的格子（并行模式下读到的还是快照）。
///
/// `checkWalls(level, box)`; `removed` overlays the cells already replaced
/// this tick.
pub(super) fn check_walls(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    part: usize,
    removed: &mut Vec<(BlockPos, BlockState)>,
) -> bool {
    let bb = part_box(part, mob.dragon.parts[part].position);
    let (x0, y0, z0) = (
        mth::floor(bb.min_x),
        mth::floor(bb.min_y),
        mth::floor(bb.min_z),
    );
    let (x1, y1, z1) = (
        mth::floor(bb.max_x),
        mth::floor(bb.max_y),
        mth::floor(bb.max_z),
    );
    let griefing = ctx.blocks().block_game_rules().mob_griefing;
    let mut blocked = false;
    let mut broken = Vec::new();
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let pos = BlockPos::new(x, y, z);
                let state = removed
                    .iter()
                    .rev()
                    .find(|(at, _)| *at == pos)
                    .map_or_else(|| ctx.blocks().block_state(pos), |(_, state)| *state);
                if state.is_air() || state.is_tagged(block_tags::DRAGON_TRANSPARENT) {
                    continue;
                }
                if !griefing || state.is_tagged(block_tags::DRAGON_IMMUNE) {
                    blocked = true;
                    continue;
                }
                // `removeBlock(pos, false)`：`setBlock(pos, 流体的方块, 3)`，换成同一个状态
                // （水、岩浆本身）时返回假；世界外也是假。
                let replacement = state.fluid().legacy_block();
                if replacement != state && ctx.blocks().is_in_world_bounds(pos) {
                    removed.push((pos, replacement));
                    broken.push(pos);
                }
            }
        }
    }
    if broken.is_empty() {
        return blocked;
    }
    let event = BlockPos::new(
        x0 + me.random.next_int_bounded(x1 - x0 + 1),
        y0 + me.random.next_int_bounded(y1 - y0 + 1),
        z0 + me.random.next_int_bounded(z1 - z0 + 1),
    );
    ctx.emit(
        Command::DragonBreakBlocks {
            blocks: broken,
            event,
        },
        me,
    );
    blocked
}
