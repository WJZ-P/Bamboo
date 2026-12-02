//! 末影水晶，官方 `net.minecraft.world.entity.boss.enderdragon.EndCrystal`（`Entity` 的子类）。
//!
//! 服务端一刻（`tick` 不调父类）：`time++`；在有龙战的维度（末地）里所在格是空气时放火
//! （`BaseFireBlock.getState`，`setBlockAndUpdate`）。`applyEffectsFromBlocks` 和 `handlePortal`
//! 这一期不做：水晶免疫火、不动，碰得到的方块效果只有仙人掌和传送门（见模块末尾的差异）。
//!
//! 受伤（`hurtServer`）：`isInvulnerableToBase` 为真或者伤害来源实体是末影龙时什么都不做；
//! 否则移除（`KILLED`），伤害不是爆炸时在原地炸一次（强度 6、不带火、`BLOCK` 交互——不看
//! `mobGriefing`，看 `blockExplosionDropDecay`），然后通知龙战（`onDestroyedBy`，游戏层收
//! [`crate::Effect::EndCrystalDestroyed`]）。`/kill` 只通知、不爆炸。
//!
//! 同步：`DATA_BEAM_TARGET`（index 8，OPTIONAL_BLOCK_POS，缺省空）、`DATA_SHOW_BOTTOM`
//! （index 9，BOOLEAN，缺省真）。存档：`beam_target`（有才写）、`ShowBottom`；
//! `permanentlyInvulnerable` 是公共键 `Invulnerable`。
//!
//! 和官方不一样（玩家感觉不到）：水晶不跑 `applyEffectsFromBlocks` / `handlePortal`，所以
//! 碰着仙人掌不会炸、放在下界传送门里不会被传走。
//!
//! An end crystal, vanilla `EndCrystal`. Server tick (no super call): `time++`,
//! and in a dimension with a dragon fight (the end) an air cell gets fire. Hurt:
//! nothing when invulnerable to the source or hit by the dragon; otherwise it
//! is removed, explodes (power 6, no fire, `BLOCK` interaction) unless the
//! damage is an explosion, and notifies the dragon fight. Synced data: beam
//! target (index 8) and show-bottom (index 9). Not done: block effects and
//! portals (the crystal is fire immune and never moves).

use mc_bamboo_core::{BlockPos, Vec3};

use super::{
    Entity, EntityKind, EntityUid,
    ctx::{Command, EntityCtx},
    mob::{DamageKind, DamageSource},
};
use crate::{Effect, World};

/// `EndCrystal.hurtServer` 里 `level.explode(..., 6.0F, false, BLOCK)` 的强度。
///
/// The explosion power of `EndCrystal.hurtServer`.
pub const EXPLOSION_POWER: f32 = 6.0;

/// `EndCrystal` 自己的状态。
///
/// State owned by an `EndCrystal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndCrystal {
    /// `Entity.<init>` 从实体随机源抽出的 UUID（2 次 `nextLong`），读档时取存档里的。
    ///
    /// The UUID drawn by `Entity.<init>`; loaded entities keep the saved one.
    pub uuid: [u8; 16],
    /// `time`：构造时 `random.nextInt(100000)`，每刻加一。不存档、不同步（客户端自己数）。
    ///
    /// `time`: `random.nextInt(100000)` at construction, plus one each tick.
    /// Neither saved nor synced (the client counts its own).
    pub time: i32,
    /// `DATA_BEAM_TARGET`。
    pub beam_target: Option<BlockPos>,
    /// `DATA_SHOW_BOTTOM`，缺省真；`EndCrystalItem` 放的是假。
    ///
    /// `DATA_SHOW_BOTTOM`, true by default; `EndCrystalItem` places false.
    pub show_bottom: bool,
    /// `Entity.permanentlyInvulnerable`（存档键 `Invulnerable`）。
    ///
    /// `Entity.permanentlyInvulnerable` (save key `Invulnerable`).
    pub invulnerable: bool,
}

impl Default for EndCrystal {
    fn default() -> Self {
        Self::new()
    }
}

impl EndCrystal {
    /// `new EndCrystal(type, level)`：底座显示、没有光束、不是无敌。UUID 和 `time` 在实体
    /// 拿到随机种子时补取（[`finish_spawn`]）。
    ///
    /// A fresh crystal; the UUID and `time` are drawn once the entity has its seed.
    pub const fn new() -> Self {
        Self {
            uuid: [0; 16],
            time: 0,
            beam_target: None,
            show_bottom: true,
            invulnerable: false,
        }
    }

    /// 别人读得到的那一半。
    ///
    /// The half others may read.
    pub const fn public(&self) -> EndCrystalPublic {
        EndCrystalPublic {
            uuid: self.uuid,
            beam_target: self.beam_target,
            show_bottom: self.show_bottom,
            invulnerable: self.invulnerable,
        }
    }
}

/// 公开视图：同步、存档、龙战查询要的字段。
///
/// The public view: what tracking, saving and the dragon fight read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndCrystalPublic {
    pub uuid: [u8; 16],
    pub beam_target: Option<BlockPos>,
    pub show_bottom: bool,
    pub invulnerable: bool,
}

/// `new EndCrystal(level, x, y, z)`：`setPos(x, y, z)`。
///
/// `new EndCrystal(level, x, y, z)`.
pub fn entity(position: Vec3) -> Entity {
    let mut entity = Entity::new(EntityKind::EndCrystal(Box::default()), position);
    // `Entity.<init>`：`remainingFireTicks = -getFireImmuneTicks()`，存档里是 `Fire: -1`。
    // `Entity.<init>`: `remainingFireTicks = -getFireImmuneTicks()`, saved as `Fire: -1`.
    entity.remaining_fire_ticks = -1;
    entity
}

/// 构造时的取数，排在实体拿到种子之后：`Entity.<init>` 的 UUID，再 `EndCrystal.<init>` 的
/// `time = random.nextInt(100000)`。
///
/// The constructor draws once the entity is seeded: the UUID of
/// `Entity.<init>`, then `time = random.nextInt(100000)`.
pub(crate) fn finish_spawn(entity: &mut Entity) {
    let EntityKind::EndCrystal(crystal) = &mut entity.kind else {
        return;
    };
    crystal.uuid = super::mob::insecure_uuid(&mut entity.random);
    crystal.time = entity.random.next_int_bounded(100_000);
}

/// 运行时重放柱子（重生龙的 `EndSpikeFeature.placeSpike`）造的柱顶水晶：
/// `END_CRYSTAL.create(level, STRUCTURE)`、`setBeamTarget`、`setPermanentlyInvulnerable`、
/// `snapTo(position, random.nextFloat() * 360, 0)`、`addFreshEntity`。官方的 `random` 是一次性的
/// `RandomSource.create()`（系统熵），这里取水晶自己的实体随机源，同样不占世界随机源。
///
/// The spike-top crystal of the run-time `EndSpikeFeature.placeSpike` (dragon
/// respawn). Vanilla's yaw comes from a throwaway `RandomSource.create()`;
/// the crystal's own random stands in, leaving the level random untouched.
pub fn spawn_spike_crystal(
    world: &mut World<'_>,
    position: Vec3,
    beam_target: Option<BlockPos>,
    invulnerable: bool,
) -> EntityUid {
    let mut entity = world.prepare_entity(self::entity(position));
    if let EntityKind::EndCrystal(crystal) = &mut entity.kind {
        crystal.beam_target = beam_target;
        crystal.invulnerable = invulnerable;
    }
    entity.y_rot = entity.random.next_float() * 360.0;
    world.add_prepared_entity(entity)
}

/// `EndCrystal.tick`：不调父类的 `tick`，`commonTick` 之后 `time++`；末地（`getDragonFight()`
/// 非空）里所在格是空气时放火。
///
/// `EndCrystal.tick`: no super call; `time++`, then fire on an air cell in the end.
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let EntityKind::EndCrystal(crystal) = &mut me.kind else {
        return;
    };
    crystal.time = crystal.time.wrapping_add(1);
    let blocks = ctx.blocks();
    if !blocks.dimension().has_ender_dragon_fight {
        return;
    }
    let pos = me.block_position();
    if blocks.block_state(pos).is_air() {
        ctx.emit(Command::EndCrystalFire { pos }, me);
    }
}

/// [`Command::EndCrystalFire`] 的落地：`setBlockAndUpdate(pos, BaseFireBlock.getState(level, pos))`。
/// 并行驱动下落地时再看一眼那一格还是不是空气。
///
/// Landing of [`Command::EndCrystalFire`]; the parallel drive rechecks the air.
pub(crate) fn apply_fire(world: &mut World<'_>, pos: BlockPos) {
    if !world.block_state(pos).is_air() {
        return;
    }
    let state = crate::behaviour::misc::fire::state_at(world, pos);
    world.set_block_and_update(pos, state);
}

/// `Entity.isInvulnerableToBase(source)` 里对水晶有意义的部分：无敌且伤害不穿透无敌、也不是
/// 创造模式的玩家打的；或者是火（水晶免疫火）。摔落伤害碰不到水晶（它不动）。
///
/// The parts of `Entity.isInvulnerableToBase` that matter for a crystal.
fn invulnerable_to(crystal: &EndCrystal, source: &DamageSource) -> bool {
    (crystal.invulnerable && !source.kind.bypasses_invulnerability() && !source.creative_player)
        || source.kind.is_fire()
}

/// `EndCrystal.hurtServer`。返回官方的返回值：被无敌挡下或者是末影龙打的时假，其余真
/// （已经移除的水晶 `isInvulnerableToBase` 为真，所以是假）。
///
/// `EndCrystal.hurtServer`; returns vanilla's result.
pub fn hurt(world: &mut World<'_>, uid: EntityUid, source: &DamageSource) -> bool {
    let Some(entity) = world.entity(uid) else {
        return false;
    };
    let EntityKind::EndCrystal(crystal) = &entity.kind else {
        return false;
    };
    if entity.removed || invulnerable_to(crystal, source) {
        return false;
    }
    // `source.getEntity() instanceof EnderDragon`。
    if source
        .attacker
        .is_some_and(|attacker| is_dragon(world, attacker))
    {
        return false;
    }
    let position = entity.position;
    let uuid = crystal.uuid;
    let public = Box::new(entity.split().public);
    // `remove(KILLED)`。
    world.remove_entity(uid);
    if !source.kind.is_explosion() {
        // `source.getEntity() != null ? damageSources().explosion(this, source.getEntity()) : null`；
        // 空的时候 `ServerLevel.explode` 用 `Explosion.getDefaultDamageSource(level, this)`，水晶
        // 没有间接来源，也是 `explosion(this, null)`。
        let mut damage = DamageSource::environment(if source.attacker.is_some() {
            DamageKind::PlayerExplosion
        } else {
            DamageKind::Explosion
        });
        damage.direct = Some(uid);
        damage.attacker = source.attacker;
        damage.attacker_is_player = source.attacker_is_player;
        damage.attacker_uuid = source.attacker_uuid;
        world.explode_end_crystal(&public, position, damage);
    }
    destroyed(
        world,
        uid,
        uuid,
        position,
        source.attacker.filter(|_| source.attacker_is_player),
    );
    true
}

/// `EndCrystal.kill`：`onDestroyedBy(generic)`，再 `Entity.kill`（移除，不爆炸）。
///
/// `EndCrystal.kill`: notify, then remove without exploding.
pub fn kill(world: &mut World<'_>, uid: EntityUid) {
    let Some(entity) = world.entity(uid) else {
        return;
    };
    let EntityKind::EndCrystal(crystal) = &entity.kind else {
        return;
    };
    let (uuid, position) = (crystal.uuid, entity.position);
    destroyed(world, uid, uuid, position, None);
    world.remove_entity(uid);
}

/// `onDestroyedBy` → `EnderDragonFight.onCrystalDestroyed`：龙战在游戏层，交给它。
///
/// `onDestroyedBy`: the dragon fight lives in the game layer.
fn destroyed(
    world: &mut World<'_>,
    uid: EntityUid,
    uuid: [u8; 16],
    position: Vec3,
    attacker: Option<EntityUid>,
) {
    if !world.dimension().has_ender_dragon_fight {
        return;
    }
    world.push_effect(Effect::EndCrystalDestroyed {
        uid,
        uuid,
        pos: BlockPos::containing(position),
        position,
        attacker,
    });
}

/// 伤害来源实体是不是末影龙。
///
/// Whether the source entity is the ender dragon.
fn is_dragon(world: &World<'_>, uid: EntityUid) -> bool {
    world.entity(uid).is_some_and(|entity| {
        entity.kind.entity_type() == mc_bamboo_data::registries::entity_type::ENDER_DRAGON
    })
}

/// `ServerExplosion.hurtEntities` 里水晶那部分：碰撞箱碰到爆炸范围、离中心不超过两倍半径的
/// 水晶各挨一次爆炸伤害（`hurtServer`，爆炸伤害不再引爆）。爆炸自己的来源实体不算。
///
/// The crystal part of `ServerExplosion.hurtEntities`.
pub(crate) fn hurt_by_explosion(
    world: &mut World<'_>,
    center: Vec3,
    radius: f32,
    source: Option<EntityUid>,
    damage: &DamageSource,
) {
    let double_radius = f64::from(radius * 2.0);
    let area = crate::shape::Aabb::new(
        f64::from(mc_bamboo_core::mth::floor(center.x - double_radius - 1.0)),
        f64::from(mc_bamboo_core::mth::floor(center.y - double_radius - 1.0)),
        f64::from(mc_bamboo_core::mth::floor(center.z - double_radius - 1.0)),
        f64::from(mc_bamboo_core::mth::floor(center.x + double_radius + 1.0)),
        f64::from(mc_bamboo_core::mth::floor(center.y + double_radius + 1.0)),
        f64::from(mc_bamboo_core::mth::floor(center.z + double_radius + 1.0)),
    );
    let mut victims = Vec::new();
    for id in world.entity_ids() {
        if Some(id) == source {
            continue;
        }
        let Some(entity) = world.entity(id) else {
            continue;
        };
        if entity.removed || !matches!(entity.kind, EntityKind::EndCrystal(_)) {
            continue;
        }
        if !entity.bounding_box().intersects(area) {
            continue;
        }
        if entity.position.distance_to_sqr(center).sqrt() / double_radius > 1.0 {
            continue;
        }
        victims.push(id);
    }
    for uid in victims {
        hurt(world, uid, damage);
    }
}

#[cfg(test)]
mod tests;
