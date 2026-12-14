//! 区域效果云，官方 `AreaEffectCloud`。滞留药水落地、带效果的苦力怕爆炸会留下它；
//! `/summon` 和存档也能造出来。
//!
//! 每刻先看寿命（`Duration` 到了就消失），等待期（`WaitTime`）里只同步 `DATA_WAITING`；
//! 之后半径按 `RadiusPerTick` 变化，小于 0.5 就消失。每 5 刻清掉过了 `ReapplicationDelay`
//! 的受害者，再给碰撞盒里水平距离在半径内、还没记过的活体挂效果：瞬时效果按 0.5 的系数
//! 结算，其余效果照抄；每挂一个受害者，半径加 `RadiusOnUse`、时长加 `DurationOnUse`。
//! 同步元数据是 index 8 半径（FLOAT）、9 等待（BOOLEAN）、10 粒子（PARTICLE）。
//!
//! The area effect cloud, vanilla `AreaEffectCloud`, left by a lingering potion or a creeper
//! with effects, or made by `/summon` and saves. Each tick checks the lifetime, syncs
//! `DATA_WAITING` during the wait, changes the radius by `RadiusPerTick` (vanishing below
//! 0.5), and every five ticks drops expired victims and hands the effects to living
//! entities in its box within the horizontal radius: instantaneous effects at a 0.5 factor,
//! the rest copied. Each new victim adds `RadiusOnUse` and `DurationOnUse`. Synced data is
//! index 8 radius (FLOAT), 9 waiting (BOOLEAN) and 10 particle (PARTICLE).

use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::mob_effect;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::value::{EffectDetails, MobEffectInstance};
use mc_bamboo_protocol::item::ItemStack;

use super::{
    Entity, EntityKind, EntityUid, KindPublic,
    ctx::{Command, EntityCtx},
    mob::{DamageKind, DamageSource, effects::EffectInstance},
};
use crate::World;

/// `DEFAULT_RADIUS`。
pub const DEFAULT_RADIUS: f32 = 3.0;
/// `HEIGHT`：碰撞盒高度。
///
/// `HEIGHT`: the box height.
pub const HEIGHT: f32 = 0.5;
/// `MAX_RADIUS`：`setRadius` 夹到 `[0, 32]`。
const MAX_RADIUS: f32 = 32.0;
/// `MINIMAL_RADIUS`：半径小于它就消失。
const MINIMAL_RADIUS: f32 = 0.5;
/// `PotionContents.BASE_POTION_COLOR`。
const BASE_POTION_COLOR: i32 = -13_083_194;

/// 官方字段，默认值照 `AreaEffectCloud(EntityType, Level)` 的构造函数和 `defineSynchedData`。
///
/// The vanilla fields, defaulting as the constructor and `defineSynchedData` do.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaEffectCloud {
    /// 存档的永久无敌标志。
    /// Permanent invulnerability from entity data.
    pub invulnerable: bool,
    /// `DATA_RADIUS`，夹在 `[0, 32]`。
    pub radius: f32,
    /// `DATA_WAITING`。
    pub waiting: bool,
    /// `duration`：-1 表示不限时。
    ///
    /// `duration`: -1 means no limit.
    pub duration: i32,
    pub wait_time: i32,
    pub reapplication_delay: i32,
    pub duration_on_use: i32,
    pub radius_on_use: f32,
    pub radius_per_tick: f32,
    /// `owner`：只收 `LivingEntity`，按 UUID 找。
    ///
    /// `owner`: living entities only, resolved by UUID.
    pub owner: Option<EntityUid>,
    pub owner_uuid: Option<[u8; 16]>,
    /// `customParticle` 的存档形式（`ParticleTypes.CODEC`，`type` 已补全命名空间）。
    ///
    /// `customParticle` in its saved form (`ParticleTypes.CODEC`, `type` namespaced).
    pub custom_particle: Option<Tag>,
    /// 实体的自定义数据，与药水内容分开保存。
    /// Entity data saved separately from potion contents.
    pub custom_data: Option<Tag>,
    /// `potionContents` 的四个字段；全空就是 `PotionContents.EMPTY`。
    ///
    /// The four `potionContents` fields; all empty is `PotionContents.EMPTY`.
    pub potion: Option<i32>,
    pub custom_color: Option<i32>,
    pub custom_effects: Vec<MobEffectInstance>,
    pub custom_name: Option<String>,
    /// `potionDurationScale`。
    pub potion_duration_scale: f32,
    /// `victims`：受害者和它下次能再中招的 `tickCount`。不进存档。
    ///
    /// `victims`: each victim and the `tickCount` it may be affected again. Not saved.
    pub victims: Vec<(EntityUid, i32)>,
    /// 这朵云是哪条末影龙坐着喷出来的（`DragonSittingFlamingPhase.flame`）：阶段结束时龙按它
    /// 收回。不进存档（读档后的龙也不记得旧云）。
    ///
    /// The dragon whose sitting flame this cloud is; the phase's `end()`
    /// discards it. Not saved.
    pub dragon_flame: Option<EntityUid>,
}

impl Default for AreaEffectCloud {
    fn default() -> Self {
        Self {
            invulnerable: false,
            radius: DEFAULT_RADIUS,
            waiting: false,
            duration: -1,
            wait_time: 20,
            reapplication_delay: 20,
            duration_on_use: 0,
            radius_on_use: 0.0,
            radius_per_tick: 0.0,
            owner: None,
            owner_uuid: None,
            custom_particle: None,
            custom_data: None,
            potion: None,
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
            potion_duration_scale: 1.0,
            victims: Vec::new(),
            dragon_flame: None,
        }
    }
}

/// `DATA_PARTICLE` 的值：自定义粒子，或者按药水颜色的 `entity_effect`。
///
/// The `DATA_PARTICLE` value: the custom particle, or `entity_effect` in the potion colour.
#[derive(Debug, Clone, PartialEq)]
pub enum CloudParticle {
    /// `ColorParticleOption.create(ENTITY_EFFECT, color)`。
    Effect(i32),
    /// 自定义粒子的存档形式。
    ///
    /// The custom particle's saved form.
    Custom(Tag),
}

/// 同步层要读的那一半。
///
/// The half the sync layer reads.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaEffectCloudPublic {
    pub owner: Option<EntityUid>,
    pub radius: f32,
    pub waiting: bool,
    pub particle: CloudParticle,
    /// `ARGB.opaque(potionContents.getColor())`：自定义粒子编不出来时退回它。
    ///
    /// `ARGB.opaque(potionContents.getColor())`, the fallback when the custom particle
    /// cannot be encoded.
    pub color: i32,
}

impl AreaEffectCloud {
    /// `setRadius`：夹到 `[0, 32]`。
    ///
    /// `setRadius`: clamped to `[0, 32]`.
    pub fn set_radius(&mut self, radius: f32) {
        self.radius = radius.clamp(0.0, MAX_RADIUS);
    }

    /// `getDimensions`：`scalable(radius * 2, 0.5)`。
    pub fn dimensions(&self) -> (f32, f32) {
        (self.radius * 2.0, HEIGHT)
    }

    /// `potionContents` 是不是 `PotionContents.EMPTY`。
    ///
    /// Whether `potionContents` is `PotionContents.EMPTY`.
    pub fn contents_empty(&self) -> bool {
        self.potion.is_none()
            && self.custom_color.is_none()
            && self.custom_effects.is_empty()
            && self.custom_name.is_none()
    }

    /// `PotionContents.hasEffects()`：基础药水有效果，或者有自定义效果。
    ///
    /// `PotionContents.hasEffects()`.
    pub fn has_effects(&self) -> bool {
        !self.custom_effects.is_empty()
            || self
                .potion
                .and_then(mc_bamboo_data::potions::effects)
                .is_some_and(|effects| !effects.is_empty())
    }

    /// `potionContents.forEachEffect(list::add, potionDurationScale)`。
    pub fn effects(&self) -> Vec<EffectInstance> {
        super::arrow::contents_effects(
            self.potion,
            &self.custom_effects,
            self.potion_duration_scale,
        )
    }

    /// `potionContents` 作为组件值，存档和 `/data` 用。
    ///
    /// `potionContents` as a component value, for saves and `/data`.
    pub fn contents_value(&self) -> mc_bamboo_protocol::components::ComponentValue {
        mc_bamboo_protocol::components::ComponentValue::PotionContents {
            potion: self.potion,
            custom_color: self.custom_color,
            custom_effects: self.custom_effects.clone(),
            custom_name: self.custom_name.clone(),
        }
    }

    /// `setPotionContents`（粒子由 [`Self::particle`] 现算）。
    ///
    /// `setPotionContents` (the particle is derived by [`Self::particle`]).
    pub fn set_contents(&mut self, value: &mc_bamboo_protocol::components::ComponentValue) {
        if let mc_bamboo_protocol::components::ComponentValue::PotionContents {
            potion,
            custom_color,
            custom_effects,
            custom_name,
        } = value
        {
            self.potion = *potion;
            self.custom_color = *custom_color;
            self.custom_effects.clone_from(custom_effects);
            self.custom_name.clone_from(custom_name);
        }
    }

    /// `addEffect(instance)`：`potionContents.withEffectAdded`，追加一条自定义效果。
    ///
    /// `addEffect(instance)`: append one custom effect.
    pub fn add_effect(&mut self, effect: &EffectInstance) {
        self.custom_effects.push(MobEffectInstance {
            effect: effect.effect,
            details: details_of(effect),
        });
    }

    /// `updateParticle`：有自定义粒子就用它，否则是 `ARGB.opaque(potionContents.getColor())`
    /// 的 `entity_effect`。
    ///
    /// `updateParticle`: the custom particle, else `entity_effect` in
    /// `ARGB.opaque(potionContents.getColor())`.
    pub fn particle(&self) -> CloudParticle {
        match &self.custom_particle {
            Some(tag) => CloudParticle::Custom(tag.clone()),
            None => CloudParticle::Effect(self.opaque_color()),
        }
    }

    /// `ARGB.opaque(potionContents.getColor())`。
    pub fn opaque_color(&self) -> i32 {
        let color = if self.contents_empty() {
            BASE_POTION_COLOR
        } else {
            super::arrow::contents_color(self.potion, self.custom_color, &self.custom_effects)
        };
        color | (0xff00_0000_u32 as i32)
    }

    pub(crate) fn public(&self) -> AreaEffectCloudPublic {
        AreaEffectCloudPublic {
            owner: self.owner,
            radius: self.radius,
            waiting: self.waiting,
            particle: self.particle(),
            color: self.opaque_color(),
        }
    }

    /// 应用药水内容、时长和自定义数据，返回实体名。
    /// Apply the contents, duration scale and custom data and return the entity name.
    pub fn apply_item_components(&mut self, stack: &ItemStack) -> Option<Tag> {
        use mc_bamboo_data::registries::data_component_type as kinds;
        use mc_bamboo_protocol::components::{ComponentValue, defaults};

        let patch = stack.patch();
        if let Some(value @ ComponentValue::PotionContents { .. }) =
            defaults::resolve(stack.item, &patch, kinds::POTION_CONTENTS)
        {
            self.set_contents(value);
        }
        if let Some(ComponentValue::PotionDurationScale(scale)) =
            defaults::resolve(stack.item, &patch, kinds::POTION_DURATION_SCALE)
        {
            self.potion_duration_scale = *scale;
        }
        if let Some(ComponentValue::CustomData(data)) = patch.get(kinds::CUSTOM_DATA) {
            self.custom_data = (!data.is_empty()).then(|| Tag::Compound(data.clone()));
        }
        match patch.get(kinds::CUSTOM_NAME) {
            Some(ComponentValue::CustomName(name)) => Some(name.tag().clone()),
            _ => None,
        }
    }
}

/// `MobEffectInstance` 的拷贝：时长、等级和三个标志。
///
/// A copy of `MobEffectInstance`: duration, amplifier and the three flags.
fn details_of(effect: &EffectInstance) -> EffectDetails {
    EffectDetails {
        amplifier: effect.amplifier,
        duration: effect.duration,
        ambient: effect.ambient,
        show_particles: effect.visible,
        show_icon: effect.show_icon,
        hidden_effect: effect
            .hidden
            .as_deref()
            .map(|hidden| Box::new(details_of(hidden))),
    }
}

/// 造一朵云；碰撞盒按半径。
///
/// Builds a cloud; the box follows the radius.
pub fn entity(position: Vec3, cloud: AreaEffectCloud) -> Entity {
    Entity::new(EntityKind::AreaEffectCloud(Box::new(cloud)), position)
}

/// `ThrownLingeringPotion.onHitAsPotion` 的云：半径 3、每用一次缩 0.5、持续 600 刻、
/// 等 10 刻，半径在寿命里均匀缩到 0，药水组件抄自瓶子。主人是活体才记。
///
/// The cloud of `ThrownLingeringPotion.onHitAsPotion`: radius 3, -0.5 per use, 600 ticks,
/// a 10-tick wait, shrinking evenly to 0, the components copied from the bottle. The owner
/// is kept only when living.
pub fn lingering(
    stack: &ItemStack,
    owner: Option<EntityUid>,
    owner_uuid: Option<[u8; 16]>,
) -> AreaEffectCloud {
    lingering_with_name(stack, owner, owner_uuid).0
}

pub(super) fn lingering_with_name(
    stack: &ItemStack,
    owner: Option<EntityUid>,
    owner_uuid: Option<[u8; 16]>,
) -> (AreaEffectCloud, Option<Tag>) {
    let mut cloud = AreaEffectCloud {
        owner,
        owner_uuid: owner.and(owner_uuid),
        ..AreaEffectCloud::default()
    };
    cloud.set_radius(3.0);
    cloud.radius_on_use = -0.5;
    cloud.duration = 600;
    cloud.wait_time = 10;
    cloud.radius_per_tick = -cloud.radius / cloud.duration as f32;
    let name = cloud.apply_item_components(stack);
    (cloud, name)
}

/// `Creeper.spawnLingeringCloud`：半径 2.5、每用一次缩 0.5、等 10 刻、持续 300 刻、
/// 时长倍率 0.25，苦力怕身上每个效果原样拷一份。
///
/// `Creeper.spawnLingeringCloud`: radius 2.5, -0.5 per use, a 10-tick wait, 300 ticks,
/// duration scale 0.25, and a copy of every active effect.
pub fn creeper(effects: &[EffectInstance]) -> AreaEffectCloud {
    let mut cloud = AreaEffectCloud::default();
    cloud.set_radius(2.5);
    cloud.radius_on_use = -0.5;
    cloud.wait_time = 10;
    cloud.duration = 300;
    cloud.potion_duration_scale = 0.25;
    cloud.radius_per_tick = -cloud.radius / cloud.duration as f32;
    for effect in effects {
        cloud.add_effect(effect);
    }
    cloud
}

/// `DragonSittingFlamingPhase.doServerTick` 第 10 刻喷出的云：主人是龙、半径 5、200 刻、
/// 龙息粒子、药效时长四分之一、瞬间伤害（0 级、0 刻）。
///
/// The cloud of the sitting dragon's flame.
pub(crate) fn spawn_dragon_flame(
    world: &mut World<'_>,
    dragon: EntityUid,
    dragon_uuid: [u8; 16],
    position: Vec3,
) {
    let mut cloud = AreaEffectCloud {
        owner: Some(dragon),
        owner_uuid: Some(dragon_uuid),
        custom_particle: Some(super::dragon_fireball::dragon_breath_particle()),
        duration: 200,
        potion_duration_scale: 0.25,
        dragon_flame: Some(dragon),
        ..AreaEffectCloud::default()
    };
    cloud.set_radius(5.0);
    cloud.add_effect(&EffectInstance::with_amplifier(
        mob_effect::INSTANT_DAMAGE,
        0,
        0,
    ));
    world.spawn_entity(entity(position, cloud));
}

/// `DragonSittingFlamingPhase.end`：`flame.discard()`。只查区域效果云类型索引并借读行。
///
/// `DragonSittingFlamingPhase.end`: discard the dragon's flame cloud via the
/// `AREA_EFFECT_CLOUD` type index without scanning or cloning unrelated entities.
pub(crate) fn discard_dragon_flame(world: &mut World<'_>, dragon: EntityUid) {
    let table = world.level().entities_table();
    let flames: Vec<EntityUid> = table
        .uids_of_type(mc_bamboo_data::registries::entity_type::AREA_EFFECT_CLOUD)
        .filter(|&uid| {
            table
                .row_of(uid)
                .and_then(|slot| table.row_at(slot))
                .is_some_and(|row| {
                    matches!(
                        &row.state.kind,
                        super::KindState::AreaEffectCloud(cloud) if cloud.dragon_flame == Some(dragon)
                    )
                })
        })
        .collect();
    for uid in flames {
        world.remove_entity(uid);
    }
}

/// 改半径，同时刷新碰撞盒（`onSyncedDataUpdated(DATA_RADIUS)` → `refreshDimensions`，
/// 位置不动）。
///
/// Changes the radius and refreshes the box, keeping the position.
fn set_radius(me: &mut Entity, radius: f32) {
    let EntityKind::AreaEffectCloud(cloud) = &mut me.kind else {
        return;
    };
    cloud.set_radius(radius);
    me.dimensions = cloud.dimensions();
}

/// `AreaEffectCloud.tick`：`Entity.tick`（`baseTick` 里只有掉出世界对云有影响），再
/// `serverTick` 到挂效果之前；挂效果要改别的实体，交给 [`Command::AreaEffectCloudApply`]。
///
/// `AreaEffectCloud.tick`: `Entity.tick` (only the void check of `baseTick` matters), then
/// `serverTick` up to the effect pass, which changes other entities and lands through
/// [`Command::AreaEffectCloudApply`].
pub(crate) fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    me.tick_base_fire(false);
    if me.position.y < f64::from(ctx.blocks().min_y() - 64) {
        me.discard();
        return;
    }
    let tick_count = me.tick_count;
    let EntityKind::AreaEffectCloud(cloud) = &mut me.kind else {
        return;
    };
    if cloud.duration != -1 && tick_count - cloud.wait_time >= cloud.duration {
        me.discard();
        return;
    }
    cloud.waiting = tick_count < cloud.wait_time;
    if cloud.waiting {
        return;
    }
    let mut radius = cloud.radius;
    if cloud.radius_per_tick != 0.0 {
        radius += cloud.radius_per_tick;
        if radius < MINIMAL_RADIUS {
            me.discard();
            return;
        }
        set_radius(me, radius);
    }
    if tick_count % 5 != 0 {
        return;
    }
    let EntityKind::AreaEffectCloud(cloud) = &mut me.kind else {
        return;
    };
    cloud.victims.retain(|&(_, until)| tick_count < until);
    if !cloud.has_effects() {
        cloud.victims.clear();
        return;
    }
    ctx.emit(Command::AreaEffectCloudApply, me);
}

/// 一个候选受害者：生物带上完整状态（`canBeAffected` 要看蜘蛛的变种），玩家只要位置。
///
/// One candidate victim: a mob with its full state (`canBeAffected` reads spider details),
/// a player with only its position.
enum Victim {
    Mob(EntityUid, Vec3),
    Player(EntityUid, Vec3),
}

/// [`Command::AreaEffectCloudApply`] 的落地：`serverTick` 里 `tickCount % 5 == 0` 的那段。
/// 玩家和生物按段及入段先后混排，缩到最小半径以下就停止。
///
/// Lands [`Command::AreaEffectCloudApply`]: the `tickCount % 5 == 0` pass of `serverTick`.
/// Visit players and mobs together in section entry order until the radius falls below the minimum.
pub(crate) fn apply(me: &mut Entity, world: &mut World<'_>) {
    let EntityKind::AreaEffectCloud(cloud) = &me.kind else {
        return;
    };
    let effects = cloud.effects();
    let area = me.bounding_box();
    let mut candidates = Vec::new();
    world
        .level()
        .for_each_entity_in_section_order(area, &mut |other| {
            if let KindPublic::Mob(mob) = &other.kind
                && !other.removed
                && mob.health > 0.0
                && mob.mob_type != super::mob::MobType::ArmorStand
            {
                let order = world.level().entities_table().section_order(other.uid);
                candidates.push((
                    (
                        super::store::home_section_key(other.position),
                        order,
                        other.uid,
                    ),
                    Victim::Mob(other.uid, other.position),
                ));
            }
        });
    // `getEntitiesOfClass(LivingEntity, box)` 缺省带 `NO_SPECTATORS`。
    // `getEntitiesOfClass(LivingEntity, box)` applies `NO_SPECTATORS` by default.
    world.level().for_each_player(&mut |player| {
        if player.alive
            && !player.spectator
            && super::minecart::player_bounds(player).intersects(area)
        {
            let order = world.level().player_section_order(player.uid);
            candidates.push((
                (
                    super::store::home_section_key(player.position),
                    order,
                    player.uid,
                ),
                Victim::Player(player.uid, player.position),
            ));
        }
    });
    if candidates.is_empty() {
        return;
    }
    let source = cloud_source(me, world);
    let owner = source
        .attacker
        .and_then(|uid| world.level().entity_public(uid));
    let mut radius = cloud.radius;
    candidates.sort_unstable_by_key(|(key, _)| *key);
    for (_, victim) in candidates {
        let (uid, position) = match victim {
            Victim::Mob(uid, position) | Victim::Player(uid, position) => (uid, position),
        };
        let EntityKind::AreaEffectCloud(cloud) = &me.kind else {
            return;
        };
        if cloud.victims.iter().any(|&(seen, _)| seen == uid) {
            continue;
        }
        let is_player = matches!(victim, Victim::Player(..));
        if !is_player {
            let Some(target) = world.entity(uid) else {
                continue;
            };
            let Some(mob) = target.kind.mob() else {
                continue;
            };
            let affectable = effects.iter().any(|effect| {
                super::mob::living::can_be_affected(mob.mob_type, effect.effect)
                    && super::mob::spider::can_be_affected(mob, effect.effect)
            });
            if !affectable {
                continue;
            }
        }
        let dx = position.x - me.position.x;
        let dz = position.z - me.position.z;
        if dx * dx + dz * dz > f64::from(radius * radius) {
            continue;
        }
        use super::hooks::{self, EntityEvent, Subject};
        let hooks = world.level().entity_hooks();
        if hooks.mask & hooks::CLOUD != 0
            && hooks.notify(
                Subject::of(me, me.kind.entity_type()),
                EntityEvent::Cloud(uid, radius),
            )
        {
            continue;
        }
        let until = me.tick_count + cloud.reapplication_delay;
        let (radius_on_use, duration_on_use) = (cloud.radius_on_use, cloud.duration_on_use);
        if let EntityKind::AreaEffectCloud(cloud) = &mut me.kind {
            cloud.victims.push((uid, until));
        }
        // 药水云自己是来源（`addEffect(..., this)`，不是主人）。
        // The cloud itself is the source (`addEffect(..., this)`, not the owner).
        let effect_source = super::mob::effects::EffectSource::of(me);
        for effect in &effects {
            apply_effect(
                world,
                uid,
                is_player,
                effect,
                source,
                owner.as_ref(),
                effect_source,
            );
        }
        if radius_on_use != 0.0 {
            radius += radius_on_use;
            if radius < MINIMAL_RADIUS {
                me.discard();
                return;
            }
            set_radius(me, radius);
        }
        if let EntityKind::AreaEffectCloud(cloud) = &mut me.kind
            && duration_on_use != 0
            && cloud.duration != -1
        {
            cloud.duration += duration_on_use;
            if cloud.duration <= 0 {
                me.discard();
                return;
            }
        }
    }
}

/// 一个效果落到一个受害者身上：瞬时效果走 `applyInstantaneousEffect(..., 0.5)`，其余
/// `addEffect(new MobEffectInstance(effect), this)`。
///
/// One effect on one victim: instantaneous effects through
/// `applyInstantaneousEffect(..., 0.5)`, the rest through `addEffect`.
fn apply_effect(
    world: &mut World<'_>,
    uid: EntityUid,
    is_player: bool,
    effect: &EffectInstance,
    source: DamageSource,
    owner: Option<&super::EntityPublic>,
    effect_source: super::mob::effects::EffectSource,
) {
    if effect.effect == mob_effect::INSTANT_HEALTH || effect.effect == mob_effect::INSTANT_DAMAGE {
        if is_player {
            super::splash_potion::apply_to_player(
                world,
                uid,
                effect,
                (0.5, 1.0),
                source,
                owner,
                effect_source,
            );
        } else {
            let inverted = world.entity(uid).is_some_and(|entity| {
                entity
                    .kind
                    .mob()
                    .is_some_and(|mob| mob.mob_type.is_inverted_heal_and_harm())
            });
            super::splash_potion::apply_to_mob(world, uid, inverted, effect, 0.5, 1.0, source);
        }
        return;
    }
    if super::mob::effects::is_instantaneous(effect.effect) {
        // 饱和：只对玩家有用。
        // Saturation only matters for players.
        if is_player {
            world.instant_player_effect(uid, effect.effect, effect.amplifier);
        }
        return;
    }
    if is_player {
        world.give_player_effect_from(uid, effect.clone(), Some(effect_source));
    } else {
        world.give_mob_effect(uid, effect.clone());
    }
}

/// `damageSources().indirectMagic(this, getOwner())`：直接来源是云，击退方向按云的位置。
///
/// `damageSources().indirectMagic(this, getOwner())`: the cloud is the direct source and
/// knockback points away from its position.
fn cloud_source(me: &Entity, world: &World<'_>) -> DamageSource {
    let EntityKind::AreaEffectCloud(cloud) = &me.kind else {
        return DamageSource::environment(DamageKind::IndirectMagic);
    };
    let owner_mob = cloud.owner.and_then(|uid| world.level().entity_public(uid));
    let mut owner_player = None;
    if let Some(uid) = cloud.owner {
        world.level().for_each_player(&mut |player| {
            if player.uid == uid {
                owner_player = Some(*player);
            }
        });
    }
    DamageSource {
        attacker: owner_mob
            .as_ref()
            .map(|owner| owner.uid)
            .or(owner_player.map(|player| player.uid)),
        direct: Some(me.id),
        attacker_is_player: owner_player.is_some(),
        creative_player: owner_player.is_some_and(|player| player.creative),
        position: Some(me.position),
        projectile_motion: None,
        attacker_uuid: cloud.owner_uuid,
        attacker_may_build: true,
        scale_when_non_player: owner_mob
            .as_ref()
            .is_some_and(|owner| matches!(owner.kind, KindPublic::Mob(_))),
        ..DamageSource::environment(DamageKind::IndirectMagic)
    }
}

#[cfg(test)]
mod tests;
