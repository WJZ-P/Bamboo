//! 唤魔者尖牙，官方 `EvokerFangs`（`Entity` 的子类）。
//!
//! 服务端一刻：`Entity.tick` 之后 `warmupDelayTicks--`；到 -8 时给碰撞盒
//! `inflate(0.2, 0, 0.2)` 里的活体打 6 点魔法伤害（跳过主人和盟友），然后发一次
//! 4 号实体事件，`lifeTicks--`，到 0 移除。尖牙不能受伤。
//!
//! Evoker fangs, vanilla `EvokerFangs` (an `Entity`). Server tick: after
//! `Entity.tick`, decrement `warmupDelayTicks`; at -8 deal 6 magic damage to the
//! living entities in the `inflate(0.2, 0, 0.2)` box (skipping the owner and its
//! allies), broadcast entity event 4, decrement `lifeTicks`, and discard at 0.
//! Fangs cannot be hurt.

use mc_bamboo_core::Vec3;

use super::mob::{DamageKind, DamageSource, PostAttack};
use super::post_attack::Victim;
use super::{Entity, EntityUid};
use crate::World;
use crate::entity::ctx::EntityCtx;

/// `EvokerFangs.ATTACK_DURATION`：尖牙的总寿命。
pub const ATTACK_DURATION: i32 = 20;
/// 构造时 `lifeTicks` 的初值（`ATTACK_DURATION` + 2）。
const LIFE_TICKS: i32 = 22;

/// 尖牙自己的状态。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EvokerFangs {
    /// 存档的永久无敌标志。
    /// Permanent invulnerability from entity data.
    pub invulnerable: bool,
    /// `warmupDelayTicks`。
    pub warmup_delay_ticks: i32,
    /// `sentSpikeEvent`：服务端是否已经触发过 4 号事件（永久标志，不复位）。
    pub sent_spike_event: bool,
    /// 这一刻刚触发的 4 号事件，由实体表取走广播后清零。
    pub(crate) pending_spike_event: bool,
    /// `lifeTicks`，构造时为 22。
    pub life_ticks: i32,
    /// `owner`：召唤它的唤魔者。
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
}

impl EvokerFangs {
    pub const fn new(
        warmup_delay_ticks: i32,
        owner: Option<EntityUid>,
        owner_uuid: Option<[u8; 16]>,
    ) -> Self {
        Self {
            invulnerable: false,
            warmup_delay_ticks,
            sent_spike_event: false,
            pending_spike_event: false,
            life_ticks: LIFE_TICKS,
            owner,
            owner_uuid,
        }
    }
}

/// 生成一颗尖牙：`new EvokerFangs(level, x, y, z, yRot, warmupDelay, owner)`。
pub(crate) fn spawn(
    world: &mut World<'_>,
    position: Vec3,
    y_rot: f32,
    delay: i32,
    owner: EntityUid,
    owner_uuid: [u8; 16],
) {
    let mut entity = world.prepare_entity(Entity::new(
        super::EntityKind::EvokerFangs(Box::new(EvokerFangs::new(
            delay,
            Some(owner),
            Some(owner_uuid),
        ))),
        position,
    ));
    entity.y_rot = y_rot * 57.295_776;
    world.add_prepared_entity(entity);
}

/// `EvokerFangs.tick` 的服务端分支。
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    me.tick_base_fire(false);
    let mut hit = false;
    let mut remove = false;
    let (owner, owner_uuid) = {
        let super::EntityKind::EvokerFangs(fangs) = &mut me.kind else {
            return;
        };
        fangs.warmup_delay_ticks -= 1;
        if fangs.warmup_delay_ticks < 0 {
            if fangs.warmup_delay_ticks == -8 {
                hit = true;
            }
            if !fangs.sent_spike_event {
                fangs.sent_spike_event = true;
                fangs.pending_spike_event = true;
            }
            fangs.life_ticks -= 1;
            if fangs.life_ticks < 0 {
                remove = true;
            }
        }
        (fangs.owner, fangs.owner_uuid)
    };
    if hit {
        damage_nearby(me, ctx, owner, owner_uuid);
    }
    if remove {
        me.removed = true;
    }
}

/// `EvokerFangs.dealDamageTo`：bbox.inflate(0.2, 0, 0.2) 里活体、非主人、非盟友打 6 点。
fn damage_nearby(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    owner: Option<EntityUid>,
    owner_uuid: Option<[u8; 16]>,
) {
    let area = me.bounding_box().inflate(0.2, 0.0, 0.2);
    let owner_is_evoker = owner.and_then(|uid| ctx.other(uid)).is_some_and(|other| {
        matches!(
            &other.kind,
            super::KindPublic::Mob(public) if public.mob_type == super::mob::MobType::Evoker
        )
    });
    let mut targets = Vec::new();
    ctx.for_each_other_in(area, &mut |other| {
        if other.removed || other.uid == me.id || owner == Some(other.uid) {
            return;
        }
        let super::KindPublic::Mob(public) = &other.kind else {
            return;
        };
        // `Evoker.considersEntityAsAlly`：`#illager_friends` 和自己召唤的恼鬼都是盟友，不受尖牙伤。
        // `Evoker.considersEntityAsAlly`: `#illager_friends` and its vexes are allies, exempt from fangs.
        if owner_is_evoker
            && matches!(
                public.mob_type,
                super::mob::MobType::Evoker
                    | super::mob::MobType::Illusioner
                    | super::mob::MobType::Pillager
                    | super::mob::MobType::Vindicator
                    | super::mob::MobType::Vex
            )
        {
            return;
        }
        if public.is_alive() {
            targets.push(other.uid);
        }
    });
    let source = fangs_source(me, owner, owner_uuid);
    // 改坏确认 `evoker_fangs_damage`：伤害从 6 点改成 3 点，血量必须报不一致。
    // Break check `evoker_fangs_damage`: deal 3 instead of 6, health must diverge.
    let amount = if super::mob::spellcaster::oracle_tamper()
        == super::mob::spellcaster::Tamper::FangsDamage
    {
        3.0
    } else {
        6.0
    };
    for target in targets {
        let hurt = ctx.hurt_mob_now(target, source, amount, None, me);
        after_hit(me, ctx, Victim::Mob(target), &source, hurt);
    }
    // 玩家目标：`dealDamageTo` 用 `hurt`（magic / indirectMagic）。
    let mut players = Vec::new();
    ctx.blocks().for_each_player(&mut |player| {
        if player.alive
            && !player.creative
            && !player.spectator
            && player_box(player).intersects(area)
        {
            players.push(player.uid);
        }
    });
    for player in players {
        let attacker = me.clone().split().public;
        let hurt = ctx.hurt_player(player, source, amount, me, &attacker);
        after_hit(me, ctx, Victim::Player(player), &source, Some(hurt));
    }
}

/// `dealDamageTo` 有主人时 `hurtServer` 返回真就 `doPostAttackEffects`：被打者的荆棘反打召唤者。
/// 精确驱动当场跑；并行驱动这一刻没有世界，伤害命令带着 [`PostAttack::OnHurt`]，落地时补跑
/// （`hurt` 是 `None` 表示还没落地）。
///
/// With an owner, `dealDamageTo` runs `doPostAttackEffects` when `hurtServer` returns true:
/// the victim's Thorns hits the caster. The precise driver runs it now; the parallel driver
/// has no world here, so the damage command carries [`PostAttack::OnHurt`] and the commit
/// runs it (`hurt` is `None` while the hit has not landed).
fn after_hit(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    victim: Victim,
    source: &DamageSource,
    hurt: Option<bool>,
) {
    if !source.post_attack.runs(hurt == Some(true)) {
        return;
    }
    ctx.with_world(&mut |world| {
        super::post_attack::after_world_hit(world, Some(&mut *me), victim, source);
    });
}

fn fangs_source(
    me: &Entity,
    owner: Option<EntityUid>,
    owner_uuid: Option<[u8; 16]>,
) -> DamageSource {
    // `EvokerFangs.dealDamageTo`：有主人是 `indirectMagic(owner, this)`，否则 `magic`。
    let kind = if owner.is_some() || owner_uuid.is_some() {
        DamageKind::IndirectMagic
    } else {
        DamageKind::Magic
    };
    let mut source = DamageSource::environment(kind);
    source.direct = Some(me.id);
    source.position = Some(me.position);
    if let Some(owner) = owner {
        source.attacker = Some(owner);
        // 主人在时才是 `hurtServer(indirectMagic)` 加命中后效果；没有主人是 `hurt(magic)`。
        // Only with an owner is it `hurtServer(indirectMagic)` plus post-attack effects;
        // without one it is `hurt(magic)`.
        source.post_attack = PostAttack::OnHurt;
    }
    if let Some(uuid) = owner_uuid {
        source.attacker_uuid = Some(uuid);
    }
    source
}

fn player_box(player: &super::ctx::PlayerView) -> super::Aabb {
    super::arrow::player_box(player)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn life_ticks_starts_at_twenty_two() {
        let fangs = EvokerFangs::new(0, None, None);
        assert_eq!(fangs.life_ticks, 22);
        assert_eq!(ATTACK_DURATION, 20);
    }
}
