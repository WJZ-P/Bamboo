//! 玩家受伤的落地：状态、出站包、击退、每刻倒计时、饥饿与回血。
//!
//! 官方 `Player.hurtServer` → `LivingEntity.hurtServer` → `Player.actuallyHurt`
//! 的一次调用。伤害计算是 [`mc_bamboo_blocks::entity::mob::damage`] 里的纯函数，
//! 这里只负责取全局难度、把改动写进 `Player`、发包和推人。
//! 血量归零时接 [`crate::player_death::die`]。
//!
//! Applies one player hurt: state, packets, knockback and the per-tick
//! food / regeneration countdowns. Health reaching zero runs the death flow.

use mc_bamboo_blocks::entity::{JavaRandom, mob::DamageSource};
use mc_bamboo_blocks::level::{AcceptedHit, PendingGameEvent, PlayerHit, PlayerHurtNow};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::sounds;
use mc_bamboo_protocol::{
    frame::packet_body,
    item::ItemStack,
    packet::play::{
        DamageEvent, HurtAnimation, PlayerCombatEnter, SetEntityMotion, SetHealth, Sound,
    },
};

use std::collections::BTreeMap;

use mc_bamboo_blocks::{LevelRandom, PlayerDeathDrops, entity::Entities};

use crate::{
    gamerules::GameRuleSet, inbound::PlayerId, links::Links, player::Player, region::Region,
};

/// 官方 `ServerPlayer.doTick` 里 `set_health` 的上次值和三个判据。
/// 血量、饥饿或饱和度是否为 0 变了，才补发一包。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HealthSync {
    pub health: f32,
    pub food: i32,
    pub saturation_zero: bool,
}

impl HealthSync {
    pub fn of(player: &Player) -> Self {
        Self {
            health: player.health.health,
            food: player.health.food.food_level,
            saturation_zero: player.health.food.saturation == 0.0,
        }
    }

    pub const INITIAL: Self = Self {
        health: -1.0e8,
        food: -99_999_999,
        saturation_zero: true,
    };

    /// 只把食物和饱和那两项重设成现在的值，血量那一项照旧。玩家攻击自己不改血量
    /// （饥饿走 pending，tick 末尾才 flush），但荆棘这类反伤会在攻击里就改掉血量，
    /// 那一下必须留给玩家阶段照官方 `doTick` 补 `set_health`。
    ///
    /// Rebase only the food and saturation parts, keeping the health one. A player's own
    /// attack does not change its health (the exhaustion is pending until the end of the
    /// tick), but Thorns-like retaliation does, and that has to reach the player phase so
    /// vanilla's `doTick` still sends `set_health`.
    pub(crate) fn rebase_food(self, player: &Player) -> Self {
        Self {
            health: self.health,
            ..Self::of(player)
        }
    }
}

/// `ServerPlayer.tick` / `doTick`：实体 tick 数递增、和平回血、三个倒计时的推进、
/// `FoodData.tick` 的回血 / 饥饿伤害，最后按需补 `set_health`。
/// 官方顺序是 `Player.aiStep`（tickRegeneration）→ `Player.tick` →
/// `ServerPlayer.doTick`（FoodData.tick）→ `set_health`；这些都在同一刻的
/// 玩家阶段里，包只在最后按快照发一次。
///
/// Per-tick player health: entity ticks, peaceful regeneration, hurt
/// countdowns, `FoodData.tick`, then one `set_health` if the snapshot moved.
pub(crate) fn tick(region: &mut Region) {
    let difficulty = region.global.difficulty as i32;
    let natural_regen = region
        .global
        .rules
        .bool(mc_bamboo_data::gamerules::NATURAL_HEALTH_REGENERATION);
    let mut pending = Vec::new();
    let mut starve = Vec::new();
    for (id, player) in &mut region.players {
        player.entity_ticks = player.entity_ticks.wrapping_add(1);
        // 官方 `ServerPlayer.tick` 在死亡后仍递减 damageCooldownTime，
        // `LivingEntity.baseTick` 也递减 hurtTime；只有 `isAlive()` 为真才
        // 跑 `tickRegeneration` / `FoodData.tick`。
        player.warden_spawn_tracker.tick();
        player.health.tick_cooldowns();
        // 等出生点区块就绪时不跑玩家 tick、回血和饥饿。
        // No player tick, regeneration or food while spawn chunks are pending.
        if player.spawn_pending.is_some() {
            continue;
        }
        if !player.dead {
            let max_health = crate::player_effects::max_health(player);
            if difficulty == 0 && natural_regen {
                let _ = player.health.tick_peaceful(player.entity_ticks, max_health);
            }
            if player.health.death_time > 0 && player.health.death_time < 20 {
                // `LivingEntity.baseTick` 每刻推一次死亡动画，20 刻后才 discard。
                player.health.death_time += 1;
            }
            let food_tick = player
                .health
                .tick_food(difficulty, natural_regen, max_health);
            match food_tick {
                crate::player_health::FoodTick::Heal(amount) => {
                    player.health.heal(amount, max_health)
                }
                crate::player_health::FoodTick::Starve => starve.push(*id),
                crate::player_health::FoodTick::Idle => {}
            }
        }
        let now = HealthSync::of(player);
        if now != player.health_sync {
            player.health_sync = now;
            pending.push((
                *id,
                SetHealth {
                    health: now.health,
                    food: now.food,
                    saturation: player.health.food.saturation,
                },
            ));
        }
    }
    for (id, packet) in pending {
        region.links.send(id, &packet);
    }
    // 饥饿伤害是一次真正的 `hurtServer(starve, 1.0)`，走完整受伤链路。
    // `LivingEntity.baseTick` 的击杀归属过期 + `CombatTracker.recheckStatus`。
    crate::player_death::tick_combat(region);
    // 死了的玩家 `tickDeath` 到第 20 刻 `remove(KILLED)`：编织 / 盘旋 / 渗浆。
    // A dead player's `tickDeath` removes it as KILLED at tick 20: weaving, wind charged,
    // oozing.
    crate::player_trial_effects::tick_dead(region);
    for id in starve {
        hurt_player(
            region,
            id,
            mc_bamboo_blocks::entity::mob::DamageSource::environment(
                mc_bamboo_blocks::entity::mob::DamageKind::Starve,
            )
            .with_non_player_cause(true),
            1.0,
            &mut None,
        );
    }
}

/// 受伤链路要用到的那一部分区域状态：玩家表、连接、音效种子、实体表（读攻击者名字）
/// 和规则。精确驱动的实体循环里整个 `Region` 已经拆给了方块世界，生物打玩家时
/// 从 `RegionLevel` 拼出同一组借用，和区域入口走同一份代码。
///
/// The slice of region state the hurt path needs, so a mob's hit can run it from
/// inside the entity loop where the region is already split up.
pub(crate) struct HurtParts<'a> {
    /// 玩家所在的维度（死亡地点 `LastDeathLocation` 带它）。
    ///
    /// The players' dimension (the `LastDeathLocation` carries it).
    pub dim: mc_bamboo_core::DimId,
    pub players: &'a mut BTreeMap<PlayerId, Player>,
    pub links: &'a mut Links,
    pub sound_seeds: &'a LevelRandom,
    /// `Level.random`：盔甲和盾牌受击时耐久附魔、盾牌的格挡音 / 破盾音音高从这里取数。
    ///
    /// `Level.random`: armour and shield durability enchantments and the shield's block /
    /// disable sound pitches draw from it.
    pub level_random: &'a LevelRandom,
    pub entities: &'a mut Entities,
    pub difficulty: i32,
    pub rules: &'a GameRuleSet,
    /// 队伍规则：友军伤害和死亡消息可见性。
    ///
    /// Team rules: friendly fire and death message visibility.
    pub scoreboard: &'a crate::scoreboard::Scoreboard,
    /// 正在 tick、不在实体表里的攻击者（精确驱动里打人的生物）。
    pub attacker: Option<&'a mc_bamboo_blocks::entity::EntityPublic>,
    /// 活着的玩家这次不当场补 `set_health`，留给同一刻随后的玩家阶段
    /// （官方 `ServerPlayer.doTick`）。生物打人时为真：效果包（例如尸壳给的饥饿）
    /// 必须排在 `set_health` 前面。
    pub defer_health: bool,
    /// 等主控通知邻岛的死亡事件。 / Death notices for neighboring islands.
    pub neutral_deaths: &'a mut Vec<mc_bamboo_blocks::entity::mob::neutral::PlayerDeath>,
    /// 借用被拆开时把这一刻的触发器事件攒到 `Region::pending_triggers`。
    /// 精确驱动的实体循环没有这个借用，事件在落地阶段按效果补发。
    ///
    /// When the region is split, this borrows the queued advancement events.
    pub pending_triggers: Option<&'a mut Vec<crate::advancement_triggers::PendingEvent>>,
    /// 这一下被盾牌挡下、要交还给攻击者 `blockedByItem` 的事实（劫掠兽）。
    /// 格挡判定写入，由结算结果带回给攻击者。
    ///
    /// What the attacker's `blockedByItem` (a ravager) needs when the shield stopped
    /// this blow, carried back to the attacker in the settlement result.
    pub item_blocked: Option<mc_bamboo_blocks::ItemBlocked>,
    /// 寄生效果这一下要生的蠹虫：受伤链路写，调用方在死亡掉落之后拿走落地
    /// （[`crate::player_trial_effects::spawn_silverfish`]）。
    ///
    /// The silverfish the infested effect spawns for this blow: written by the hurt path,
    /// taken and landed by the caller after the death drops
    /// ([`crate::player_trial_effects::spawn_silverfish`]).
    pub infested: Vec<mc_bamboo_blocks::entity::mob::trial_effects::SilverfishSpawn>,
    /// 本岛是否有监听者或观测器；为假时不分配也不填 [`Self::game_events`]。
    ///
    /// Whether any game-event listener or observer is active; avoids allocations and
    /// lookups on the hot hurt path when nothing listens.
    pub has_game_event_observers: bool,
    /// 受伤、死亡或盾牌停用期间攒下的游戏事件，借用交还世界后按顺序投递。
    ///
    /// Game events queued during hurt, death, or shield stop, delivered in order once
    /// the world borrow returns.
    pub game_events: Vec<PendingGameEvent>,
}

impl HurtParts<'_> {
    /// 仅在有监听者时压入一条游戏事件。
    ///
    /// Buffer one game event only when a listener or observer is active.
    #[inline]
    pub(crate) fn emit_game_event(
        &mut self,
        event: mc_bamboo_blocks::game_event::GameEvent,
        position: Vec3,
        context: mc_bamboo_blocks::game_event::dispatch::EventContext,
    ) {
        if self.has_game_event_observers {
            self.game_events.push(PendingGameEvent {
                event,
                position,
                context,
            });
        }
    }

    /// 构造玩家作源的 `EventContext`（`GameEvent.Context.of(player)`）。
    ///
    /// Build `GameEvent.Context.of(player)` from the player table.
    pub(crate) fn player_event_context(
        &self,
        id: PlayerId,
    ) -> mc_bamboo_blocks::game_event::dispatch::EventContext {
        let Some(player) = self.players.get(&id) else {
            return mc_bamboo_blocks::game_event::dispatch::EventContext {
                source_player: Some(id.0),
                source_entity: Some(id.0),
                ..Default::default()
            };
        };
        mc_bamboo_blocks::game_event::dispatch::EventContext {
            sneaking: player.sync.is_crouching(),
            spectator: player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator,
            source_player: Some(id.0),
            source_entity: Some(id.0),
            ..Default::default()
        }
    }
}

impl Region {
    /// 拆出受伤链路用的借用。
    pub(crate) fn hurt_parts(&mut self) -> HurtParts<'_> {
        let has_game_event_observers = self.has_game_event_observers();
        HurtParts {
            dim: self.dim,
            players: &mut self.players,
            links: &mut self.links,
            sound_seeds: &self.sound_seed_generator,
            level_random: &self.random,
            entities: &mut self.entities,
            difficulty: self.global.difficulty as i32,
            rules: &self.global.rules,
            scoreboard: &self.global.scoreboard,
            attacker: None,
            defer_health: false,
            neutral_deaths: &mut self.neutral_deaths,
            pending_triggers: Some(&mut self.pending_triggers),
            item_blocked: None,
            infested: Vec::new(),
            has_game_event_observers,
            game_events: Vec::new(),
        }
    }
}

/// 打一名玩家。返回是否真的受伤（官方 `hurtServer` 的布尔）。
///
/// `source.position` 是 `getSourcePosition()`：击退方向和受伤动画的偏角都用它。
/// `random` 是这名玩家的实体随机源，击退方向退化成 0 时官方从它取数。
/// 打死时的掉落在死亡流程的包发完之后生成：生成本身不发包，只取世界随机数，
/// 死亡流程里没有别的世界随机数，所以和官方「先掉落再发后面的包」等价。
pub(crate) fn hurt_player(
    region: &mut Region,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    random: &mut Option<JavaRandom>,
) -> bool {
    hurt_player_with_health_sync(region, id, source, amount, random, false)
}

pub(crate) fn hurt_player_with_health_sync(
    region: &mut Region,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    random: &mut Option<JavaRandom>,
    defer_health: bool,
) -> bool {
    hurt_in_region(region, id, source, amount, |parts, accepted| {
        parts.defer_health |= defer_health;
        settle_hit(parts, id, source, amount, accepted, random)
    })
}

/// 并行驱动在效果落地时结算生物的攻击。
/// Resolve a mob attack when the parallel driver lands its effects.
pub(crate) fn land_mob_hit(
    region: &mut Region,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
) -> bool {
    hurt_in_region(region, id, source, amount, |parts, accepted| {
        settle_mob_hit(parts, id, source, amount, accepted)
    })
}

fn hurt_in_region(
    region: &mut Region,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    mut settle: impl FnMut(&mut HurtParts<'_>, AcceptedHit) -> PlayerHurtNow,
) -> bool {
    let mut parts = region.hurt_parts();
    let outcome = match start_hit(&mut parts, id, source, amount, &mut settle) {
        PlayerHit::Resolved(outcome) => outcome,
        PlayerHit::Wake {
            bed,
            accepted,
            game_events,
            ..
        } => {
            // 离床要把借用还给区域：旧借用里攒下的蠹虫和事件搬进新借用，事件排在
            // 续算产生的事件前面。
            // Leaving the bed needs the region back: the silverfish and events queued in
            // the old borrow move into the new one, the events ahead of those the
            // resumed hit adds.
            let infested = std::mem::take(&mut parts.infested);
            crate::sleep::finish_wake(region, id, bed);
            crate::sleep::update_sleeping_player_list(region);
            parts = region.hurt_parts();
            parts.game_events = game_events;
            parts.infested = infested;
            settle(&mut parts, accepted).after_bed_exit()
        }
    };
    let infested = std::mem::take(&mut parts.infested);
    if !outcome.game_events.is_empty() || outcome.death_drops.is_some() {
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            for pending in outcome.game_events {
                world.game_event(pending.event, pending.position, pending.context);
            }
            if let Some(mut drops) = outcome.death_drops {
                if drops.experience > 0 && world.level().player_catalyst_experience(id.0).is_none()
                {
                    drops.experience = 0;
                }
                world.spawn_player_death_drops(&drops);
            }
            world.into_effects()
        };
        crate::interaction::send_effects(region, Some(id), &effects);
    }
    crate::player_trial_effects::spawn_silverfish(region, &infested);
    outcome.hurt
}

/// 生物打玩家（`Mob.doHurtTarget` 里的 `hurtServer`）：玩家自己的实体随机源
/// （击退方向退化时取数）按值拷出、打中后写回。精确驱动的钩子和效果阶段都走这里。
pub(crate) fn hurt_player_by_mob(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
) -> PlayerHit {
    start_hit(parts, id, source, amount, |parts, accepted| {
        settle_mob_hit(parts, id, source, amount, accepted)
    })
}

/// 生物命中通过判定后，以玩家自己的随机源结算。
/// Settle an accepted mob hit using the player's random source.
pub(crate) fn settle_mob_hit(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    accepted: AcceptedHit,
) -> PlayerHurtNow {
    let mut random = parts.players.get(&id).map(|player| player.random);
    let defer = std::mem::replace(&mut parts.defer_health, true);
    let outcome = settle_hit(parts, id, source, amount, accepted, &mut random);
    parts.defer_health = defer;
    // 举盾完全挡下时 `hurtServer` 返回假，但不死图腾这类效果也可能取过数，副本总要写回。
    // A fully blocked hit returns false, yet the copy may have been drawn from, so it is
    // always written back.
    if let (Some(state), Some(player)) = (random, parts.players.get_mut(&id)) {
        player.random = state;
    }
    if outcome.hurt && source.arrow_punch > 0 {
        apply_arrow_push(parts, id, &source);
    }
    outcome
}

/// 玩家的击退抗性：直接从属性表读 `Attributes.KNOCKBACK_RESISTANCE`。
///
/// The player's knockback resistance from `Attributes.KNOCKBACK_RESISTANCE`.
pub(crate) fn knockback_resistance(player: &Player) -> f64 {
    player
        .attributes
        .value(mc_bamboo_data::registries::attribute::KNOCKBACK_RESISTANCE)
}

/// 山羊冲撞的 `LivingEntity.knockback(strength, dx, dz)`：不管这一下打没打中都推，
/// 方向和力道由山羊给；推完把速度发给看得见的人和自己。返回这一下发出去的速度，
/// 没推（力道归零）时是 `None`。
///
/// A goat ram's `LivingEntity.knockback(strength, dx, dz)`, applied whether or not the
/// hit landed, with the goat's direction and strength; the new velocity goes to the
/// trackers and the player. Returns the velocity sent, or `None` when nothing was pushed.
pub(crate) fn knock_back_player(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    strength: f64,
    (mut dx, mut dz): (f64, f64),
) -> Option<Vec3> {
    let movement = {
        let player = parts.players.get_mut(&id)?;
        let strength = strength * (1.0 - knockback_resistance(player));
        if strength <= 0.0 {
            return None;
        }
        while dx * dx + dz * dz < f64::from(1.0e-5_f32) {
            dx = (player.random.next_double() - player.random.next_double()) * 0.01;
            dz = (player.random.next_double() - player.random.next_double()) * 0.01;
        }
        let length = (dx * dx + dz * dz).sqrt();
        let delta = player.motion.delta;
        let dy = if player.on_ground {
            0.4_f64.min(delta.y / 2.0 + strength)
        } else {
            delta.y
        };
        player.motion.delta = Vec3::new(
            delta.x / 2.0 - dx / length * strength,
            dy,
            delta.z / 2.0 - dz / length * strength,
        );
        player.motion.delta
    };
    let packet = crate::links::encode_frames(&SetEntityMotion {
        entity_id: id.0,
        movement,
    });
    send_to_tracking_and_self(parts, id, &packet);
    Some(movement)
}

/// `Entity.push(dx, dy, dz)` 给玩家：音波命中这类「直接加冲量」的击退。
/// 不按 `knockback` 公式，直接把向量加到速度上，再广播运动包。返回加完的速度。
///
/// `Entity.push(dx, dy, dz)` for a player: an impulse knockback such as a landed
/// sonic boom. It adds the vector to the velocity directly and broadcasts motion.
pub(crate) fn push_player(parts: &mut HurtParts<'_>, id: PlayerId, push: Vec3) -> Option<Vec3> {
    let movement = {
        let player = parts.players.get_mut(&id)?;
        player.motion.delta = player.motion.delta.add(push);
        player.motion.delta
    };
    let packet = crate::links::encode_frames(&SetEntityMotion {
        entity_id: id.0,
        movement,
    });
    send_to_tracking_and_self(parts, id, &packet);
    Some(movement)
}

fn apply_arrow_push(parts: &mut HurtParts<'_>, id: PlayerId, source: &DamageSource) {
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let resistance = knockback_resistance(player);
    if let Some(push) = source.arrow_push(resistance) {
        player.motion.delta = player.motion.delta.add(push);
        let packet = crate::links::encode_frames(&SetEntityMotion {
            entity_id: id.0,
            movement: player.motion.delta,
        });
        send_to_tracking_and_self(parts, id, &packet);
    }
}

/// `Player.isInvulnerableTo` 里能在这里判的部分：先是 `LivingEntity.isInvulnerableTo` 的
/// `EnchantmentHelper.isImmuneToDamage`（冰霜行者踩岩浆块），再按伤害标签依次看
/// `drowning_damage`、`fall_damage`（滴水石也在 `#is_fall` 里）、`fire_damage`、
/// `freeze_damage` 四条规则：命中哪个标签就由那条规则定，后面的不再看。
///
/// The part of `Player.isInvulnerableTo` decided here: first `LivingEntity.isInvulnerableTo`'s
/// `EnchantmentHelper.isImmuneToDamage` (frost walker on magma blocks), then, by damage tag in
/// turn, the `drowning_damage`, `fall_damage` (stalagmites are `#is_fall` too), `fire_damage`
/// and `freeze_damage` rules: the first matching tag's rule decides.
fn invulnerable_to(parts: &HurtParts<'_>, id: PlayerId, source: &DamageSource) -> bool {
    use mc_bamboo_blocks::entity::mob::damage;
    use mc_bamboo_data::gamerules;
    let kind = source.kind;
    if let Some(player) = parts.players.get(&id) {
        let empty = mc_bamboo_protocol::item::ItemStack::empty();
        let equipment = player.equipment_stacks(&empty);
        if damage::immune_to_damage(
            crate::entity_sync::EQUIPMENT_SLOTS
                .into_iter()
                .zip(equipment),
            kind,
        ) {
            return true;
        }
    }
    let rule = if kind.in_tag("minecraft:is_drowning") {
        gamerules::DROWNING_DAMAGE
    } else if kind.is_fall() {
        gamerules::FALL_DAMAGE
    } else if kind.is_fire() {
        gamerules::FIRE_DAMAGE
    } else if kind.in_tag("minecraft:is_freezing") {
        gamerules::FREEZE_DAMAGE
    } else {
        return false;
    };
    !parts.rules.bool(rule)
}

/// 判定命中，沉睡的玩家先交给世界处理离床。
/// Accept the hit and let the world handle a sleeping player's bed exit.
pub(crate) fn start_hit(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    settle: impl FnOnce(&mut HurtParts<'_>, AcceptedHit) -> PlayerHurtNow,
) -> PlayerHit {
    // 火矢先点燃，再伤害；拒绝伤害时只恢复火焰刻数，不恢复冰冻。
    // Flaming arrows ignite before damage; rejection restores only the fire timer, not freezing.
    let previous_fire = if source.arrow_ignite_ticks > 0 {
        parts.players.get_mut(&id).map(|player| {
            let previous = player.environment.remaining_fire_ticks;
            crate::player_environment::ignite_player(player, source.arrow_ignite_ticks);
            previous
        })
    } else {
        None
    };
    let Some((dealt, bed)) = accept_hit(parts, id, source, amount) else {
        restore_fire(parts, id, previous_fire);
        return PlayerHit::Resolved(PlayerHurtNow::default());
    };
    let accepted = AcceptedHit {
        dealt,
        previous_fire,
    };
    match bed {
        // 受伤借用要为离床重建：已经攒下的事件跟着 `Wake` 走，不随旧借用丢掉。
        // The hurt borrow is rebuilt for the bed exit: queued events travel with `Wake`
        // instead of dying with the old borrow.
        Some((bed, yaw)) => PlayerHit::Wake {
            bed,
            yaw,
            accepted,
            game_events: std::mem::take(&mut parts.game_events),
        },
        None => PlayerHit::Resolved(settle(parts, accepted)),
    }
}

fn restore_fire(parts: &mut HurtParts<'_>, id: PlayerId, previous_fire: Option<i32>) {
    if let Some(previous) = previous_fire
        && let Some(player) = parts.players.get_mut(&id)
    {
        crate::player_environment::set_player_fire_ticks(player, previous);
    }
}

fn accept_hit(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
) -> Option<(f32, Option<(mc_bamboo_core::BlockPos, f32)>)> {
    if invulnerable_to(parts, id, &source) {
        return None;
    }
    let difficulty = parts.difficulty;
    let player = parts.players.get_mut(&id)?;
    // 创造 / 旁观模式的能力无敌（官方 `Player.hurtServer` 的第二道判据）。
    // 这一期把创造模式按 `Abilities.invulnerable` 处理；旁观者直接不受伤。
    if player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator {
        return None;
    }
    if player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative
        && !source.kind.bypasses_invulnerability()
    {
        return None;
    }
    // 官方 `ServerPlayer.hurtServer`：伤害来源的实体（箭的话是射手）是玩家，而且
    // `canHarmPlayer` 为假时不受伤。`canHarmPlayer` 要 PVP 开着，并且
    // `doTeamsAllowDamage` 放行；来源是自己时也照样判（同队不许友军伤害时，
    // 自己的箭伤不到自己）。
    //
    // Official `ServerPlayer.hurtServer`: no damage when the source entity (the owner
    // for an arrow) is a player and `canHarmPlayer` is false. `canHarmPlayer` needs PVP
    // on and `doTeamsAllowDamage` to agree; a player is checked against itself too (in
    // a team without friendly fire, its own arrow cannot hurt it).
    let victim_name = player.name.clone();
    let harmless = source
        .attacker
        .and_then(|uid| parts.players.get(&PlayerId(uid)))
        .is_some_and(|attacker| {
            !parts.rules.bool(mc_bamboo_data::gamerules::PVP)
                || !parts
                    .scoreboard
                    .holders_allow_damage(&victim_name, &attacker.name)
        });
    if harmless {
        return None;
    }
    let player = parts.players.get_mut(&id)?;
    // 官方 `Player.hurtServer` 在这两道判据之后、结算伤害之前无条件
    // `removeEntitiesOnShoulder()`：受伤立刻把肩上的鹦鹉放回世界。
    // Vanilla `Player.hurtServer` calls `removeEntitiesOnShoulder()` here,
    // before resolving damage: being hurt drops shoulder parrots at once.
    crate::player_shoulder::remove_on_hurt(player, parts.entities);
    // `LivingEntity.hurtServer`：`#is_fire` 的伤害被抗火效果完全挡下。
    // `LivingEntity.hurtServer`: fire resistance blocks all `#is_fire` damage.
    if source.kind.is_fire()
        && player
            .effects
            .has(mc_bamboo_data::registries::mob_effect::FIRE_RESISTANCE)
    {
        return None;
    }
    let dealt = dealt_amount(player, &source, difficulty, amount)?;
    let bed = if player.sleep.is_some() {
        crate::sleep::begin_wake(player, parts.links, true).map(|pos| (pos, player.yaw))
    } else {
        None
    };
    Some((dealt, bed))
}

/// 结算已通过判定的命中。 / Settle a previously accepted hit.
pub(crate) fn settle_hit(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    accepted: AcceptedHit,
    random: &mut Option<JavaRandom>,
) -> PlayerHurtNow {
    let (hurt, death_drops) = hurt_player_damage(parts, id, source, amount, accepted.dealt, random);
    if !hurt {
        restore_fire(parts, id, accepted.previous_fire);
    }
    PlayerHurtNow {
        hurt,
        death_drops,
        blocked: parts.item_blocked.take(),
        game_events: std::mem::take(&mut parts.game_events),
    }
}

fn hurt_player_damage(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    amount: f32,
    dealt: f32,
    random: &mut Option<JavaRandom>,
) -> (bool, Option<PlayerDeathDrops>) {
    let difficulty = parts.difficulty;
    let blocking = crate::player_shield::apply_item_blocking(parts, id, &source, dealt);
    parts.item_blocked = blocking.attacker;
    // `hurtHelmet` / `hurtArmor` 扣装备耐久，坏掉的那件不再算进下面的护甲和保护附魔。
    // 量都是格挡之后的。
    // `hurtHelmet` / `hurtArmor` spend equipment durability; a broken piece no longer counts
    // towards the armour and protection below. Both take the amount after blocking.
    let helmet = crate::player_armor::hurt_equipment(parts, id, &source, amount, blocking.blocked);
    let Some(player) = parts.players.get_mut(&id) else {
        return (false, None);
    };
    let position = player.position();
    let max_health = crate::player_effects::max_health(player);
    let armor = {
        let empty = mc_bamboo_protocol::item::ItemStack::empty();
        let equipment = player.equipment_stacks(&empty);
        let mut armor = mc_bamboo_blocks::entity::mob::damage::ArmorValues {
            protection: mc_bamboo_blocks::entity::mob::damage::damage_protection(
                crate::entity_sync::EQUIPMENT_SLOTS
                    .into_iter()
                    .zip(equipment),
                source.kind,
            ),
            ..Default::default()
        };
        // 官方 `LivingEntity.getDamageAfterArmorAbsorb`：`getArmorValue()` 取
        // `Mth.floor(getAttributeValue(ARMOR))`，韧性取 `(float) getAttributeValue(ARMOR_TOUGHNESS)`。
        // 保护附魔等级和抗性提升效果仍从装备附魔与效果表读。
        //
        // Vanilla `getDamageAfterArmorAbsorb`: armor is `floor(ARMOR)`, toughness
        // is `(float) ARMOR_TOUGHNESS`; protection and resistance come from
        // enchantments and effects.
        armor.armor = mc_bamboo_core::mth::floor(
            player
                .attributes
                .value(mc_bamboo_data::registries::attribute::ARMOR),
        ) as f32;
        armor.toughness = player
            .attributes
            .value(mc_bamboo_data::registries::attribute::ARMOR_TOUGHNESS)
            as f32;
        armor.resistance = player
            .effects
            .amplifier(mc_bamboo_data::registries::mob_effect::RESISTANCE);
        armor
    };
    // `LivingEntity.hurtServer` 的 `DAMAGES_HELMET`：扣头盔之前头上有任何东西就乘 0.75。
    // `DAMAGES_HELMET` in `LivingEntity.hurtServer`: anything on the head before the helmet
    // is spent scales the hit by 0.75.
    let (outcome, hurt_yaw, sync, saturation) = {
        let outcome = player.health.hurt_blocked(
            amount,
            source,
            difficulty,
            armor,
            position,
            max_health,
            helmet,
            blocking.blocked,
        );
        let Some(outcome) = outcome else {
            return (false, None);
        };
        // `resolveMobResponsibleForDamage` 和 `lastDamageSource`：狼保护主人时读。
        // `resolveMobResponsibleForDamage` and `lastDamageSource`, read by wolves.
        let now = player.entity_ticks;
        player.combat_memory.record_hurt(&source, now);
        // `set_entity_data` 的 `Health` 项由下一刻的派生状态阶段发出。
        player.sync.metadata_dirty = true;
        crate::stats::damage::award_taken(&mut player.item_use_stats, &outcome);
        (
            outcome,
            hurt_yaw(player),
            HealthSync::of(player),
            player.health.food.saturation,
        )
    };
    // `Player.actuallyHurt` 在真正扣血（吸收之后 `amount > 0`）后发 `ENTITY_DAMAGE`。
    // `Player.actuallyHurt` emits `ENTITY_DAMAGE` after health drops (`amount > 0` after absorption).
    if outcome.damage > 0.0 && parts.has_game_event_observers {
        let context = parts.player_event_context(id);
        parts.emit_game_event(
            mc_bamboo_blocks::game_event::GameEvent::EntityDamage,
            position,
            context,
        );
    }
    let shield_blocked = blocking.blocked > 0.0;
    // `isDeadOrDying()` 之后先问不死图腾，救下来就既不放死亡音也不死。
    // After `isDeadOrDying()` the totem is asked first; a save means no death sound or death.
    let dying_now = parts
        .players
        .get(&id)
        .is_some_and(|player| player.health.health <= 0.0 && !player.dead);
    let mut saved = false;
    if outcome.full_hit {
        // 官方 `Player.actuallyHurt` 在吸收之后 `amount == 0` 就提前 return：
        // 没有 `CombatTracker.recordDamage`，也没有饥饿消耗。
        // 进入战斗包只在那条路径里发；伤害事件、音效和击退由外层骨架发。
        if outcome.damage > 0.0 {
            send_player_combat_enter(parts, id, &source);
        }
        // 盾牌挡下了：`BlocksAttacks.onBlocked` 的格挡音代替 `broadcastDamageEvent`。
        // A blocked hit plays the shield's block sound instead of `broadcastDamageEvent`.
        match blocking.shield.as_ref() {
            Some(shield) if shield_blocked => crate::player_shield::on_blocked(parts, id, shield),
            _ => broadcast_damage_event(parts, id, &source),
        }
        // 官方 `dealDefaultKnockback` 里 `indicateDamage` 先发 hurt_animation，
        // 之后才播死亡 / 受伤音效；挡下的那一下击退照推，但不 `indicateDamage`。
        if outcome.knockback {
            let player = parts.players.get_mut(&id).expect("玩家刚才还在");
            knockback(player, &source, position, random);
            if !shield_blocked {
                parts.links.send(
                    id,
                    &HurtAnimation {
                        entity_id: id.0,
                        yaw: hurt_yaw,
                    },
                );
            }
        }
        // `LivingEntity.hurtServer` 在 `isDeadOrDying()` 时播 `getDeathSound()`
        // （玩家的 `entity.player.death`），否则播受伤音效（完全挡下也照放）。
        if dying_now {
            saved = crate::player_totem::check(parts, id, &source, random);
            if !saved {
                play_sound(parts, id, "minecraft:entity.player.death", position);
            }
        } else {
            play_hurt_sound(parts, id, &source, position);
        }
    } else if dying_now {
        saved = crate::player_totem::check(parts, id, &source, random);
    }
    // 官方 `Player.actuallyHurt` 对完整受击和冷却期内的部分受击都写
    // `CombatTracker.recordDamage`、设置击杀归属，只要真正扣了血。
    if outcome.damage > 0.0 {
        crate::player_death::record_combat(parts, id, &source, outcome.damage);
    }
    // `LivingEntity.hurtServer`：没被前面的判据拦下的每一下都触发 ENTITY_HURT_PLAYER；
    // `dealt` 是缩放后的原始量，`taken` 是盾牌和头盔之后、护甲之前的量，`blocked` 是
    // 盾牌挡下了东西。之后挡下的量按十分之一记 `DAMAGE_BLOCKED_BY_SHIELD`。
    // `LivingEntity.hurtServer` fires ENTITY_HURT_PLAYER for every hit that got past the
    // early checks: `dealt` is the scaled amount, `taken` the amount after the shield
    // and helmet but before armour, `blocked` whether the shield took anything. The
    // blocked share then goes to `DAMAGE_BLOCKED_BY_SHIELD` in tenths.
    // 伤害的造成者是玩家时再给他 PLAYER_HURT_ENTITY（受伤的是这名玩家）。两条的 `damage`
    // 一样：`DamagePredicate` 的数值和伤害来源（直接实体、造成者按 uid 查完整描述）。
    // When a player caused the damage, PLAYER_HURT_ENTITY goes to them too (this player is
    // the one hurt). Both carry the same `damage`: the `DamagePredicate` amounts and the
    // source (the direct entity and the cause described in full when their uids resolve).
    if parts.pending_triggers.is_some() {
        let dimension = parts.dim.key();
        let hurt = mc_bamboo_blocks::HurtFacts {
            blow: mc_bamboo_blocks::entity::mob::living::killing_blow(&source),
            direct: source.direct,
            source: source.attacker,
            dealt,
            taken: outcome.last_hurt,
            blocked: shield_blocked,
        };
        let describe = |uid: i32| {
            if uid < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
                crate::advancement_triggers::player_descriptor_in(
                    parts.players,
                    parts.entities,
                    dimension,
                    PlayerId(uid),
                )
            } else {
                crate::advancement_triggers::entity_descriptor_in(parts.entities, dimension, uid)
            }
        };
        let damage = crate::advancement_triggers::damage_json(&hurt, describe);
        let attacker = source
            .attacker
            .filter(|_| source.attacker_is_player)
            .map(|uid| {
                let victim = crate::advancement_triggers::player_descriptor_in(
                    parts.players,
                    parts.entities,
                    dimension,
                    id,
                );
                (PlayerId(uid), victim)
            });
        if let Some(events) = parts.pending_triggers.as_deref_mut() {
            events.push(crate::advancement_triggers::PendingEvent {
                player: id,
                trigger: "minecraft:entity_hurt_player",
                payload: serde_json::json!({ "damage": damage }),
            });
            if let Some((attacker, victim)) = attacker {
                events.push(crate::advancement_triggers::PendingEvent {
                    player: attacker,
                    trigger: "minecraft:player_hurt_entity",
                    payload: serde_json::json!({ "entity": victim, "damage": damage }),
                });
            }
        }
    }
    if shield_blocked
        && blocking.blocked < 3.402_823_5e37
        && let Some(player) = parts.players.get_mut(&id)
    {
        player.item_use_stats.award_custom(
            mc_bamboo_data::registries::custom_stat::DAMAGE_BLOCKED_BY_SHIELD,
            crate::stats::damage::tenths(blocking.blocked),
        );
    }
    let dying = dying_now && !saved;
    // 官方 `ServerPlayer.doTick` 在 `die` 之后才补 `set_health`；
    // 死亡流程里的 player_combat_kill / system_chat / entity_event 必须排前面。
    let send_health = |parts: &mut HurtParts<'_>| {
        let player = parts.players.get_mut(&id).expect("玩家刚才还在");
        if sync != player.health_sync {
            player.health_sync = sync;
            parts.links.send(
                id,
                &SetHealth {
                    health: sync.health,
                    food: sync.food,
                    saturation,
                },
            );
        }
    };
    // `LivingEntity.hurtServer` 在 `isDeadOrDying()` 时调 `die`：
    // 掉落、死亡消息和死亡界面都在这里接上；重生等客户端的
    // `PERFORM_RESPAWN`，不受 `immediate_respawn` 影响。
    let drops = if dying {
        crate::player_death::die_in(parts, id, source)
    } else {
        None
    };
    let was_hurt = !shield_blocked || outcome.last_hurt > 0.0;
    // `die` 之后、记下 `lastDamageSource` 时每个效果的 `onMobHurt`：寄生生蠹虫。
    // Each effect's `onMobHurt` after `die`, where `lastDamageSource` is recorded: infested
    // spawns silverfish.
    if was_hurt {
        crate::player_trial_effects::on_hurt(parts, id, dying, random);
    }
    // 官方 `ServerPlayer.doTick` 在 `die` 之后才补 `set_health`，死亡流程里的
    // player_combat_kill / system_chat / entity_event 以及同一刻更晚的爆炸包都要排前面，
    // 所以死了也走玩家阶段的血量同步，不在这里当场补。
    //
    // Vanilla `doTick` supplements `set_health` after `die`: the death flow's
    // combat_kill / system_chat / entity_event and the same-tick blast packet must
    // come first, so a dying player also syncs in the player phase.
    if !parts.defer_health {
        send_health(parts);
    }
    // `LivingEntity.hurtServer` 的返回值是 `!blocked || amount > 0`：完全挡下的一下
    // 算没打中（箭会弹开，生物的近战后效不触发）。
    // `LivingEntity.hurtServer` returns `!blocked || amount > 0`: a fully blocked blow
    // is a miss (arrows bounce, melee follow-ups do not run).
    (was_hurt, drops)
}

/// `Player.hurtServer` 的难度缩放和 `LivingEntity.hurtServer` 开头那几道判据之后
/// 进入 `applyItemBlocking` 的量；这一下在那之前就会被拒（死了、无敌、缩放成 0）时
/// 是 `None`。
///
/// The amount `applyItemBlocking` sees after `Player.hurtServer`'s difficulty scaling
/// and the early checks of `LivingEntity.hurtServer`; `None` when the hit is rejected
/// before that (dead, invulnerable, scaled to zero).
fn dealt_amount(
    player: &Player,
    source: &DamageSource,
    difficulty: i32,
    amount: f32,
) -> Option<f32> {
    if player.health.is_dead_or_dying() || player.health.invulnerable_time > 0 {
        return None;
    }
    let scaled = mc_bamboo_blocks::entity::mob::damage::scale_by_difficulty(
        amount,
        difficulty,
        source.scales_with_difficulty(),
    );
    if scaled == 0.0 {
        return None;
    }
    Some(if amount < 0.0 { 0.0 } else { scaled })
}

/// `ServerLevel.broadcastDamageEvent`：`damage_event` 发给跟踪者（含自己）。
fn broadcast_damage_event(parts: &mut HurtParts<'_>, id: PlayerId, source: &DamageSource) {
    let damage_type = mc_bamboo_data::damage_type_id(source.kind.name()).unwrap_or(0);
    let packet = frame_from_body(&packet_body(&DamageEvent {
        entity_id: id.0,
        damage_type,
        source_cause: source.attacker,
        source_direct: source.direct.or(source.attacker),
        // 官方 `ClientboundDamageEventPacket` 读 `sourcePositionRaw()`：
        // 只有 `at <location>` 显式给的位置才发，攻击者位置不写进包里。
        position: source.raw_position,
    }));
    send_to_tracking_and_self(parts, id, &packet);
}

/// `CombatTracker.recordDamage`：造成者是非玩家生物时，`ServerPlayer.onEnterCombat`
/// 给玩家自己发一个没有包体的 `player_combat_enter`。
fn send_player_combat_enter(parts: &mut HurtParts<'_>, id: PlayerId, source: &DamageSource) {
    // `CombatTracker.shouldEnterCombat`：`getEntity() instanceof LivingEntity`，下落方块不算。
    // `CombatTracker.shouldEnterCombat`: `getEntity() instanceof LivingEntity`; a falling
    // block does not count.
    let living_source = source.living_attacker().is_some()
        && (source.kind != mc_bamboo_blocks::entity::mob::DamageKind::Arrow
            || source.attacker_is_player
            || source.scale_when_non_player);
    if living_source && parts.players.get(&id).is_some_and(|p| !p.in_combat) {
        if let Some(player) = parts.players.get_mut(&id) {
            player.in_combat = true;
        }
        parts.links.send(id, &PlayerCombatEnter);
    }
}

/// `LivingEntity.playHurtSound`：官方 `Level.playSound` 取一次世界随机源当种子，
/// 广播给范围内除自己以外的玩家。音效由 `DamageType.effects` 决定。
/// `LivingEntity.causeFallDamage` 的 `playSound(getFallDamageSound(i))`：
/// 伤害 > 4 用 `big_fall`，否则 `small_fall`，音源 PLAYERS。
pub(crate) fn play_fall_sound(region: &mut Region, id: PlayerId, damage: i32, position: Vec3) {
    let name = if damage > 4 {
        "minecraft:entity.player.big_fall"
    } else {
        "minecraft:entity.player.small_fall"
    };
    // 官方 `Entity.playSound` 走 `ServerLevel.playSound` →
    // `sendToTrackingPlayersAndSelf`，玩家自己也收到这一包，且排在伤害事件之前。
    let seed = region.sound_seed_generator.source().next_long();
    let sound = Sound {
        sound: i32::from(sounds::sound_event(name)),
        inline: None,
        source: sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume: 1.0,
        pitch: 1.0,
        seed,
    };
    let frames = crate::links::encode_frames(&sound);
    send_to_tracking_and_self(&mut region.hurt_parts(), id, &frames);
}

fn play_hurt_sound(parts: &mut HurtParts<'_>, id: PlayerId, source: &DamageSource, position: Vec3) {
    let name = hurt_sound_name(source);
    play_sound(parts, id, name, position);
    // `LivingEntity.playSecondaryHurtSound`：`thorns` 类型再多一声。
    if source.kind == mc_bamboo_blocks::entity::mob::DamageKind::Thorns {
        let seed = parts.sound_seeds.source().next_long();
        let secondary = Sound {
            sound: i32::from(sounds::sound_event("minecraft:enchant.thorns.hit")),
            inline: None,
            source: sounds::PLAYERS,
            x: position.x,
            y: position.y,
            z: position.z,
            volume: 1.0,
            pitch: 1.0,
            seed,
        };
        crate::interaction::send_sound_to(parts.players, parts.links, Some(id), &secondary);
    }
}

fn hurt_sound_name(source: &DamageSource) -> &'static str {
    match source.kind {
        mc_bamboo_blocks::entity::mob::DamageKind::Drown => "minecraft:entity.player.hurt_drown",
        mc_bamboo_blocks::entity::mob::DamageKind::Freeze => "minecraft:entity.player.hurt_freeze",
        mc_bamboo_blocks::entity::mob::DamageKind::OnFire
        | mc_bamboo_blocks::entity::mob::DamageKind::InFire
        | mc_bamboo_blocks::entity::mob::DamageKind::Lava
        | mc_bamboo_blocks::entity::mob::DamageKind::HotFloor
        | mc_bamboo_blocks::entity::mob::DamageKind::Fireball
        | mc_bamboo_blocks::entity::mob::DamageKind::UnattributedFireball => {
            "minecraft:entity.player.hurt_on_fire"
        }
        mc_bamboo_blocks::entity::mob::DamageKind::SweetBerryBush => {
            "minecraft:entity.player.hurt_sweet_berry_bush"
        }
        _ => "minecraft:entity.player.hurt",
    }
}

/// `Level.playSeededSound` 的玩家音效：种子取一次世界随机源，广播给范围内除自己以外的玩家。
fn play_sound(parts: &mut HurtParts<'_>, id: PlayerId, name: &str, position: Vec3) {
    let seed = parts.sound_seeds.source().next_long();
    let sound = Sound {
        sound: i32::from(sounds::sound_event(name)),
        inline: None,
        source: sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume: 1.0,
        pitch: 1.0,
        seed,
    };
    crate::interaction::send_sound_to(parts.players, parts.links, Some(id), &sound);
}

/// 把已经编码好的「ID + 包体」加上帧长头。
fn frame_from_body(body: &[u8]) -> Vec<u8> {
    let mut frames = Vec::with_capacity(body.len() + 3);
    let header = mc_bamboo_protocol::codec::encode_varint(body.len() as i32);
    frames.extend_from_slice(&header.0[..header.1]);
    frames.extend_from_slice(body);
    frames
}

/// 官方 `ChunkMap.sendToTrackingPlayersAndSelf`：观察者是 `seen_by` 加自己。
pub(crate) fn send_to_tracking_and_self(parts: &mut HurtParts<'_>, id: PlayerId, packet: &[u8]) {
    let viewers: Vec<PlayerId> = parts
        .players
        .get(&id)
        .map(|player| player.sync.seen_by().iter().copied().collect())
        .unwrap_or_default();
    for viewer in viewers {
        parts.links.send_frames(viewer, packet);
    }
    parts.links.send_frames(id, packet);
}

/// 把官方 `getHurtDir()` 的偏角写进 `HurtAnimation` 包。
/// 官方 `ServerPlayer.indicateDamage` 是 `(float) (atan2(dz, dx) * 57.29… - (double) yRot)`：
/// 减朝向在 `double` 上做完才转 `float`，朝向不是 0 时和先转 `float` 再减差一个末位。
///
/// The `getHurtDir()` angle for the `HurtAnimation` packet. Vanilla's
/// `ServerPlayer.indicateDamage` is `(float) (atan2(dz, dx) * 57.29… - (double) yRot)`: the
/// yaw is subtracted in `double` before narrowing, which differs in the last bit from a
/// `float` subtraction once the yaw is not zero.
pub(crate) fn hurt_yaw(player: &Player) -> f32 {
    (player.health.hurt_dir - f64::from(player.yaw)) as f32
}

/// `LivingEntity.knockback`：0.4 强度，方向是来源位置减玩家位置。
/// 方向退化成 0 时从玩家随机源取两对数，和官方一致。
fn knockback(
    player: &mut Player,
    source: &DamageSource,
    position: Vec3,
    random: &mut Option<JavaRandom>,
) {
    let (mut dx, mut dz) = source.knockback_direction(position).unwrap_or((0.0, 0.0));
    if let Some(random) = random.as_mut()
        && dx * dx + dz * dz < 1.0e-5
    {
        dx = (random.next_double() - random.next_double()) * 0.01;
        dz = (random.next_double() - random.next_double()) * 0.01;
    }
    if dx * dx + dz * dz < 1.0e-5 {
        return;
    }
    // 官方 `dealDefaultKnockback` 传的是 float 0.4f，转成 double 后再乘 `1 - KNOCKBACK_RESISTANCE`。
    let strength = f64::from(0.4_f32) * (1.0 - knockback_resistance(player));
    if strength <= 0.0 {
        return;
    }
    let length = (dx * dx + dz * dz).sqrt();
    let push_x = dx / length * strength;
    let push_z = dz / length * strength;
    let delta = player.motion.delta;
    // `Math.min(0.4, dy/2 + strength)` 只在着地时用，上限是字节码里的 double 0.4（不是
    // 强度那个 float 0.4f），着地、没有击退抗性时官方的 y 速度正好是 0.4。
    // The `Math.min(0.4, dy/2 + strength)` cap only applies on the ground, and the bytecode's
    // constant is the double 0.4 (not the float 0.4f of the strength), so vanilla's y velocity
    // on the ground without knockback resistance is exactly 0.4.
    let dy = if player.on_ground {
        0.4_f64.min(delta.y / 2.0 + strength)
    } else {
        delta.y
    };
    player.motion.delta = Vec3::new(delta.x / 2.0 - push_x, dy, delta.z / 2.0 - push_z);
}

/// 官方 `ServerGamePacketListenerImpl.handleAttack` → `Player.attack` 的入口。
/// 完整逻辑（冷却、暴击、横扫、击退、附魔、粒子、音效、动画、PVP）在
/// [`crate::player_attack`]，这里只保留原来的公共接缝。
///
/// Entry point for `ServerGamePacketListenerImpl.handleAttack` → `Player.attack`.
/// The full logic (cooldown, crit, sweep, knockback, enchantments, particles,
/// sounds, animations, PVP) lives in [`crate::player_attack`]; this is the seam.
pub(crate) fn on_attack(region: &mut Region, id: PlayerId, entity_id: i32) {
    if region.entities.public_at(entity_id).is_some_and(|public| {
        matches!(
            public.kind,
            mc_bamboo_blocks::entity::KindPublic::EndCrystal(_)
        )
    }) {
        attack_end_crystal(region, id, entity_id);
        return;
    }
    let is_minecart = region
        .entities
        .public_at(entity_id)
        .and_then(|public| match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Boat(_) => Some(false),
            mc_bamboo_blocks::entity::KindPublic::Minecart(_) => Some(true),
            _ => None,
        });
    let Some(is_minecart) = is_minecart else {
        crate::player_attack::on_attack(region, id, entity_id);
        return;
    };
    // 官方 `handleAttack`：旁观者、够不着的目标、边界外的目标都到不了 `Player.attack`。
    // 实体 ID 是客户端报的，不查的话远处的船和矿车也能被打坏。
    // Vanilla `handleAttack`: a spectator, a target out of reach or outside the border
    // never gets to `Player.attack`. The entity id comes from the client, so without
    // this a distant boat or minecart could be broken.
    if !crate::player_attack::may_attack_vehicle(region, id, entity_id) {
        return;
    }
    // `Player.attack` 对载具（非生物目标）算出的 `f`：含充能、武器、附魔、
    // 暴击。交给 `VehicleEntity.hurtServer` 累计 `damage += f*10`。
    // The charge / weapon / enchantment / crit math for a non-mob vehicle target.
    let Some(damage) = crate::player_attack::vehicle_attack_damage(region, id, entity_id) else {
        return;
    };
    if is_minecart {
        hurt_minecart(region, id, entity_id, damage);
    } else {
        hurt_boat(region, id, entity_id, damage);
    }
}

/// 玩家打末影水晶：`handleAttack` 的检查和船一样，`Player.attack` 算出的伤害大于 0 时
/// `EndCrystal.hurtServer`（来源 `playerAttack`，炸的时候算玩家的爆炸）。`Player.attack` 剩下
/// 的音效、饥饿和统计不做（船和矿车也没做）。
///
/// A player hitting an end crystal: the same `handleAttack` checks as a boat,
/// then `EndCrystal.hurtServer` with a `playerAttack` source when the computed
/// damage is positive. The rest of `Player.attack` is not done.
fn attack_end_crystal(region: &mut Region, id: PlayerId, entity_id: i32) {
    if !crate::player_attack::may_attack_vehicle(region, id, entity_id) {
        return;
    }
    let Some(damage) = crate::player_attack::vehicle_attack_damage(region, id, entity_id) else {
        return;
    };
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if damage <= 0.0 {
        return;
    }
    let creative = player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative;
    let mut source =
        mc_bamboo_blocks::entity::mob::DamageSource::player(id.0, player.position(), creative);
    source.attacker_uuid = Some(*player.uuid.as_bytes());
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.hurt_mob(entity_id, source, damage);
        world.into_effects()
    };
    crate::interaction::send_effects(region, Some(id), &effects);
}

/// `Entity.gameEvent(event, player)` 的上下文：填上玩家潜行 / 旁观状态与来源 ID。
///
/// Build the `EventContext` for `Entity.gameEvent(event, player)` with sneaking,
/// spectator and source player/entity ids.
fn player_game_event_context(
    region: &Region,
    id: PlayerId,
) -> mc_bamboo_blocks::game_event::dispatch::EventContext {
    let (sneaking, spectator) = region
        .players
        .get(&id)
        .map(|player| {
            (
                player.sync.shift_key_down,
                player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Spectator,
            )
        })
        .unwrap_or((false, false));
    mc_bamboo_blocks::game_event::dispatch::EventContext {
        sneaking,
        spectator,
        source_player: Some(id.0),
        source_entity: Some(id.0),
        ..Default::default()
    }
}

/// `VehicleEntity.hurtServer` 的矿车版：累计 `amount*10` 伤害、翻转 `hurtDir`、
/// `hurtTime=10`。创造模式直接 `discard`（不掉物品）；`damage > 40` 时
/// `destroy`，普通 / 动力 / 容器矿车掉出矿车物品，TNT 矿车在速度够快时点燃短引信。
///
/// The minecart half of `VehicleEntity.hurtServer`: accumulate `amount*10`, flip
/// `hurtDir`, set `hurtTime=10`. Creative mode discards without a drop; above 40
/// damage the cart item drops, while a fast TNT cart primes a short fuse instead.
pub(crate) fn hurt_minecart(region: &mut Region, id: PlayerId, entity_id: i32, amount: f32) {
    let Some(public) = region.entities.public_at(entity_id) else {
        return;
    };
    if !matches!(
        public.kind,
        mc_bamboo_blocks::entity::KindPublic::Minecart(_)
    ) {
        return;
    }
    let creative = region.players.get(&id).is_some_and(|player| {
        player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative
    });
    let position = public.position;
    let mut damaged = false;
    let mut broken = false;
    let mut drop_stack = ItemStack::empty();
    let mut is_container = false;
    let mut container_items: Vec<mc_bamboo_protocol::item::ItemStack> = Vec::new();
    region.edit_entity(entity_id, |entity| {
        let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &mut entity.kind else {
            return;
        };
        if cart.invulnerable && !creative {
            return;
        }
        damaged = true;
        cart.hurt_dir = -cart.hurt_dir;
        cart.hurt_time = 10;
        cart.damage += amount * 10.0;
        if !creative && cart.damage <= 40.0 {
            return;
        }
        if !creative && cart.kind() == mc_bamboo_blocks::entity::minecart::MinecartKind::Tnt {
            let speed_sqr = entity.delta.x * entity.delta.x + entity.delta.z * entity.delta.z;
            if speed_sqr >= f64::from(0.01_f32) {
                if cart.fuse < 0 {
                    let first = entity.random.next_int_bounded(20);
                    let second = entity.random.next_int_bounded(20);
                    cart.fuse = first + second;
                }
                return;
            }
        }
        is_container = cart.is_container();
        if is_container {
            container_items = cart
                .items
                .iter()
                .filter(|stack| !stack.is_empty())
                .cloned()
                .collect();
        }
        if !creative {
            drop_stack = cart.drop_stack();
        }
        broken = true;
    });
    if !damaged {
        return;
    }
    let damage_ctx = player_game_event_context(region, id);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.game_event(
            mc_bamboo_blocks::game_event::GameEvent::EntityDamage,
            position,
            damage_ctx,
        );
        // `VehicleEntity.destroy` 调 `this.kill(level)` 发 `ENTITY_DIE`（来源是载具自己）；
        // 创造模式走 `this.discard()`，不发 `ENTITY_DIE`。
        // `VehicleEntity.destroy` calls `this.kill(level)` emitting `ENTITY_DIE` sourced
        // by the vehicle itself; creative mode calls `this.discard()` and does not.
        if broken && !creative {
            world.game_event(
                mc_bamboo_blocks::game_event::GameEvent::EntityDie,
                position,
                mc_bamboo_blocks::game_event::dispatch::EventContext {
                    source_entity: Some(entity_id),
                    ..Default::default()
                },
            );
        }
    }
    if !broken {
        return;
    }
    // `AbstractMinecartContainer.destroy` → `chestVehicleDestroyed`：先解包
    // 战利品表，再把容器里的东西和矿车物品一起掉出来。与运输船共用一段。
    // `AbstractMinecartContainer.destroy` → `chestVehicleDestroyed`: unpack the
    // loot table, then drop the contents with the cart item; shared with chest boats.
    // 解包要读写矿车自己，所以 `discard` 放在解包之后：一丢弃这一行就离表了。
    // Unpacking reads and writes the cart, so discard after it: the row leaves the
    // table at the discard.
    let contents = if is_container {
        crate::container_loot::unpack_entity_container(region, entity_id, None, 0.0)
            .unwrap_or(container_items)
    } else {
        Vec::new()
    };
    region.edit_entity(entity_id, |entity| entity.discard());
    drop_vehicle_contents(region, position, drop_stack, &contents);
}

/// 船的 `VehicleEntity.hurtServer`。创造模式移除船，运输船仍掉出库存。
///
/// The boat's `VehicleEntity.hurtServer`. Creative discards the boat and still empties chest contents.
pub(crate) fn hurt_boat(region: &mut Region, id: PlayerId, entity_id: i32, amount: f32) {
    let Some(public) = region.entities.public_at(entity_id) else {
        return;
    };
    if !matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Boat(_)) {
        return;
    }
    let creative = region.players.get(&id).is_some_and(|player| {
        player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative
    });
    let position = public.position;
    let mut damaged = false;
    let mut destroyed = false;
    let mut leash_drop = None;
    let mut drop_stack = ItemStack::empty();
    let mut chest_items: Vec<mc_bamboo_protocol::item::ItemStack> = Vec::new();
    region.edit_entity(entity_id, |entity| {
        if let mc_bamboo_blocks::entity::EntityKind::Boat(boat) = &mut entity.kind {
            if boat.invulnerable && !creative {
                return;
            }
            damaged = true;
            boat.hurt_dir = -boat.hurt_dir;
            boat.hurt_time = 10;
            // `setDamage(getDamage() + amount*10)`。
            boat.damage += amount * 10.0;
            if creative || boat.damage > 40.0 {
                destroyed = true;
                if !creative {
                    drop_stack = boat.drop_stack();
                }
                if let Some(chest) = &boat.chest {
                    chest_items = chest
                        .items
                        .iter()
                        .filter(|stack| !stack.is_empty())
                        .cloned()
                        .collect();
                }
                leash_drop = entity
                    .with_leashable(|me, data| {
                        mc_bamboo_blocks::entity::mob::leash::begin_drop_leash(me, data)
                    })
                    .flatten();
            }
        }
    });
    if !damaged {
        return;
    }
    let damage_ctx = player_game_event_context(region, id);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.game_event(
            mc_bamboo_blocks::game_event::GameEvent::EntityDamage,
            position,
            damage_ctx,
        );
        if destroyed && !creative {
            world.game_event(
                mc_bamboo_blocks::game_event::GameEvent::EntityDie,
                position,
                mc_bamboo_blocks::game_event::dispatch::EventContext {
                    source_entity: Some(entity_id),
                    ..Default::default()
                },
            );
        }
    }
    if destroyed {
        // `AbstractChestBoat.destroy` 的 `Containers.dropContents` 会先解包战利品表。
        // `Containers.dropContents` 读的是容器接口（`unpackChestVehicleLootTable(null)`），
        // 不带玩家，也没有幸运值加成。
        let dropped = crate::container_loot::unpack_entity_container(region, entity_id, None, 0.0)
            .unwrap_or(chest_items);
        // 同矿车：解包读写的是船自己，解包完再丢弃。
        // As with carts: unpacking touches the boat itself, so discard after it.
        region.edit_entity(entity_id, |entity| entity.discard());
        drop_vehicle_contents(region, position, drop_stack, &dropped);
        if let Some(drop) = leash_drop {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            mc_bamboo_blocks::entity::mob::leash::finish_drop_leash(&mut world, drop);
        }
    }
}

/// `spawnAtLocation`：载具物品和箱内物品都掉在载具的位置。
///
/// `spawnAtLocation`: the vehicle item and its contents drop at its position.
fn drop_vehicle_contents(
    region: &mut Region,
    position: mc_bamboo_core::Vec3,
    drop_stack: ItemStack,
    chest_items: &[ItemStack],
) {
    let drop_vehicle = region.global.block_rules.entity_drops;
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    if drop_vehicle && !drop_stack.is_empty() {
        world.spawn_at_location(position, drop_stack);
    }
    for stack in chest_items {
        world.spawn_at_location(position, stack.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::entity::mob::DamageKind;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

    fn player() -> Player {
        Player::new(
            PlayerId(7),
            uuid::Uuid::nil(),
            "Kitten".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        )
    }

    #[test]
    fn initial_health_sync_differs_from_the_first_snapshot() {
        let player = player();
        assert_ne!(HealthSync::INITIAL, HealthSync::of(&player));
    }

    #[test]
    fn knockback_uses_the_attacker_position() {
        let mut player = player();
        player.motion.delta = Vec3::new(0.0, 0.0, 0.0);
        let source = DamageSource::environment(DamageKind::MobAttack)
            .with_position(Vec3::new(2.0, 0.0, 0.0));
        knockback(&mut player, &source, Vec3::default(), &mut None);
        assert_eq!(player.motion.delta.x, -f64::from(0.4_f32));
        assert_eq!(player.motion.delta.z, 0.0);
    }
}

#[cfg(test)]
mod mob_hit_tests {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use crate::{inbound::PlayerId, player::Player, region::Region};

    fn region_with_player(health: f32) -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        region.global.difficulty = crate::world_state::Difficulty::Normal;
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.health.health = health;
        player.inventory.slots[36] =
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STONE, 3);
        region.insert_player(player);
        (region, id)
    }

    fn zombie_hit() -> DamageSource {
        let mut source =
            DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
        source.attacker = Some(1 << 20);
        source.direct = Some(1 << 20);
        source.position = Some(Vec3::new(1.5, 64.0, 0.5));
        source
    }

    #[test]
    fn flaming_arrow_restores_only_fire_after_creative_rejection() {
        let (mut region, id) = region_with_player(20.0);
        let player = region.players.get_mut(&id).unwrap();
        player.game_mode = GameMode::Creative;
        player.environment.remaining_fire_ticks = 37;
        player.environment.ticks_frozen = 80;
        let mut source = DamageSource::environment(DamageKind::Arrow);
        source.arrow_ignite_ticks = 100;
        {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            assert!(!world.hurt_player_from_mob(id.0, source, 3.0, None));
        }
        let player = &region.players[&id];
        assert_eq!(player.health.health, 20.0);
        assert_eq!(player.environment.remaining_fire_ticks, 1);
        assert_eq!(player.environment.ticks_frozen, 0);
    }

    #[test]
    fn flaming_arrow_restores_the_uncapped_fire_timer_in_survival() {
        let (mut region, id) = region_with_player(20.0);
        let player = region.players.get_mut(&id).unwrap();
        player.environment.remaining_fire_ticks = 37;
        player.environment.ticks_frozen = 80;
        let mut source = DamageSource::environment(DamageKind::Arrow);
        source.arrow_ignite_ticks = 100;
        {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            assert!(world.hurt_player_from_mob(id.0, zombie_hit(), 3.0, None));
            assert!(!world.hurt_player_from_mob(id.0, source, 2.0, None));
        }
        let player = &region.players[&id];
        assert_eq!(player.health.health, 17.0);
        assert_eq!(player.environment.remaining_fire_ticks, 37);
        assert_eq!(player.environment.ticks_frozen, 0);
    }

    /// 铁砧砸到生存玩家：在实体阶段当场结算 `falling_anvil`，头上戴着东西乘 0.75，
    /// 不进战斗状态（造成者不是活体），也不记成 `lastHurtByMob`；创造玩家不在
    /// `NO_CREATIVE_OR_SPECTATOR` 里，不受伤。
    ///
    /// An anvil lands on survival players: `falling_anvil` is applied during the entity
    /// phase, scaled by 0.75 with something on the head, without entering combat (the cause
    /// is not living) or becoming `lastHurtByMob`; a creative player is filtered out by
    /// `NO_CREATIVE_OR_SPECTATOR`.
    #[test]
    fn a_falling_anvil_hurts_survival_players_only() {
        let mut hurt = Vec::new();
        for (mode, helmet) in [
            (GameMode::Survival, false),
            (GameMode::Survival, true),
            (GameMode::Creative, false),
        ] {
            let mut region = Region::new(2, 20, false);
            region.global.difficulty = crate::world_state::Difficulty::Normal;
            let id = PlayerId(1);
            region.insert_player(Player::new(
                id,
                Uuid::nil(),
                "Test".to_owned(),
                mode,
                ClientInformation::default(),
                Vec3::new(0.7, -60.0, 0.6),
            ));
            let player = region.players.get_mut(&id).unwrap();
            if helmet {
                *player
                    .inventory
                    .equipment_mut(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
                    .unwrap() =
                    mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STONE, 1);
            }
            {
                let (mut level, ticks) = region.block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                let anvil = world.spawn_falling_block(
                    mc_bamboo_core::BlockPos::new(0, -50, 0),
                    mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::ANVIL),
                );
                world.with_entity_mut(anvil, &mut |entity| entity.set_hurts_entities(2.0, 40));
            }
            for tick in 1..=40 {
                region.start_clock(crate::global::GameTime(tick));
                crate::interaction::run_entity_ticks(0, &mut region, None);
            }
            let player = &region.players[&id];
            assert!(!player.in_combat, "{mode:?}");
            assert_eq!(
                player
                    .combat_memory
                    .view(player.entity_ticks)
                    .last_hurt_by_mob,
                None
            );
            hurt.push(20.0 - player.health.health);
        }
        assert!(hurt[0] > 0.0, "the anvil hits: {hurt:?}");
        assert_eq!(hurt[1], hurt[0] * 0.75, "{hurt:?}");
        assert_eq!(hurt[2], 0.0, "{hurt:?}");
    }

    /// 精确驱动的世界当场落地：第一下打中，同一刻的第二下落在无敌帧里返回假，
    /// 两下都不留延后的效果。
    #[test]
    fn the_entity_level_applies_a_mob_hit_at_once() {
        let (mut region, id) = region_with_player(20.0);
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.hurt_player_from_mob(id.0, zombie_hit(), 3.0, None));
        assert!(!world.hurt_player_from_mob(id.0, zombie_hit(), 3.0, None));
        assert!(world.drain_effects().is_empty());
        drop(world);
        drop(level);
        let player = &region.players[&id];
        assert_eq!(player.health.health, 17.0);
        assert_eq!(player.health.damage_cooldown, 20);
    }

    /// 鸡蛋打中玩家是 0 点伤害：官方 `Player.hurtServer` 末尾 `damage == 0.0F`
    /// 直接返回假，不扣血、不进无敌帧、不击退，也不发任何包。
    ///
    /// A thrown egg deals 0 damage to a player: vanilla `Player.hurtServer` ends
    /// with `damage == 0.0F ? false`, so there is no health loss, no cooldown, no
    /// knockback and no packet.
    #[test]
    fn a_thrown_egg_does_not_hurt_a_player() {
        let (mut region, id) = region_with_player(20.0);
        let mut source =
            DamageSource::environment(DamageKind::Thrown).with_position(Vec3::new(1.5, 64.0, 0.5));
        source.direct = Some(1 << 20);
        source.projectile_motion = Some(Vec3::new(-1.0, 0.0, 0.0));
        {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            assert!(!world.hurt_player_from_mob(id.0, source, 0.0, None));
            assert!(world.drain_effects().is_empty());
        }
        let player = &region.players[&id];
        assert_eq!(player.health.health, 20.0);
        assert_eq!(player.health.damage_cooldown, 0);
        assert_eq!(player.health.hurt_time, 0);
        assert_eq!(player.motion.delta, Vec3::default());
    }

    /// 方块逻辑和并行驱动的落地阶段没有玩家那一半：记成延后的效果，按打中算。
    #[test]
    fn the_block_level_defers_a_mob_hit() {
        let (mut region, id) = region_with_player(20.0);
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.hurt_player_from_mob(id.0, zombie_hit(), 3.0, None));
        let effects = world.drain_effects();
        assert!(matches!(
            effects.as_slice(),
            [mc_bamboo_blocks::Effect::HurtPlayer { .. }]
        ));
        drop(world);
        drop(level);
        assert_eq!(region.players[&id].health.health, 20.0);
    }

    /// 打死玩家时死亡流程当场跑完，背包里的东西在同一刻掉进世界。
    #[test]
    fn a_killing_mob_hit_runs_the_death_flow_on_the_spot() {
        let (mut region, id) = region_with_player(2.0);
        {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            assert!(world.hurt_player_from_mob(id.0, zombie_hit(), 3.0, None));
        }
        let player = &region.players[&id];
        assert!(player.dead);
        assert!(player.inventory.slots[36].is_empty());
        let items = region
            .entities
            .iter_public()
            .filter(|public| {
                matches!(
                    public.kind,
                    mc_bamboo_blocks::entity::KindPublic::Item { .. }
                )
            })
            .count();
        assert_eq!(items, 1);
    }

    /// 玩家扣血发 `ENTITY_DAMAGE`，完全被吸收值挡下不发，致死时发 `ENTITY_DAMAGE` +
    /// `ENTITY_DIE` 并被附近催发体消费经验（不再掉经验球）。
    ///
    /// Health loss emits `ENTITY_DAMAGE`, full absorption emits nothing, and a lethal hit
    /// emits `ENTITY_DAMAGE` + `ENTITY_DIE` with a nearby catalyst consuming the XP so no
    /// orbs drop.
    #[test]
    fn player_hurt_and_death_emit_game_events_and_feed_catalyst() {
        use mc_bamboo_blocks::{
            behaviour::misc::{
                sculk_catalyst::SculkCatalystEntity,
                sculk_entity::{SculkSensorEntity, create_block_entity},
            },
            game_event::GameEvent,
        };
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::blocks;

        let sensor = BlockPos::new(2, 64, 0);
        let catalyst = BlockPos::new(-2, 64, 0);
        let (mut region, id) = region_with_player(10.0);
        region.players.get_mut(&id).unwrap().experience.level = 5;
        region.chunks.set_block(sensor, blocks::SCULK_SENSOR);
        region.chunks.set_block(catalyst, blocks::SCULK_CATALYST);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
            world.set_block_entity(Box::new(SculkCatalystEntity::new(catalyst)));
        }

        // 1) 完全被吸收血量吃掉的一击不发 `ENTITY_DAMAGE`。
        region.players.get_mut(&id).unwrap().health.absorption = 10.0;
        assert!(super::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            4.0,
            &mut None
        ));
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(candidate, None);

        // 2) 真正扣血的一击发 `ENTITY_DAMAGE`（在玩家坐标）。
        region.players.get_mut(&id).unwrap().health.damage_cooldown = 0;
        region.players.get_mut(&id).unwrap().health.absorption = 0.0;
        assert!(super::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            3.0,
            &mut None
        ));
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(event, pos, _)| (event, pos)),
            Some((GameEvent::EntityDamage, Vec3::new(0.5, 64.0, 0.5)))
        );

        // 3) 致死一击：`ENTITY_DIE` 比 `ENTITY_DAMAGE` 频率更高被感测体选中，
        // 且催发体当场吃掉经验，不生成经验球。
        region.players.get_mut(&id).unwrap().health.damage_cooldown = 0;
        assert!(super::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            20.0,
            &mut None
        ));
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(event, pos, _)| (event, pos)),
            Some((GameEvent::EntityDie, Vec3::new(0.5, 64.0, 0.5)))
        );
        assert!(region.players[&id].skip_drop_experience);
        let xp_orbs = region
            .entities
            .iter_public()
            .filter(|public| {
                matches!(
                    public.kind,
                    mc_bamboo_blocks::entity::KindPublic::ExperienceOrb { .. }
                )
            })
            .count();
        assert_eq!(xp_orbs, 0);
    }

    /// 睡着的玩家：判定命中时已经攒在受伤借用里的游戏事件跟着 `Wake` 交出去，
    /// 不随为离床重建的借用丢掉。
    ///
    /// A sleeper: game events already queued in the hurt borrow when the hit is
    /// accepted leave with `Wake` instead of dying with the borrow rebuilt for the exit.
    #[test]
    fn a_waking_hit_hands_over_the_queued_game_events() {
        use mc_bamboo_blocks::{game_event::GameEvent, level::PlayerHit};

        let (mut region, id) = region_with_player(20.0);
        region.players.get_mut(&id).unwrap().sleep = Some(crate::sleep::Sleeping {
            pos: mc_bamboo_core::BlockPos::new(0, 64, 0),
            counter: 0,
        });
        let mut parts = region.hurt_parts();
        parts.has_game_event_observers = true;
        let context = parts.player_event_context(id);
        parts.emit_game_event(
            GameEvent::ItemInteractFinish,
            Vec3::new(0.5, 64.0, 0.5),
            context,
        );
        let hit = super::start_hit(&mut parts, id, zombie_hit(), 3.0, |_, _| {
            unreachable!("a sleeper settles after the bed exit")
        });
        let PlayerHit::Wake { game_events, .. } = hit else {
            panic!("a sleeper wakes first");
        };
        assert_eq!(
            game_events
                .iter()
                .map(|pending| pending.event)
                .collect::<Vec<_>>(),
            [GameEvent::ItemInteractFinish]
        );
        assert!(parts.game_events.is_empty());
    }

    /// 区域入口打醒睡着的玩家：重建借用之后续算出的 `ENTITY_DAMAGE` 照样投递
    /// （旁边的幽匿感测体收到）。
    ///
    /// The region entry waking a sleeper: the `ENTITY_DAMAGE` of the resumed hit is still
    /// delivered after the borrow is rebuilt (a nearby sculk sensor hears it).
    #[test]
    fn a_waking_hit_in_the_region_still_delivers_its_game_events() {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            game_event::GameEvent,
        };
        use mc_bamboo_core::BlockPos;

        let sensor = BlockPos::new(2, 64, 0);
        let (mut region, id) = region_with_player(20.0);
        region
            .chunks
            .set_block(sensor, mc_bamboo_data::blocks::SCULK_SENSOR);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        region.players.get_mut(&id).unwrap().sleep = Some(crate::sleep::Sleeping {
            pos: BlockPos::new(0, 64, 0),
            counter: 0,
        });
        assert!(super::hurt_player(
            &mut region,
            id,
            zombie_hit(),
            3.0,
            &mut None
        ));
        assert!(region.players[&id].sleep.is_none());
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(event, _, _)| event),
            Some(GameEvent::EntityDamage)
        );
    }
}
