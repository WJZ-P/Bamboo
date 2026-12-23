//! 生物的生成入口：`/summon`（官方 `SummonCommand.createEntity`）和刷怪蛋
//! （`SpawnEggItem.useOn` → `EntityType.spawn`），以及两者共用的 `finalizeSpawn`。
//!
//! 随机数的来源和先后照官方：构造函数里的 UUID 和朝向取实体自己的随机源
//! （[`crate::EntityStore::prepare`]），`finalizeSpawn` 和刷怪蛋的朝向取世界随机源。
//! 不做自然刷怪。
//!
//! Mob spawn entry points: `/summon` and spawn eggs, plus the shared
//! `finalizeSpawn`. Random draws follow vanilla: constructor draws come from the
//! entity's own random, `finalizeSpawn` and the egg facing from the level random.

use mc_bamboo_core::{Axis, BlockPos, Vec3, mth};
use mc_bamboo_data::registries::attribute;
use mc_bamboo_nbt::Tag;

use super::{
    MobType,
    attributes::{Modifier, Operation},
    living, nbt,
};
use crate::{
    entity::{Entity, EntityUid, ctx::BlockView, physics},
    random::RandomSource,
    shape::{Aabb, CollisionContext},
    world::World,
};

mod offspring;
pub(crate) use offspring::spawn_from_egg;

/// 官方 `EntitySpawnReason` 里牛用得到的几种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnReason {
    /// 受伤的僵尸呼叫的增援。 / Reinforcement called by an injured zombie.
    Reinforcement,
    Command,
    SpawnItemUse,
    Breeding,
    /// `EntitySpawnReason.NATURAL`：自然生成。
    Natural,
    /// `EntitySpawnReason.BUCKET`：从桶里放出来。
    ///
    /// `EntitySpawnReason.BUCKET`: placed from a bucket.
    Bucket,
    /// `EntitySpawnReason.PATROL`：`PatrolSpawner` 刷出来的巡逻队。
    ///
    /// `EntitySpawnReason.PATROL`: a patrol from `PatrolSpawner`.
    Patrol,
    /// `EntitySpawnReason.EVENT`：`WanderingTraderSpawner` 刷出来的商人和行商羊驼。
    ///
    /// `EntitySpawnReason.EVENT`: traders and llamas from `WanderingTraderSpawner`.
    Event,
    /// `EntitySpawnReason.STRUCTURE`：结构生成。
    ///
    /// `EntitySpawnReason.STRUCTURE`: structure spawning.
    Structure,
    /// `EntitySpawnReason.JOCKEY`：蜘蛛骑士 / 鸡骑士的坐骑或骑手。
    ///
    /// `EntitySpawnReason.JOCKEY`: a spider/chicken jockey's mount or rider.
    Jockey,
    /// `EntitySpawnReason.CONVERSION`：生物转化出来的新实体。
    ///
    /// `EntitySpawnReason.CONVERSION`: the new entity of a mob conversion.
    Conversion,
    /// `EntitySpawnReason.SPAWNER`：刷怪笼（`BaseSpawner`）生成的实体。
    ///
    /// `EntitySpawnReason.SPAWNER`: an entity spawned by a mob spawner
    /// (`BaseSpawner`).
    Spawner,
    /// `EntitySpawnReason.DISPENSER`：发射器里的刷怪蛋。
    ///
    /// `EntitySpawnReason.DISPENSER`: a spawn egg fired by a dispenser.
    Dispenser,
    /// `EntitySpawnReason.TRIAL_SPAWNER`：试炼刷怪笼。
    ///
    /// `EntitySpawnReason.TRIAL_SPAWNER`: a trial spawner.
    TrialSpawner,
    /// `EntitySpawnReason.TRIGGERED`：附魔 `summon_entity` 这类效果。
    ///
    /// `EntitySpawnReason.TRIGGERED`: effects such as enchantment `summon_entity`.
    Triggered,
}

impl From<SpawnReason> for crate::entity::hooks::SpawnReason {
    fn from(value: SpawnReason) -> Self {
        match value {
            SpawnReason::Reinforcement | SpawnReason::Jockey => Self::Summon,
            SpawnReason::Command => Self::Command,
            SpawnReason::SpawnItemUse | SpawnReason::Dispenser => Self::SpawnEgg,
            SpawnReason::Breeding => Self::Breeding,
            SpawnReason::Natural
            | SpawnReason::Patrol
            | SpawnReason::Event
            | SpawnReason::Structure => Self::Natural,
            SpawnReason::Spawner | SpawnReason::TrialSpawner => Self::Spawner,
            SpawnReason::Conversion => Self::Conversion,
            SpawnReason::Bucket | SpawnReason::Triggered => Self::Other,
        }
    }
}
/// `/summon` 失败的原因，对应官方的四条错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummonError {
    /// `commands.summon.invalidPosition`。
    InvalidPosition,
    /// `commands.summon.failed`：NBT 读不进去。
    Failed(String),
    /// `commands.summon.failed.uuid`。
    DuplicateUuid,
    /// `commands.summon.failed.peaceful`。
    Peaceful,
}

/// `AgeableMob.AgeableMobGroupData`：一组自然生成的动物共享的组计数和幼年概率。
///
/// `AgeableMob.AgeableMobGroupData`: the group counter and baby odds shared by one
/// naturally spawned group of animals.
#[derive(Debug, Clone, Copy)]
pub struct AgeableGroupData {
    pub group_size: i32,
    pub should_spawn_baby: bool,
    pub baby_spawn_chance: f32,
}

impl AgeableGroupData {
    /// `new AgeableMobGroupData(babySpawnChance)`：会生幼崽，组里还没有成员。
    ///
    /// `new AgeableMobGroupData(babySpawnChance)`: babies allowed, no members yet.
    pub(super) fn new(baby_spawn_chance: f32) -> Self {
        Self {
            group_size: 0,
            should_spawn_baby: true,
            baby_spawn_chance,
        }
    }

    /// `AgeableMob.finalizeSpawn`：仅从第二只开始抽幼崽概率。
    ///
    /// `AgeableMob.finalizeSpawn`: roll for a baby only from the second member onward.
    pub(super) fn roll_baby(&mut self, random: &dyn RandomSource) -> bool {
        let baby = self.should_spawn_baby
            && self.group_size > 0
            && random.next_float() <= self.baby_spawn_chance;
        self.group_size += 1;
        baby
    }

    /// `AbstractVillager.finalizeSpawn` 的缺省组数据：`new AgeableMobGroupData(false)`。
    ///
    /// The default group data of `AbstractVillager.finalizeSpawn`:
    /// `new AgeableMobGroupData(false)`.
    fn without_babies() -> Self {
        Self {
            group_size: 0,
            should_spawn_baby: false,
            baby_spawn_chance: 0.0,
        }
    }
}

/// 自然生成的组数据（`SpawnGroupData`）：动物的 `AgeableMobGroupData` 和僵尸的
/// `ZombieGroupData`。
///
/// Spawn-group data (`SpawnGroupData`): `AgeableMobGroupData` for animals and
/// `ZombieGroupData` for zombies.
#[derive(Debug, Clone, Copy)]
pub enum SpawnGroup {
    Ageable(AgeableGroupData),
    /// `Horse.HorseGroupData`：同组共享的毛色编号。
    ///
    /// `Horse.HorseGroupData`: the coat id shared by the group.
    Horse(AgeableGroupData, i32),
    /// `Llama.LlamaGroupData`：同组共享的毛色编号。
    ///
    /// `Llama.LlamaGroupData`: the colour id shared by the group.
    Llama(AgeableGroupData, i32),
    Zombie(super::zombie_spawn::ZombieGroupData),
    /// `Husk.HuskGroupData`：僵尸组数据加「这一组已经试过骆驼尸壳」。
    ///
    /// `Husk.HuskGroupData`: zombie group data plus "this group already tried
    /// to spawn a camel husk".
    Husk {
        zombie: super::zombie_spawn::ZombieGroupData,
        tried_to_spawn_camel_husk: bool,
    },
    Spider(SpiderGroupData),
    /// 鱼群共享领头鱼；热带鱼还共享花纹。
    ///
    /// Schooling fish share a leader; tropical fish also share a variant.
    FishSchool {
        leader: crate::entity::EntityUid,
        variant: Option<i32>,
    },
    /// 兔子、狐狸、狼：组大小加共享的品种。
    ///
    /// Rabbits, foxes and wolves: the group size plus the shared variant.
    Wild(super::wild_spawn::WildGroup),
    /// `Axolotl.AxolotlGroupData`：组计数加两个共享的常见花色编号。
    ///
    /// `Axolotl.AxolotlGroupData`: the group counter plus two shared common variant ids.
    Axolotl {
        types: [i32; 2],
        group_size: i32,
    },
}

/// `Spider.SpiderEffectsGroupData`：同一组蜘蛛共享的药水效果。
///
/// `Spider.SpiderEffectsGroupData`: the potion effect shared by one spider group.
#[derive(Debug, Clone, Copy)]
pub struct SpiderGroupData {
    pub effect: Option<i32>,
}

/// `Mob.RANDOM_SPAWN_BONUS_ID`。
pub(super) const RANDOM_SPAWN_BONUS: &str = "minecraft:random_spawn_bonus";

/// 骑士的坐骑/骑手请求：`finalizeSpawn` 里排队，生成入口把它落地。
/// `rider_is_vehicle` 表示新生成的是坐骑、已有的 `entity` 是骑手（鸡骑士），
/// 否则新生成的是骑手（蜘蛛骑士）。
///
/// A deferred jockey request from `finalizeSpawn`. `rider_is_vehicle` means the
/// newly spawned entity is the mount (chicken jockey); otherwise it is the rider
/// (spider jockey).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JockeyRequest {
    pub kind: MobType,
    pub position: Vec3,
    pub yaw: f32,
    pub rider_is_vehicle: bool,
    /// 官方把父实体的 `EntitySpawnReason` 原样传给坐骑的 `finalizeSpawn`；
    /// 空表示沿用 `JOCKEY`（鸡骑士 / 蜘蛛骑士）。
    ///
    /// Vanilla passes the parent's `EntitySpawnReason` into the mount's
    /// `finalizeSpawn`; `None` keeps `JOCKEY` for chicken / spider jockeys.
    pub reason: Option<SpawnReason>,
    /// `STRUCTURE` 原因的僵尸鹦鹉螺坐骑要标成持久。
    ///
    /// A `STRUCTURE` zombie-nautilus mount is marked persistent.
    pub persistent: bool,
}

/// `Level.isInSpawnableBounds`：竖直 `[-2e7, 2e7)`，水平绝对值小于 3e7。
pub fn is_in_spawnable_bounds(pos: BlockPos) -> bool {
    (-20_000_000..20_000_000).contains(&pos.y)
        && (-30_000_000..30_000_000).contains(&pos.x)
        && (-30_000_000..30_000_000).contains(&pos.z)
}

/// `SummonCommand.createEntity` 加 `tryAddFreshEntityWithPassengers`，只认牛。
/// `nbt` 为 `None` 时（命令没带 NBT）跑 `finalizeSpawn`；带了 NBT 就不跑，和官方一样。
///
/// `/summon` for a cow. Without NBT `finalizeSpawn` runs; with NBT it does not.
pub fn summon_cow(
    world: &mut World,
    pos: Vec3,
    nbt: Option<&Tag>,
) -> Result<EntityUid, SummonError> {
    summon_mob(world, MobType::Cow, pos, nbt)
}

/// `/summon`：按实体类型构造、读 NBT、`snapTo`，不带 NBT 时跑 `finalizeSpawn`。
pub fn summon_mob(
    world: &mut World,
    kind: MobType,
    pos: Vec3,
    nbt: Option<&Tag>,
) -> Result<EntityUid, SummonError> {
    if !is_in_spawnable_bounds(BlockPos::containing(pos)) {
        return Err(SummonError::InvalidPosition);
    }
    let randomize = nbt.is_none();
    let mut entries = match nbt {
        Some(Tag::Compound(entries)) => entries.clone(),
        _ => Vec::new(),
    };
    entries.retain(|(key, _)| key != "id");
    entries.push(("id".to_owned(), Tag::String(kind.name().to_owned())));
    let tag = Tag::Compound(entries);
    // 构造（ID、种子、UUID、朝向）→ `load` → `snapTo(pos, yRot, xRot)`。
    // Construct, load, then snap to the target with the loaded rotation.
    let mut entity = prepare_summoned_mob(world, kind, pos, &tag)?;
    if randomize {
        finalize_spawn(world, kind, &mut entity, SpawnReason::Command);
    }
    let uuid = entity.uuid;
    if world.has_mob_uuid(&uuid) {
        return Err(SummonError::DuplicateUuid);
    }
    let uid =
        world.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Command);
    if uid < 0 {
        return Err(SummonError::Failed("Entity admission refused".into()));
    }
    world.finish_jockeys(uid);
    Ok(uid)
}

fn prepare_summoned_mob(
    world: &mut World,
    kind: MobType,
    pos: Vec3,
    tag: &Tag,
) -> Result<Entity, SummonError> {
    let mut entity = world.prepare_entity(Entity::by_mob_type(kind, Vec3::default()));
    nbt::load_into(&mut entity, tag).map_err(|error| SummonError::Failed(error.0))?;
    world.restore_loaded_anger(&mut entity);
    let x_rot = entity.kind.mob().map_or(0.0, |mob| mob.x_rot);
    let y_rot = entity.y_rot;
    snap_to(&mut entity, pos, y_rot, x_rot);
    Ok(entity)
}

/// 已完成构造和 UUID 检查、尚未加入世界的召唤树。
/// A constructed summon tree with validated identities, before world insertion.
pub struct SummonTree {
    root: EntityUid,
    members: Vec<(Entity, bool)>,
    displays: Vec<(usize, Vec3)>,
}

impl SummonTree {
    /// 根实体的 UUID，丢弃的空物品同样有身份。 / Root UUID, including discarded empty items.
    pub fn root_uuid(&self) -> [u8; 16] {
        self.members[0].0.uuid
    }

    /// 用各展示实体读档时的位置求值；解析后的文字随首次同步一起发出。
    /// Resolve at each display's load position before its initial tracker snapshot.
    pub fn resolve_displays(&mut self, mut resolve: impl FnMut(&mut crate::entity::EntityRow)) {
        for &(index, load_pos) in &self.displays {
            let entity = &mut self.members[index].0;
            let mut row = entity.clone().split();
            row.public.position = load_pos;
            resolve(&mut row);
            row.public.position = entity.position;
            *entity = row.into_entity();
        }
    }

    /// 按根优先的顺序把整棵树加入世界。
    /// Insert the tree into the world in root-first order.
    pub fn add_to_world(self, world: &mut World) -> Result<EntityUid, SummonError> {
        self.add_with_reason(world, crate::entity::hooks::SpawnReason::Command)
    }

    /// 按调用者给出的原因加入整棵树。 / Admit the tree under its caller's spawn reason.
    pub fn add_with_reason(
        self,
        world: &mut World,
        reason: crate::entity::hooks::SpawnReason,
    ) -> Result<EntityUid, SummonError> {
        let hooks = world.level().entity_hooks();
        if hooks.mask & crate::entity::hooks::SPAWN != 0
            && self.members.iter().any(|(e, fresh)| {
                *fresh
                    && !e.removed
                    && hooks.notify(
                        crate::entity::hooks::Subject::of(e, e.kind.entity_type()),
                        crate::entity::hooks::EntityEvent::Spawn(reason),
                    )
            })
        {
            world.cancel_jockeys();
            return Err(SummonError::Failed("Entity admission refused".into()));
        }
        let members = self
            .members
            .iter()
            .filter(|(_, fresh)| *fresh)
            .map(|(e, _)| {
                (
                    e.uuid,
                    (!e.removed).then(|| crate::entity::identity::Claim::entity(e)),
                )
            })
            .collect();
        if !world.level().entities_table().claim_tree(members) {
            return Err(SummonError::DuplicateUuid);
        }
        for (mut entity, fresh) in self.members {
            if fresh && !entity.removed {
                entity.uuid_reserved = true;
                world.add_prepared_entity(entity);
            }
        }
        world.finish_jockeys(self.root);
        Ok(self.root)
    }
}

/// 命令召唤树。所有可挂载的成员先构造、定位、检查 UUID，再一起加入世界。
/// Build and position supported passengers and check their identities before adding the tree.
pub fn prepare_summon(
    world: &mut World,
    name: &str,
    pos: Vec3,
    nbt: Option<&Tag>,
) -> Result<SummonTree, SummonError> {
    if !is_in_spawnable_bounds(BlockPos::containing(pos)) {
        return Err(SummonError::InvalidPosition);
    }
    if world.difficulty_id() == 0
        && MobType::by_name(name).is_some_and(|kind| !kind.allowed_in_peaceful())
    {
        return Err(SummonError::Peaceful);
    }
    prepare_tree(world, name, pos, nbt, None, SpawnReason::Command)
}

/// 根实体已通过刷怪检查。只有带乘客的标签才构造整棵树、一起检查 UUID。
///
/// The root has passed the spawner checks. Only build and validate a tree for passengers.
pub(crate) fn add_spawner_entity(
    world: &mut World,
    entity: Entity,
    tag: &Tag,
    reason: SpawnReason,
) -> EntityUid {
    use crate::archive::tag::{field, string_or};
    if matches!(tag, Tag::Compound(entries) if entries.len() == 1)
        || !matches!(field(tag, "Passengers"), Some(Tag::List(children)) if !children.is_empty())
    {
        return world.add_prepared_entity_with_reason(entity, reason.into());
    }
    let Some(name) = string_or(tag, "id") else {
        return -1;
    };
    prepare_tree(
        world,
        name,
        entity.position,
        Some(tag),
        Some(entity),
        reason,
    )
    .and_then(|tree| tree.add_with_reason(world, reason.into()))
    .unwrap_or(-1)
}

fn prepare_tree(
    world: &mut World,
    name: &str,
    pos: Vec3,
    nbt: Option<&Tag>,
    mut prepared_root: Option<Entity>,
    reason: SpawnReason,
) -> Result<SummonTree, SummonError> {
    use crate::archive::{entity::prepare_nonmob, tag};
    let empty = Tag::Compound(Vec::new());
    let mut pending = vec![(None::<usize>, name, nbt.unwrap_or(&empty), true)];
    let mut built: Vec<(Entity, bool)> = Vec::new();
    let mut displays = Vec::new();
    let mut identities = std::collections::HashSet::new();
    while let Some((parent, name, input, attached)) = pending.pop() {
        let mut entity = if let Some(root) = prepared_root.take() {
            root
        } else {
            let name = if name.contains(':') {
                std::borrow::Cow::Borrowed(name)
            } else {
                std::borrow::Cow::Owned(format!("minecraft:{name}"))
            };
            let Tag::Compound(fields) = input else {
                continue;
            };
            let mut single: Vec<_> = fields
                .iter()
                .filter(|(k, _)| k != "Passengers" && k != "id")
                .cloned()
                .collect();
            single.push(("id".into(), Tag::String(name.to_string())));
            let tag = Tag::Compound(single);
            let result = if let Some(kind) = MobType::by_name(&name) {
                prepare_summoned_mob(world, kind, pos, &tag).map(Some)
            } else {
                prepare_nonmob(world, &tag, pos).map_err(|e| SummonError::Failed(e.0))
            };
            match result {
                Ok(Some(e)) => e,
                _ if parent.is_some() => continue,
                Err(error) => return Err(error),
                _ => return Err(SummonError::Failed(name.into_owned())),
            }
        };
        // 试炼刷怪笼对每个乘客重新抽朝向，普通刷怪笼保留其 Rotation。
        // Trial spawners roll a yaw for every passenger. Ordinary spawners keep Rotation.
        if parent.is_some() && reason == SpawnReason::TrialSpawner {
            snap_to(&mut entity, pos, world.random().next_float() * 360.0, 0.0);
        }
        if parent.is_none()
            && nbt.is_none()
            && let Some(kind) = entity.kind.mob().map(|m| m.mob_type)
        {
            finalize_spawn(world, kind, &mut entity, SpawnReason::Command);
        }
        let fresh = attached && identities.insert(entity.uuid);
        if let Some(parent) = parent {
            let (vehicle, present) = &mut built[parent];
            if fresh
                && *present
                && !world.level().entity_hooks().rejects_ride(
                    || crate::entity::hooks::Subject::of(&entity, entity.kind.entity_type()),
                    entity.id,
                    vehicle.id,
                    true,
                    crate::entity::hooks::RideReason::Voluntary,
                )
            {
                vehicle.passengers.push(entity.id);
                entity.vehicle = Some(vehicle.id);
            }
        }
        if let Some(Tag::List(children)) = tag::field(input, "Passengers") {
            // 子树先构造，再由 startRiding 判断能否挂到父实体。
            // Construct each subtree before startRiding determines whether it remains attached.
            let mountable =
                attached && crate::entity::riding::accepts_passengers(entity.kind.entity_type());
            for child in children.iter().rev() {
                if let Some(id) = tag::string_or(child, "id") {
                    pending.push((Some(built.len()), id, child, mountable));
                }
            }
        }
        if let Some(decor) = entity.decor_data()
            && matches!(&decor.kind, crate::entity::decor::DecorKind::Text { text, .. } if text.needs_resolution)
        {
            displays.push((
                built.len(),
                crate::archive::entity::saved_position(input).unwrap_or_default(),
            ));
        }
        built.push((entity, fresh));
    }
    // 官方 `tryAddFreshEntityWithPassengers` 先问整个维度（`knownUuids`）再加，别的岛上的也算。
    // Vanilla `tryAddFreshEntityWithPassengers` asks the whole dimension (`knownUuids`) before
    // adding anything, so entities on other islands count too.
    if identities.iter().any(|uuid| world.has_mob_uuid(uuid))
        || world
            .player_views()
            .iter()
            .any(|p| p.uuid.is_some_and(|uuid| identities.contains(&uuid)))
    {
        return Err(SummonError::DuplicateUuid);
    }
    let root = built
        .first()
        .ok_or_else(|| SummonError::Failed(name.to_owned()))?
        .0
        .id;
    Ok(SummonTree {
        root,
        members: built,
        displays,
    })
}

/// `SpawnEggItem.useOn` 走到 `EntityType.spawn(level, stack, player, pos, SPAWN_ITEM_USE,
/// true, offset_more)`：在 `pos` 方块的中心放一头牛，朝向随机，然后叫一声。
/// `stack` 是刷怪蛋物品的组件（名字、`custom_data`、品种组件）。返回生成的 ID。
///
/// A spawn egg used on a block: a cow centred on `pos`, random facing, then the
/// ambient sound. Returns the new id.
pub fn spawn_cow_from_egg(
    world: &mut World,
    pos: BlockPos,
    offset_more: bool,
    stack: Option<StackComponents<'_>>,
) -> EntityUid {
    spawn_egg(world, MobType::Cow, pos, true, offset_more, stack)
}

/// `SpawnEggItem.useOn`：按刷怪蛋对应的实体类型生成。`should_offset_y` 和 `offset_more`
/// 由调用方按官方的两条路径给：`useOn` 是 `(true, 点上面时为真)`，对着水面 `use` 是
/// `(false, false)`。
///
/// `SpawnEggItem.useOn`: spawn by the egg's entity type. The caller passes vanilla's
/// `shouldOffsetY` / `shouldOffsetYMore` pair: `(true, clicked-face-up)` from `useOn`,
/// `(false, false)` from `use` against a water surface.
pub fn spawn_egg(
    world: &mut World,
    kind: MobType,
    pos: BlockPos,
    should_offset_y: bool,
    offset_more: bool,
    stack: Option<StackComponents<'_>>,
) -> EntityUid {
    spawn_egg_with(
        world,
        kind,
        pos,
        should_offset_y,
        offset_more,
        stack,
        SpawnReason::SpawnItemUse,
        None,
    )
}

/// 玩家手里的刷怪蛋：和 [`spawn_egg`] 一样，另外套上物品名字；`entity_data` 有条目时
/// 照 `TypedEntityData.loadInto` 合进去。
///
/// A spawn egg in a player's hand: as [`spawn_egg`], plus the item's name and, when the
/// `entity_data` has entries, the `TypedEntityData.loadInto` round trip.
pub fn spawn_item_use_egg(
    world: &mut World,
    kind: MobType,
    pos: BlockPos,
    should_offset_y: bool,
    offset_more: bool,
    stack: Option<StackComponents<'_>>,
    entity_data: Option<&[(String, Tag)]>,
) -> EntityUid {
    spawn_egg_with(
        world,
        kind,
        pos,
        should_offset_y,
        offset_more,
        stack,
        SpawnReason::SpawnItemUse,
        entity_data,
    )
}

/// 刷怪蛋物品的组件：物品 ID 和它的补丁，按 `defaults::resolve` 读（补丁优先，再看物品
/// 默认组件）。`appendComponentsConfig` 用它套名字、`custom_data` 和品种组件。
///
/// The spawn egg's components: the item id and its patch, read through `defaults::resolve`
/// (patch first, then the item defaults). `appendComponentsConfig` takes the name,
/// `custom_data` and variant components from it.
#[derive(Clone, Copy)]
pub struct StackComponents<'a> {
    pub item: i32,
    pub patch: &'a mc_bamboo_protocol::components::ComponentPatch,
}

/// `SpawnEggItemBehavior` 的发射器入口：和 [`spawn_egg`] 共用 `EntityType.spawn` 的
/// 构造、落点、朝向和 `finalizeSpawn`，再补上 `DISPENSER` 原因与 `ENTITY_DATA`。
///
/// `entity_data` 是 `TypedEntityData.loadInto` 的 `saveWithoutId` → 合并 → `load`；
/// 类型不符时官方整步跳过，这里由调用方保证类型一致。
///
/// The dispenser entry of `SpawnEggItemBehavior`: shares `EntityType.spawn`'s
/// construction, position, facing and `finalizeSpawn` with [`spawn_egg`], then adds the
/// `DISPENSER` reason and the `ENTITY_DATA` round trip.
pub fn spawn_dispenser_egg(
    world: &mut World,
    kind: MobType,
    pos: BlockPos,
    should_offset_y: bool,
    stack: StackComponents<'_>,
    entity_data: &[(String, Tag)],
) -> EntityUid {
    spawn_egg_with(
        world,
        kind,
        pos,
        should_offset_y,
        false,
        Some(stack),
        SpawnReason::Dispenser,
        Some(entity_data),
    )
}

/// `EntityType.spawn(level, pos, reason)`：不往下落（`shouldOffsetY` 假），摆在格子中心、
/// 随机朝向，`finalizeSpawn` 之后加进世界（连同骑手 / 坐骑）。
///
/// `EntityType.spawn(level, pos, reason)`: no drop (`shouldOffsetY` false),
/// centred in the cell with a random yaw, added after `finalizeSpawn` with
/// its jockey parts.
pub fn spawn_type_at(
    world: &mut World,
    kind: MobType,
    pos: BlockPos,
    reason: SpawnReason,
) -> EntityUid {
    spawn_egg_with(world, kind, pos, false, false, None, reason, None)
}

#[expect(
    clippy::too_many_arguments,
    reason = "官方 EntityType.spawn 的参数就是这几个"
)]
fn spawn_egg_with(
    world: &mut World,
    kind: MobType,
    pos: BlockPos,
    should_offset_y: bool,
    offset_more: bool,
    stack: Option<StackComponents<'_>>,
    reason: SpawnReason,
    entity_data: Option<&[(String, Tag)]>,
) -> EntityUid {
    let mut entity = world.prepare_entity(Entity::by_mob_type(kind, Vec3::default()));
    // `shouldOffsetY`：先摆到上一格，再按碰撞算往下落多少。关掉时实体直接落在
    // `pos.y`（对着水面用的那条路径），没有这一格的下落扫描。
    // With `shouldOffsetY` the entity is first put one block up and dropped onto
    // the collisions; the water-surface path places it directly at `pos.y`.
    let centre = Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y + 1),
        f64::from(pos.z) + 0.5,
    );
    entity.position = centre;
    let offset = if should_offset_y {
        spawn_y_offset(&*world, pos, offset_more, entity.bounding_box())
    } else {
        0.0
    };
    place_and_finalize(
        world,
        kind,
        &mut entity,
        Vec3::new(centre.x, f64::from(pos.y) + offset, centre.z),
        reason,
    );
    let is_mob = kind.is_mob_class();
    // `appendComponentsConfig` → `applyComponentsFromItemStack`：刷怪蛋的名字、
    // `custom_data` 和这一类认的品种 / 颜色 / 大小组件，在 `finalizeSpawn` 之后套上。
    // `appendComponentsConfig` → `applyComponentsFromItemStack`: the egg's name,
    // `custom_data` and this kind's variant / colour / size components, after
    // `finalizeSpawn`.
    if let Some(stack) = stack {
        let resolve = |component| {
            mc_bamboo_protocol::components::defaults::resolve(stack.item, stack.patch, component)
        };
        entity.with_mob(|_, mob| offspring::apply_components(mob, &resolve));
    }
    // `TypedEntityData.loadInto`：`saveWithoutId` → `merge(ENTITY_DATA)` → `load`，
    // `setHealth` 把血量夹到 `finalizeSpawn` 之后的最大血量（马科的最大血量是随机的）。
    // 官方在 `load` 之后恢复 UUID，这里读档不会改变 UUID。
    //
    // `TypedEntityData.loadInto`: save, merge `ENTITY_DATA`, load. `Health` is
    // clamped to the post-`finalizeSpawn` maximum (random for equines).
    if let Some(data) = entity_data {
        let uuid = entity.uuid;
        let mut entries = match nbt::write_mob(&entity.clone().split()) {
            Ok(Tag::Compound(entries)) => entries,
            _ => Vec::new(),
        };
        for (key, value) in data {
            if let Some(slot) = entries.iter_mut().find(|(name, _)| name == key) {
                slot.1 = value.clone();
            } else {
                entries.push((key.clone(), value.clone()));
            }
        }
        let _ = nbt::load_into(&mut entity, &Tag::Compound(entries));
        world.restore_loaded_anger(&mut entity);
        entity.set_uuid(uuid);
    }
    // 手里的刷怪蛋也带着缺省的 `entity_data`（只有 `id`），官方同样走一遍 `loadInto`，
    // `setHealth` 把血量夹到 `finalizeSpawn` 之后的最大血量。两条路径都要夹。
    //
    // A hand-held egg also carries the default `entity_data` (just `id`), so vanilla runs
    // `loadInto` too and `setHealth` clamps to the post-`finalizeSpawn` maximum. Clamp on
    // both paths.
    entity.with_mob(|_, mob| living::clamp_health(mob));
    let uid = world.add_prepared_entity_with_reason(entity, reason.into());
    if uid < 0 {
        return uid;
    }
    world.finish_jockeys(uid);
    if !is_mob {
        return uid;
    }
    // `Mob.playAmbientSound`：放进世界之后叫一声，用生物自己的随机源取音高。
    if kind == MobType::Fox {
        // `Fox.playAmbientSound` 要看天色和 16 格内的玩家，先在世界里取好。
        // `Fox.playAmbientSound` reads the sky and nearby players, gathered first.
        let bright = crate::entity::ctx::BlockView::is_bright_outside(&*world);
        let mut players = Vec::new();
        crate::entity::ctx::BlockView::for_each_player(&*world, &mut |player| {
            players.push(*player)
        });
        world.with_entity_mut(uid, &mut |entity| {
            entity
                .with_mob(|me, mob| super::fox::play_ambient_sound_with(me, mob, bright, &players));
        });
        return uid;
    }
    if matches!(kind, MobType::Hoglin | MobType::Zoglin) {
        // 疣猪兽的叫声看所在维度会不会僵尸化（`isConverting`），先从世界读好。
        // The hoglin's voice depends on whether the dimension zombifies it (`isConverting`),
        // read from the world first.
        let zombify = crate::entity::ctx::BlockView::dimension(&*world)
            .attributes
            .piglins_zombify;
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_mob(|me, mob| super::hoglin::play_ambient_sound(me, mob, zombify));
        });
        return uid;
    }
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_mob(living::play_ambient_sound);
    });
    uid
}

/// `EntityType.getYOffset`：脚下那一格（`offset_more` 时再往下一格）的碰撞形状，
/// 让站在上一格的实体沿 Y 往下扫 1（或 2）格。
pub(crate) fn spawn_y_offset(
    view: &dyn BlockView,
    pos: BlockPos,
    offset_more: bool,
    moving: Aabb,
) -> f64 {
    let min_y = if offset_more {
        f64::from(pos.y) - 1.0
    } else {
        f64::from(pos.y)
    };
    let area = Aabb::new(
        f64::from(pos.x),
        min_y,
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y + 1),
        f64::from(pos.z + 1),
    );
    let boxes: Vec<Aabb> = view
        .block_collisions(area, CollisionContext::Empty)
        .into_iter()
        .flat_map(|(_, boxes)| boxes)
        .collect();
    let distance = if offset_more { -2.0 } else { -1.0 };
    1.0 + physics::collide_along(Axis::Y, moving, &boxes, distance)
}

/// `EntityType.create` 在落点确定后用世界随机源给朝向，再初始化生物。
/// After placement, `EntityType.create` draws the yaw from the level and initializes the mob.
pub(crate) fn place_and_finalize(
    world: &mut World,
    kind: MobType,
    entity: &mut Entity,
    position: Vec3,
    reason: SpawnReason,
) {
    let yaw = mth::wrap_degrees(world.random().next_float() * 360.0);
    snap_to(entity, position, yaw, 0.0);
    // `EntityType.create` 只对 `Mob` 设头和身体的朝向、跑 `finalizeSpawn`；盔甲架和
    // 假人是 `LivingEntity`，都跳过。
    // `EntityType.create` only sets the head / body yaw and runs `finalizeSpawn` for a
    // `Mob`; armour stands and mannequins are plain `LivingEntity`s and skip both.
    if kind.is_mob_class() {
        entity.with_mob(|me, mob| {
            mob.y_head_rot = me.y_rot;
            mob.y_body_rot = me.y_rot;
        });
        finalize_spawn(world, kind, entity, reason);
    }
}

/// `Entity.snapTo(x, y, z, yRot, xRot)`：位置、朝向、上一刻的位置和朝向一起设。
pub(crate) fn snap_to(entity: &mut Entity, pos: Vec3, y_rot: f32, x_rot: f32) {
    // `Shulker.setPos`：不是乘客时钉到方块中心。
    // `Shulker.setPos`: pinned to the block centre unless riding.
    let pos = if entity.vehicle.is_none()
        && entity
            .kind
            .mob()
            .is_some_and(|mob| mob.mob_type == MobType::Shulker)
    {
        super::shulker::snap(pos)
    } else {
        pos
    };
    entity.position = pos;
    entity.old_position = pos;
    entity.y_rot = y_rot;
    entity.with_mob(|_, mob| {
        mob.x_rot = x_rot;
        mob.y_rot_o = y_rot;
        mob.x_rot_o = x_rot;
    });
}

/// `Cow.finalizeSpawn` → `AgeableMob.finalizeSpawn` → `Mob.finalizeSpawn`，`groupData` 为空。
///
/// 1. 花色按脚下群系挑（只有一个最高优先级的候选，但官方仍 `nextInt(1)` 取一次）；
/// 2. 叫声在两种里 `nextInt(2)`；
/// 3. `AgeableMobGroupData(true)` 的组大小是 0，`getGroupSize() > 0` 为假，不取数也不变小；
/// 4. 跟随距离加一个 `triangle(0, 0.11485)` 的修饰符（没有时才加）；
/// 5. `nextFloat() < 0.05` 左撇子。
pub fn finalize_spawn(world: &mut World, kind: MobType, entity: &mut Entity, reason: SpawnReason) {
    let mut group = None;
    finalize_spawn_in_group(world, kind, entity, reason, &mut group);
}

/// 带组数据的 `finalizeSpawn`，原因由调用方给（骑手按 `JOCKEY`）。
///
/// `finalizeSpawn` with group data and a caller-given reason (`JOCKEY` for riders).
pub(crate) fn finalize_spawn_with_reason(
    world: &mut World,
    kind: MobType,
    entity: &mut Entity,
    reason: SpawnReason,
    group: &mut Option<SpawnGroup>,
) {
    finalize_spawn_in_group(world, kind, entity, reason, group);
}

/// `finalizeSpawn` 的自然生成入口：组数据在一组的多个个体之间共享。
///
/// The natural-spawn entry of `finalizeSpawn`: the group data is shared by every mob
/// of one group.
pub fn finalize_spawn_with_group(
    world: &mut World,
    kind: MobType,
    entity: &mut Entity,
    group: &mut Option<SpawnGroup>,
) {
    finalize_spawn_in_group(world, kind, entity, SpawnReason::Natural, group);
}

/// `AgeableMob.getBabyStartAge()`。
pub(crate) const BABY_START_AGE: i32 = -24000;

/// `ZombieHorse.finalizeSpawn` 在 `NATURAL` 时的骑手，排在马自己的 `AbstractHorse.finalizeSpawn`
/// 之前：造一只僵尸（`JOCKEY`）、`snapTo(马的位置, yRot, 0)`、按马的原因 `NATURAL` 跑它的
/// `finalizeSpawn`（组数据为空），主手换成铁矛，再 `startRiding(马)`（落在
/// [`World::finish_jockeys`]）。僵尸自己掷中的鸡骑士在它换骑马时就下来了，见
/// [`World::spawn_detached_jockeys`]。
///
/// The rider of `ZombieHorse.finalizeSpawn` under `NATURAL`, ahead of the horse's own
/// `AbstractHorse.finalizeSpawn`: build a zombie (`JOCKEY`), `snapTo(horse position, yRot, 0)`,
/// run its `finalizeSpawn` with the horse's `NATURAL` reason and no group data, hand it an
/// iron spear, then `startRiding(horse)` (landed in [`World::finish_jockeys`]). A chicken
/// jockey the zombie rolls for itself is left behind when it moves to the horse, see
/// [`World::spawn_detached_jockeys`].
fn zombie_horse_rider(world: &mut World, horse: &Entity) {
    let mut rider = world.prepare_entity(Entity::by_mob_type(MobType::Zombie, horse.position));
    snap_to(&mut rider, horse.position, horse.y_rot, 0.0);
    rider.with_mob(|me, mob| {
        mob.y_head_rot = me.y_rot;
        mob.y_body_rot = me.y_rot;
    });
    let mark = world.jockey_mark();
    finalize_spawn_in_group(
        world,
        MobType::Zombie,
        &mut rider,
        SpawnReason::Natural,
        &mut None,
    );
    world.spawn_detached_jockeys(mark);
    rider.with_mob(|_, mob| {
        mob.equipment.set(
            mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::IRON_SPEAR, 1),
        );
    });
    world.queue_ready_rider(rider);
}

fn finalize_spawn_in_group(
    world: &mut World,
    kind: MobType,
    entity: &mut Entity,
    reason: SpawnReason,
    group: &mut Option<SpawnGroup>,
) {
    // `finalizeSpawn` 是 `Mob` 的方法；盔甲架和假人没有这一步，也不取随机数。
    // `finalizeSpawn` belongs to `Mob`; armour stands and mannequins skip it and draw
    // nothing.
    if !kind.is_mob_class() {
        return;
    }
    if kind.is_skeleton() {
        super::skeleton::finalize_spawn(world, entity);
        return;
    }
    if kind == MobType::Panda {
        super::panda::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind == MobType::Ocelot {
        super::ocelot::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind == MobType::Cat {
        let context = VariantSpawnContext::at(world, entity.block_position());
        super::cat::finalize_spawn(entity, world.level().mob_spawn_random(), &context, group);
        return;
    }
    if kind == MobType::Parrot {
        super::parrot::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind.is_zombie() {
        super::zombie_spawn::finalize_spawn(world, kind, entity, reason, group);
        if kind == MobType::Drowned {
            super::drowned::after_zombie_finalize(world, entity, reason);
        }
        return;
    }
    // `MagmaCube.finalizeSpawn` 和 `Slime.finalizeSpawn` 一样：`AgeableMobGroupData(false)`
    // 再 `AbstractCubeMob.finalizeSpawn`。
    // `MagmaCube.finalizeSpawn` matches `Slime.finalizeSpawn`: `AgeableMobGroupData(false)`,
    // then `AbstractCubeMob.finalizeSpawn`.
    if kind.is_slime_like() {
        super::slime::finalize_spawn(world, entity, group);
        return;
    }
    if kind == MobType::SulfurCube {
        super::sulfur_cube::finalize_spawn(world, entity, group);
        return;
    }
    if kind == MobType::Phantom {
        super::phantom::finalize_spawn(entity, world.level().mob_spawn_random());
        return;
    }
    if matches!(kind, MobType::IronGolem | MobType::SnowGolem) {
        entity.with_mob(|_, mob| finalize_mob(world.level().mob_spawn_random(), mob));
        return;
    }
    // `CopperGolem.finalizeSpawn`：先 `playSpawnSound`（`Entity.playSound`，不静音才响，
    // 中性、音量音高 1），再 `Mob.finalizeSpawn`。
    // `CopperGolem.finalizeSpawn`: `playSpawnSound` first (`Entity.playSound`, only when
    // not silent, neutral at volume and pitch 1), then `Mob.finalizeSpawn`.
    if kind == MobType::CopperGolem {
        if entity.with_mob(|_, mob| !mob.silent).unwrap_or(false) {
            world.play_sound(
                entity.position,
                mc_bamboo_data::sounds::sound_event("minecraft:entity.copper_golem.spawn"),
                mc_bamboo_data::sounds::NEUTRAL,
                1.0,
                1.0,
                false,
            );
        }
        entity.with_mob(|_, mob| finalize_mob(world.level().mob_spawn_random(), mob));
        return;
    }
    // 悦灵、旋风人、末影龙、凋灵没有自己的 `finalizeSpawn`，只有 `Mob` 那层。
    // Allays, breezes, the ender dragon and the wither have no `finalizeSpawn` of their
    // own: only the `Mob` layer.
    if matches!(
        kind,
        MobType::Allay | MobType::Breeze | MobType::EnderDragon | MobType::Wither
    ) {
        entity.with_mob(|_, mob| finalize_mob(world.level().mob_spawn_random(), mob));
        return;
    }
    // 蜜蜂、嗅探兽、快乐恶魂没有自己的 `finalizeSpawn`，直接是 `AgeableMob` 那层
    // （没有品种和叫声那几次取数）。
    // Bees, sniffers and happy ghasts have no `finalizeSpawn` of their own and go straight
    // to `AgeableMob` (none of the variant or sound draws).
    if matches!(kind, MobType::Bee | MobType::Sniffer | MobType::HappyGhast) {
        finalize_ageable(entity, world.level().mob_spawn_random(), group, 0.05);
        return;
    }
    // `Warden.finalizeSpawn`：DIG_COOLDOWN 1200 刻；TRIGGERED 的出土姿态和叫声由
    // `warden_spawn` 自己处理，再 `Mob.finalizeSpawn`。
    // `Warden.finalizeSpawn`: DIG_COOLDOWN for 1200 ticks (`warden_spawn` handles the
    // TRIGGERED emerging pose and sound itself), then `Mob.finalizeSpawn`.
    if kind == MobType::Warden {
        entity.with_mob(|_, mob| {
            if let Some(brain) = mob.brain.as_mut() {
                use crate::entity::mob::brain::memory::{MemoryType, MemoryValue};
                brain.memories.set_with_ttl(
                    MemoryType::DigCooldown,
                    MemoryValue::Unit,
                    i64::from(super::warden_ai::DIGGING_COOLDOWN),
                );
            }
            finalize_mob(world.level().mob_spawn_random(), mob);
        });
        return;
    }
    // `Shulker.finalizeSpawn`：朝向清零、头跟着，再走 `Mob.finalizeSpawn`。
    // `Shulker.finalizeSpawn`: zero the facing and head, then `Mob.finalizeSpawn`.
    if kind == MobType::Shulker {
        super::shulker::finalize_spawn(entity);
        entity.with_mob(|_, mob| finalize_mob(world.level().mob_spawn_random(), mob));
        return;
    }
    // 蝙蝠没有自己的 `finalizeSpawn`，和苦力怕一样只有 `Mob.finalizeSpawn`。
    // Bats have no `finalizeSpawn` of their own: just `Mob.finalizeSpawn`, as creepers.
    if matches!(
        kind,
        MobType::Creeper
            | MobType::Enderman
            | MobType::Bat
            | MobType::Silverfish
            | MobType::Endermite
            | MobType::Blaze
            | MobType::Ghast
    ) {
        super::creeper::finalize_spawn(entity, world.level().mob_spawn_random());
        return;
    }
    if kind == MobType::Spider {
        super::spider::finalize_spawn(world, entity, reason, group);
        return;
    }
    // `CaveSpider.finalizeSpawn` 只把组数据原样返回，连 `Mob.finalizeSpawn` 都不走：
    // 没有跟随距离加成、没有左撇子，也没有骑士和药水效果，一个随机数都不取。
    // `CaveSpider.finalizeSpawn` returns the group data untouched without calling
    // `Mob.finalizeSpawn`: no follow-range bonus, no left-handedness, no jockey, no
    // effect, and no random draws at all.
    if kind == MobType::CaveSpider {
        return;
    }
    if super::squid::is_squid(kind) {
        super::squid::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if super::fish::is_fish(kind) {
        super::fish::finalize_spawn(world, entity, group);
        return;
    }
    if super::turtle::is_turtle(kind) {
        super::turtle::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind == MobType::Dolphin {
        super::dolphin::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind == MobType::Axolotl {
        super::axolotl::finalize_spawn(world, entity, reason, group);
        return;
    }
    if super::nautilus::is_nautilus(kind) {
        // `AbstractNautilus.finalizeSpawn`：先用世界随机源记攻击冷却，再走
        // `AgeableMob` / `Mob` 那两层；僵尸版还要按群系标签定变种。
        //
        // `AbstractNautilus.finalizeSpawn`: record the attack cooldown from the
        // level random, then the `AgeableMob` / `Mob` layers; the zombie version
        // also picks the variant from the biome tag.
        // `ZombieNautilus.finalizeSpawn` 先选变种（取世界随机源），再调 `super`。
        // `ZombieNautilus.finalizeSpawn` selects the variant (on the level random) before
        // calling `super`.
        if kind == MobType::ZombieNautilus {
            let context = VariantSpawnContext::at(world, entity.block_position());
            let random = world.random();
            entity.with_mob(|_, mob| super::nautilus_ai::finalize_variant(mob, &context, random));
        }
        super::nautilus_ai::init_memories(
            entity.kind.mob_mut().expect("nautilus row"),
            world.level().mob_spawn_random(),
        );
        finalize_ageable(entity, world.level().mob_spawn_random(), group, 0.05);
        return;
    }
    if kind.is_equine() {
        // `Camel.finalizeSpawn`：先 `initMemories`（空、不取数）和
        // `resetLastPoseChangeTickToFullStand(gameTime)`，再走 `AbstractHorse.finalizeSpawn`。
        // `Camel.finalizeSpawn`: `initMemories` (empty, no draws) and
        // `resetLastPoseChangeTickToFullStand(gameTime)` before `AbstractHorse.finalizeSpawn`.
        if kind.is_camel() {
            let time = world.game_time();
            super::camel::finalize_pose(entity, time);
        }
        if kind == MobType::ZombieHorse && reason == SpawnReason::Natural {
            zombie_horse_rider(world, entity);
        }
        super::equine::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind == MobType::Witch {
        super::witch::finalize_spawn(entity, world.level().mob_spawn_random(), reason);
        return;
    }
    if kind == MobType::Pillager {
        super::pillager::finalize_spawn(world, entity, reason);
        return;
    }
    if super::piglin::is_piglin(kind) {
        super::piglin::finalize_spawn(world, kind, entity, reason);
        return;
    }
    if matches!(
        kind,
        MobType::Vindicator | MobType::Ravager | MobType::Evoker | MobType::Illusioner
    ) {
        let random = world.level().mob_spawn_random();
        match kind {
            MobType::Vindicator => {
                super::vindicator::finalize_spawn(entity, random, reason);
                let special = super::zombie_spawn::special_multiplier(
                    BlockView::effective_difficulty(world, entity.block_position()),
                );
                entity.with_mob(|_, mob| {
                    super::skeleton::enchant_spawn_equipment(world, mob, random, special);
                });
            }
            MobType::Ravager => super::ravager::finalize_spawn(entity, random, reason),
            MobType::Evoker => super::evoker::finalize_spawn(entity, random, reason),
            MobType::Illusioner => super::illusioner::finalize_spawn(entity, random, reason),
            _ => unreachable!(),
        }
        return;
    }
    if kind == MobType::Vex {
        // `Vex.finalizeSpawn`：主手铁剑（掉落率 0）、装备附魔 + `Mob.finalizeSpawn`。
        super::vex::finalize_spawn(world, entity);
        return;
    }
    // `Guardian` / `ElderGuardian` 没有自己的 `finalizeSpawn`，只走 `Monster` 继承的
    // `Mob.finalizeSpawn`（跟随距离加成 + 左撇子，各取世界随机源一次）。
    //
    // Guardians have no `finalizeSpawn` override: only the inherited
    // `Mob.finalizeSpawn` (follow-range bonus + left-handedness, two level draws).
    if super::guardian::is_guardian(kind) {
        super::creeper::finalize_spawn(entity, world.level().mob_spawn_random());
        return;
    }
    if kind == MobType::Villager {
        super::villager::finalize_spawn(world, entity, reason, group);
        return;
    }
    if kind == MobType::ZombieVillager {
        super::zombie_villager::finalize_spawn(world, entity, reason, group);
        return;
    }
    if matches!(kind, MobType::Hoglin | MobType::Zoglin) {
        super::hoglin::finalize_spawn(entity, world.level().mob_spawn_random(), group);
        return;
    }
    if kind == MobType::Strider {
        super::strider::finalize_spawn(world, entity, group);
        return;
    }
    let context = VariantSpawnContext::at(world, entity.block_position());
    let random = world.level().mob_spawn_random();
    if matches!(kind, MobType::Rabbit | MobType::Fox | MobType::Wolf) {
        super::wild_spawn::finalize(kind, entity, &context, random, group);
        return;
    }
    finalize_cow(kind, entity, &context, random, group);
}

/// 生成期的 `finalizeSpawn(..., CHUNK_GENERATION, groupData)`：随机源是
/// `WorldGenRegion.random`。牛、猪、羊、鸡走 [`finalize_cow`]，马科走
/// `equine::finalize_spawn`，兔子、狐狸、狼走 `wild_spawn::finalize`；以后加进来、
/// 还没接区域随机源的动物暂时退回世界随机源，只影响它们的花色和幼年，不影响落点。
///
/// World-generation `finalizeSpawn(..., CHUNK_GENERATION, groupData)` on
/// `WorldGenRegion.random`. Cows, pigs, sheep and chickens use [`finalize_cow`];
/// equines use `equine::finalize_spawn`; rabbits, foxes and wolves use
/// `wild_spawn::finalize`. Animals added later fall back to the level random until
/// wired, which only affects their variants and age.
pub(super) fn finalize_generated(
    world: &mut World,
    kind: MobType,
    entity: &mut Entity,
    biome: i32,
    region_random: &dyn RandomSource,
    group: &mut Option<SpawnGroup>,
) {
    if matches!(
        kind,
        MobType::Cow
            | MobType::Mooshroom
            | MobType::Pig
            | MobType::Sheep
            | MobType::Chicken
            | MobType::PolarBear
            | MobType::Armadillo
            | MobType::Goat
            | MobType::Frog
    ) {
        let context = VariantSpawnContext::with_biome(world, entity.block_position(), biome);
        finalize_cow(kind, entity, &context, region_random, group);
    } else if kind == MobType::Panda {
        super::panda::finalize_spawn(entity, region_random, group);
    } else if kind == MobType::Ocelot {
        super::ocelot::finalize_spawn(entity, region_random, group);
    } else if kind == MobType::Cat {
        let context = VariantSpawnContext::with_biome(world, entity.block_position(), biome);
        super::cat::finalize_spawn(entity, region_random, &context, group);
    } else if kind == MobType::Parrot {
        super::parrot::finalize_spawn(entity, region_random, group);
    } else if matches!(kind, MobType::Rabbit | MobType::Fox | MobType::Wolf) {
        let context = VariantSpawnContext::with_biome(world, entity.block_position(), biome);
        super::wild_spawn::finalize(kind, entity, &context, region_random, group);
    } else if kind.is_equine() {
        if kind.is_camel() {
            super::camel::finalize_pose(entity, world.game_time());
        }
        super::equine::finalize_spawn(entity, region_random, group);
    } else if super::turtle::is_turtle(kind) {
        // `Turtle.finalizeSpawn`：记下家的位置，再走 `AgeableMob` / `Mob` 两层，取区域随机源。
        // `Turtle.finalizeSpawn`: remember the home, then the `AgeableMob` / `Mob` layers
        // on the region random.
        super::turtle::finalize_spawn(entity, region_random, group);
    } else {
        finalize_spawn_in_group(world, kind, entity, SpawnReason::Natural, group);
    }
}

/// `Cow.finalizeSpawn` 加 `AgeableMob` / `Mob` 那两层，随机源由调用方给：运行时是
/// `Level.random`，生成期是 `WorldGenRegion.random`。
///
/// `Cow.finalizeSpawn` plus the `AgeableMob` / `Mob` layers with a caller-supplied
/// random: `Level.random` at run time, `WorldGenRegion.random` during generation.
pub(super) fn finalize_cow(
    kind: MobType,
    entity: &mut Entity,
    spawn: &dyn mc_bamboo_data::variant::SpawnContext,
    random: &dyn RandomSource,
    group: &mut Option<SpawnGroup>,
) {
    // 犰狳没有自己的 `finalizeSpawn`，直接是 `AgeableMob` 那层；山羊单独调
    // `goat::finalize_spawn`（尖叫山羊概率）。两者都不吃 `selectVariantToSpawn` 那次取数。
    // Armadillos have no `finalizeSpawn` of their own and go straight to `AgeableMob`;
    // goats call `goat::finalize_spawn` (screaming-goat odds). Both skip the
    // `selectVariantToSpawn` draw.
    // 羊、哞菇、北极熊也没有按群系选的花纹；哞菇、北极熊各自有 `finalizeSpawn` 覆盖层。
    // Sheep, mooshrooms and polar bears have no biome variant either; mooshrooms and
    // polar bears have their own `finalizeSpawn` layers.
    let plain = matches!(kind, MobType::Armadillo | MobType::Goat);
    if kind == MobType::Goat {
        entity.with_mob(|_, mob| super::goat::finalize_spawn(mob, random));
    }
    // 是否吃 `selectVariantToSpawn` 那次 `nextInt(1)`、是否写 `mob.variant`：两边各自的
    // 排除集合取并集。
    // Whether to draw `selectVariantToSpawn`'s `nextInt(1)` and write `mob.variant`:
    // union of the exclusion sets from both sides.
    let has_variant = !matches!(
        kind,
        MobType::Sheep | MobType::Mooshroom | MobType::PolarBear
    ) && !plain;
    // `VariantUtils.selectVariantToSpawn`：按当前世界这种动物的花色表求生成条件；唯一的最高
    // 优先级候选也取一次 `nextInt(1)`，没有候选时不取数、花色保持缺省。
    // `VariantUtils.selectVariantToSpawn` over this animal's coat table in the bound world: a
    // single best candidate still draws `nextInt(1)`; without candidates nothing is drawn and the
    // coat stays the default.
    let coat_registry = if kind == MobType::Frog {
        Some(super::frog::VARIANT_REGISTRY)
    } else {
        super::farm_variant::coat_registry(kind)
    };
    let coat = match (has_variant, coat_registry) {
        (true, Some(registry)) => {
            mc_bamboo_data::variant::select_to_spawn(registry, spawn, |bound| {
                random.next_int(bound)
            })
        }
        (true, None) => {
            let _ = random.next_int(1);
            None
        }
        (false, _) => None,
    };
    if kind == MobType::Frog {
        // `Frog.finalizeSpawn`：选完品种再 `FrogAi.initMemories`，然后才是 `super`。
        // `Frog.finalizeSpawn`: the variant, then `FrogAi.initMemories`, then `super`.
        entity.with_mob(|_, mob| super::frog::finalize_spawn(mob, coat, random));
    }
    // 各物种自己那层 `finalizeSpawn` 的取数：羊的毛色、鸡 / 猪 / 牛的叫声，都在
    // `AgeableMob` 那层之前。
    // Each species' own `finalizeSpawn` draws (sheep colour, chicken / pig / cow sound)
    // come before the `AgeableMob` layer.
    let sheep_color = (kind == MobType::Sheep)
        .then(|| super::sheep::spawn_color(super::sheep::Climate::of_biome(spawn.biome()), random));
    // `ChickenSoundVariants` / `PigSoundVariants.pickRandomSoundVariant`：叫声表 `getRandom`。
    // `ChickenSoundVariants` / `PigSoundVariants.pickRandomSoundVariant`: `getRandom` over the
    // sound table.
    let pick_sound = |kind: MobType| random.next_int(super::farm_variant::sound_count(kind));
    let chicken_sound = (kind == MobType::Chicken).then(|| pick_sound(MobType::Chicken));
    let pig_sound = (kind == MobType::Pig).then(|| pick_sound(MobType::Pig));
    // 牛叫声只有牛抽；`plain`（犰狳、山羊）和哞菇、北极熊、羊、鸡、猪都不抽。
    // Only cows draw the cow sound; `plain` (armadillo, goat), mooshrooms, polar bears,
    // sheep, chickens and pigs do not.
    let cow_sound = (!plain
        && !matches!(
            kind,
            MobType::Sheep
                | MobType::Chicken
                | MobType::Pig
                | MobType::Mooshroom
                | MobType::PolarBear
                | MobType::Frog
        ))
    .then(|| pick_sound(MobType::Cow));
    // `AgeableMob.finalizeSpawn`：组里第二只起按概率变小，然后把组计数加一。
    // `AgeableMob.finalizeSpawn`: from the second mob on, roll for a baby, then count
    // the mob into the group.
    // `AgeableMob.finalizeSpawn`：不是动物组数据时新建一份（官方 `groupData == null`）。
    // `AgeableMob.finalizeSpawn`: start a fresh animal group when there is none.
    if !matches!(group, Some(SpawnGroup::Ageable(_))) {
        // `PolarBear.finalizeSpawn` 的同组后续成员都是幼崽。
        // In `PolarBear.finalizeSpawn` later group members are always cubs.
        let baby_chance = if kind == MobType::PolarBear {
            1.0
        } else {
            0.05
        };
        *group = Some(SpawnGroup::Ageable(AgeableGroupData::new(baby_chance)));
    }
    let Some(SpawnGroup::Ageable(data)) = group else {
        unreachable!("animal spawn group was just initialized");
    };
    let baby = data.roll_baby(random);
    entity.with_mob(|me, mob| {
        if let Some(coat) = coat
            && kind != MobType::Frog
        {
            mob.variant = coat;
        }
        if let Some(color) = sheep_color {
            super::sheep::set_color(mob, color);
        }
        if let Some(sound) = chicken_sound {
            mob.chicken_sound_variant = sound;
        }
        if let Some(sound) = pig_sound {
            mob.pig_sound_variant = sound;
        }
        if let Some(sound) = cow_sound {
            mob.sound_variant = sound;
        }
        if baby {
            living::set_age(me, mob, BABY_START_AGE);
        }
        finalize_mob(random, mob);
    });
}

/// `AgeableMob.finalizeSpawn` 加 `Mob.finalizeSpawn` 那两层，组数据由调用方给。
///
/// The `AgeableMob.finalizeSpawn` and `Mob.finalizeSpawn` layers with caller group data.
pub(super) fn finalize_ageable(
    entity: &mut Entity,
    random: &dyn RandomSource,
    group: &mut Option<SpawnGroup>,
    baby_chance: f32,
) {
    ageable_layer(entity, random, group, baby_chance);
    entity.with_mob(|_, mob| finalize_mob(random, mob));
}

/// 只有 `AgeableMob.finalizeSpawn` 那层：没有动物组数据时新建一份，按组计数抽幼年。
///
/// Only the `AgeableMob.finalizeSpawn` layer: start an animal group when there is none and roll
/// for a baby by the group count.
pub(super) fn ageable_layer(
    entity: &mut Entity,
    random: &dyn RandomSource,
    group: &mut Option<SpawnGroup>,
    baby_chance: f32,
) {
    if !matches!(group, Some(SpawnGroup::Ageable(_))) {
        *group = Some(SpawnGroup::Ageable(AgeableGroupData::new(baby_chance)));
    }
    let Some(SpawnGroup::Ageable(data)) = group else {
        unreachable!("刚放进去的动物组数据");
    };
    if data.roll_baby(random) {
        entity.with_mob(|me, mob| living::set_age(me, mob, mob.baby_start_age()));
    }
}

/// `AbstractVillager.finalizeSpawn` 的 `AgeableMob` / `Mob` 两层：没有组数据时用
/// `new AgeableMobGroupData(false)`，所以村民不会因为组计数变成幼年。
///
/// The `AgeableMob` / `Mob` layers of `AbstractVillager.finalizeSpawn`: a missing group
/// becomes `new AgeableMobGroupData(false)`, so villagers never turn into babies by
/// group count.
pub(super) fn finalize_villager_ageable(
    random: &dyn RandomSource,
    mob: &mut super::Mob,
    group: &mut Option<SpawnGroup>,
) {
    if !matches!(group, Some(SpawnGroup::Ageable(_))) {
        *group = Some(SpawnGroup::Ageable(AgeableGroupData::without_babies()));
    }
    let Some(SpawnGroup::Ageable(data)) = group else {
        unreachable!("刚放进去的村民组数据");
    };
    let _ = data.roll_baby(random);
    finalize_mob(random, mob);
}

pub(super) fn finalize_mob(random: &dyn RandomSource, mob: &mut super::Mob) {
    // `Mob.finalizeSpawn`：跟随距离的随机加成和左撇子。
    // `Mob.finalizeSpawn`: the random follow-range bonus and left-handedness.
    if has_follow_range_slot(mob) {
        let amount = random.triangle(0.0, FOLLOW_RANGE_SPREAD);
        apply_follow_range_bonus(mob, amount);
    }
    mob.left_handed = random.next_float() < 0.05;
}

/// `Mob.finalizeSpawn` 里 `triangle(0, 0.11485)` 的展宽。
pub(crate) const FOLLOW_RANGE_SPREAD: f64 = 0.114_850_000_000_000_01;

/// 跟随距离属性在、还没有 `random_spawn_bonus` 修饰符：`Mob.finalizeSpawn` 才取 `triangle`。
///
/// The follow-range attribute exists without a `random_spawn_bonus` modifier, the only case
/// where `Mob.finalizeSpawn` draws its `triangle`.
pub(crate) fn has_follow_range_slot(mob: &mut super::Mob) -> bool {
    mob.attributes
        .instance(attribute::FOLLOW_RANGE)
        .is_some_and(|range| range.modifier(RANDOM_SPAWN_BONUS).is_none())
}

/// 把取好的 `random_spawn_bonus` 加到跟随距离上（已经有就不加）。
///
/// Adds an already drawn `random_spawn_bonus` to the follow range (skipped when present).
pub(crate) fn apply_follow_range_bonus(mob: &mut super::Mob, amount: f64) {
    if let Some(range) = mob.attributes.instance(attribute::FOLLOW_RANGE)
        && range.modifier(RANDOM_SPAWN_BONUS).is_none()
    {
        range.modifiers.push(Modifier {
            id: RANDOM_SPAWN_BONUS.to_owned(),
            amount,
            operation: Operation::AddMultipliedBase,
            permanent: true,
        });
    }
}

/// 变种生成条件读的世界状态（官方 `SpawnContext.create(level, pos)`）：群系事先求好，
/// 月相和结构件到条件真要用时才读。
///
/// The world state variant spawn conditions read (official `SpawnContext.create(level, pos)`):
/// the biome is resolved up front, the moon and structure pieces only when a condition needs them.
pub(crate) struct VariantSpawnContext<'a> {
    pub(crate) level: &'a dyn crate::level::Level,
    pub(crate) dimension: &'static mc_bamboo_data::dimension::DimensionFacts,
    pub(crate) pos: BlockPos,
    pub(crate) biome: i32,
}

impl<'a> VariantSpawnContext<'a> {
    /// 世界里实体所在格的上下文。
    /// The context at an entity's block in a world.
    pub(crate) fn at(world: &'a World<'_>, pos: BlockPos) -> Self {
        Self::with_biome(world, pos, world.biome_id(pos))
    }

    /// 群系已经求好时（生成期由区域给）。
    /// With the biome already known (given by the region during generation).
    pub(crate) fn with_biome(world: &'a World<'_>, pos: BlockPos, biome: i32) -> Self {
        Self {
            level: world.level(),
            dimension: world.dimension(),
            pos,
            biome,
        }
    }
}

impl mc_bamboo_data::variant::SpawnContext for VariantSpawnContext<'_> {
    fn biome(&self) -> i32 {
        self.biome
    }

    fn moon_brightness(&self) -> f32 {
        self.level
            .timelines()
            .moon_brightness_in(self.dimension, self.level.clock_ticks())
    }

    fn structure_piece_at(&self, structures: &mc_bamboo_data::variant::HolderSet) -> bool {
        mc_bamboo_data::variant::any_structure(structures, &mut |structure| {
            // 女巫小屋走带刷怪覆盖的索引（录制里是同一条事实），别的结构逐个查起点。
            // Swamp huts go through the spawn override index (the same recorded fact); other
            // structures look up their starts one by one.
            if structure == "minecraft:swamp_hut" {
                self.level.cats_spawn_as_black(self.pos)
            } else {
                self.level.structure_piece_at(self.pos, structure)
            }
        })
    }
}

/// 测试用的生成上下文：固定的群系、月相亮度，和是否在（任意）结构件里。
/// A spawn context for tests: a fixed biome and moon brightness, and whether the position is inside
/// a piece of any structure.
#[cfg(test)]
pub(crate) struct FixedSpawnContext {
    pub(crate) biome: i32,
    pub(crate) moon: f32,
    pub(crate) in_structure: bool,
}

#[cfg(test)]
impl FixedSpawnContext {
    /// 只给群系：新月，不在结构里。
    /// Only a biome: new moon, outside structures.
    pub(crate) fn biome(biome: i32) -> Self {
        Self {
            biome,
            moon: 0.0,
            in_structure: false,
        }
    }
}

#[cfg(test)]
impl mc_bamboo_data::variant::SpawnContext for FixedSpawnContext {
    fn biome(&self) -> i32 {
        self.biome
    }

    fn moon_brightness(&self) -> f32 {
        self.moon
    }

    fn structure_piece_at(&self, _: &mc_bamboo_data::variant::HolderSet) -> bool {
        self.in_structure
    }
}

pub(super) fn biome_tag_contains(name: &str, biome: i32) -> bool {
    mc_bamboo_data::in_tag("minecraft:worldgen/biome", name, biome)
}

/// 一条线程记住的群系标签位置：（标签集的 id，组下标和标签下标）。
///
/// One thread's memo of a biome tag: (tag set id, group and tag index).
pub(super) type BiomeTagMemo = std::cell::Cell<Option<(u64, Option<(usize, usize)>)>>;

/// 同 [`biome_tag_contains`]，但标签的下标按当前标签集的 id 记在 `memo` 里：同一份标签集
/// 只按名字查一次，之后是一次位测试。换了标签集（数据包重载、换世界）id 就变，重查。
/// 标签内容只看标签集，结果和每次按名字查相同。
///
/// [`biome_tag_contains`] with the tag's indexes kept in `memo` under the current tag
/// set's id: one lookup by name per set, then a bit test. Another set (a data pack
/// reload, another world) has another id and is looked up again. The answer depends on
/// the set only, so it equals a lookup by name every time.
pub(super) fn memo_biome_tag_contains(
    memo: &'static std::thread::LocalKey<BiomeTagMemo>,
    name: &str,
    biome: i32,
) -> bool {
    let tags = mc_bamboo_data::active_tags();
    let index = memo.with(|memo| match memo.get() {
        Some((id, index)) if id == tags.id => index,
        _ => {
            let index = tags.index_of("minecraft:worldgen/biome", name);
            memo.set(Some((tags.id, index)));
            index
        }
    });
    match (index, usize::try_from(biome)) {
        (Some((group, tag)), Ok(biome)) => tags.contains(group, tag, biome),
        _ => false,
    }
}

#[test]
fn spawn_tags_follow_the_bound_world_and_match_its_id_lists() {
    use mc_bamboo_data::{TagSet, WorldData, registries::biome, tag_set::built_in_table};

    const GROUP: &str = "minecraft:worldgen/biome";
    const NAME: &str = "minecraft:reduce_water_ambient_spawns";
    const CUSTOM: &str = "test:missing";
    thread_local! {
        static MEMO: BiomeTagMemo = const { std::cell::Cell::new(None) };
        static MISSING: BiomeTagMemo = const { std::cell::Cell::new(None) };
    }
    let check = || {
        let tags = mc_bamboo_data::active_tags();
        for tag in &tags.group(GROUP).unwrap().tags {
            for id in (-1..=biome::NAMES.len() as i32).chain([i32::MAX]) {
                assert_eq!(
                    biome_tag_contains(&tag.name, id),
                    tag.ids.contains(&id),
                    "{} {id}",
                    tag.name
                );
            }
        }
        // 记住下标的查法在每份标签集上都和按名字查相同，换回原来那份也跟着换回。
        // The memoised lookup agrees with the lookup by name on every set, including
        // after switching back to the earlier one.
        for id in (-1..=biome::NAMES.len() as i32).chain([i32::MAX]) {
            assert_eq!(
                memo_biome_tag_contains(&MEMO, NAME, id),
                biome_tag_contains(NAME, id),
                "{NAME} {id}"
            );
        }
        // 内置标签在每份标签集里下标都不变，数据包自己加的标签不是：这个名字在内置里
        // 没有、在下面那份里有，记住的「没有」必须跟着标签集的 id 换掉。
        // Built-in tags keep their indexes in every set, tags a data pack adds do not:
        // this name is missing from the built-in set and present in the custom one, so
        // the remembered "missing" must follow the set's id.
        for id in (-1..=biome::NAMES.len() as i32).chain([i32::MAX]) {
            assert_eq!(
                memo_biome_tag_contains(&MISSING, CUSTOM, id),
                biome_tag_contains(CUSTOM, id),
                "{CUSTOM} {id}"
            );
        }
    };
    let _built_in = WorldData::built_in().bind();
    check();
    assert!(biome_tag_contains(NAME, biome::RIVER));
    assert!(biome_tag_contains(NAME, biome::FROZEN_RIVER));
    assert!(!biome_tag_contains(NAME, biome::OCEAN));
    let original = biome_tag_contains(NAME, biome::PLAINS);
    let mut table = built_in_table();
    let group = table
        .iter_mut()
        .find(|(registry, _)| registry == GROUP)
        .unwrap();
    let changed = if original {
        Vec::new()
    } else {
        vec![biome::PLAINS]
    };
    if let Some((_, ids)) = group.1.iter_mut().find(|(name, _)| name == NAME) {
        *ids = changed;
    } else {
        group.1.push((NAME.to_owned(), changed));
    }
    group.1.push((CUSTOM.to_owned(), vec![biome::PLAINS]));
    assert!(!biome_tag_contains(CUSTOM, biome::PLAINS));
    {
        let _custom = WorldData {
            tags: std::sync::Arc::new(TagSet::from_table(table).unwrap()),
            registries: None,
        }
        .into_bound();
        assert_ne!(biome_tag_contains(NAME, biome::PLAINS), original);
        assert!(biome_tag_contains(CUSTOM, biome::PLAINS));
        check();
    }
    assert_eq!(biome_tag_contains(NAME, biome::PLAINS), original);
    check();
}

#[cfg(test)]
mod summon_coverage_tests {
    use mc_bamboo_core::Vec3;

    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    #[test]
    fn shulker_egg_applies_color_to_one_admitted_entity() {
        use mc_bamboo_data::{items, registries::data_component_type::SHULKER_COLOR};
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut patch = ComponentPatch::new();
        patch.put(
            SHULKER_COLOR,
            PatchEntry::Set(ComponentValue::ShulkerColor(6)),
        );
        let uid = spawn_egg(
            &mut world,
            MobType::Shulker,
            BlockPos::new(0, 64, 0),
            true,
            false,
            Some(StackComponents {
                item: items::SHULKER_SPAWN_EGG,
                patch: &patch,
            }),
        );
        assert_eq!(world.live_entities().len(), 1);
        assert_eq!(
            world.entity(uid).unwrap().kind.mob().unwrap().shulker.color,
            6
        );
    }

    #[test]
    fn spawner_passengers_reject_a_duplicate_rider_without_adding_the_mount() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let tag = mc_bamboo_nbt::parse_snbt(
            "{id:'minecraft:oak_boat',Passengers:[{id:'minecraft:cow',UUID:[I;1,2,3,4]}]}",
        )
        .unwrap();
        let mut attempt = |at| {
            world.spawn_from_spawn_data(
                &tag,
                at,
                90.0,
                0.0,
                SpawnReason::TrialSpawner,
                None,
                BlockPos::new(0, 64, 0),
            )
        };
        let boat = attempt(Vec3::new(1.5, 64.0, 1.5)).unwrap();
        assert_eq!(attempt(Vec3::new(4.5, 64.0, 1.5)), None);
        let entities = world.live_entities();
        assert_eq!(entities.len(), 2);
        let root = entities.iter().find(|entity| entity.uuid == boat).unwrap();
        let rider = entities
            .iter()
            .find(|entity| entity.vehicle == Some(root.id))
            .unwrap();
        assert_eq!(root.passengers.as_slice(), &[rider.id]);
        assert_eq!(rider.position, root.position);
    }

    /// 官方 `EntityTypes` 里只有玩家和浮漂带 `noSummon()`；别的类型 `/summon` 不带 NBT
    /// 都要能构造出来，且根实体的类型就是命令写的那一个。
    ///
    /// Only the player and the fishing bobber call `noSummon()` in vanilla `EntityTypes`;
    /// every other type must build through `/summon` without NBT, with the requested type
    /// at the root.
    #[test]
    fn every_summonable_entity_type_builds() {
        const NO_SUMMON: [&str; 2] = ["minecraft:player", "minecraft:fishing_bobber"];
        let mut missing = Vec::new();
        for &name in mc_bamboo_data::registries::entity_type::NAMES {
            if NO_SUMMON.contains(&name) {
                continue;
            }
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            match prepare_summon(&mut world, name, Vec3::new(0.5, 64.0, 0.5), None) {
                Ok(tree) => {
                    let root = tree.members[0].0.kind.entity_type();
                    assert_eq!(
                        mc_bamboo_data::registries::entity_type::NAMES.get(root as usize),
                        Some(&name),
                        "the root of a summoned {name}"
                    );
                }
                Err(error) => missing.push(format!("{name}: {error:?}")),
            }
        }
        assert!(missing.is_empty(), "not summonable: {missing:#?}");
    }
}

#[cfg(test)]
mod jockey_tests {
    use mc_bamboo_core::Vec3;

    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    /// 蜘蛛骑士：`nextInt(100)==0` 的那一次取数之后生成骷髅、跑它自己的
    /// `finalizeSpawn`，再 `startRiding`；世界随机源的两边取数顺序不能变。
    #[test]
    fn a_spider_jockey_mounts_a_skeleton() {
        // 让 `world.random().nextInt(100)` 命中 0：线性同余的初始种子由 TestLevel 给，
        // 直接换一个种子试到第一笔就是 0。
        let mut found = false;
        for seed in 0..200_i64 {
            let mut level = TestLevel::new();
            level.random = crate::random::LevelRandom::new(seed);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let before = world.random().seed();
            let uid = summon_mob(&mut world, MobType::Spider, Vec3::new(0.5, 64.0, 0.5), None)
                .expect("summon");
            let after = world.random().seed();
            let entities = world.live_entities();
            let rider = entities.iter().find(|entity| entity.vehicle == Some(uid));
            if let Some(rider) = rider {
                assert!(
                    rider
                        .kind
                        .mob()
                        .is_some_and(|mob| mob.mob_type == MobType::Skeleton)
                );
                assert_ne!(before, after, "finalizeSpawn 取过世界随机数");
                found = true;
                break;
            }
        }
        assert!(found, "总有一个种子命中 1% 蜘蛛骑士");
    }
}

#[cfg(test)]
mod spawn_offset_tests {
    use mc_bamboo_core::Direction;
    use mc_bamboo_data::blocks;

    use super::*;
    use crate::{
        BlockTicks,
        state::{BlockState, EXTENDED, FACING, SHORT},
        testing::TestLevel,
    };

    /// 朝下的长活塞头，臂伸进上面那格 0.25。官方合并形状的网格在臂里有 1.0 这条线，
    /// `VoxelShape.collide` 从实体底面所在那一格的下一格往下找：底面正好在 1.0 上时碰到的是臂
    /// 本身，距离 0，刷怪蛋生成的兔子留在 y + 1。逐盒按一整根 0.25..1.25 的臂算会穿过去落到
    /// 底板上（−0.75），兔子低 0.75。官方 `oracle --only piston` 的 #1033 就是这一题。
    ///
    /// A long piston head facing down, its arm reaching 0.25 into the cell above.
    /// Vanilla's merged shape grid has a 1.0 line inside the arm, and
    /// `VoxelShape.collide` searches from the cell below the entity's bottom: a
    /// bottom exactly on 1.0 meets the arm itself, distance 0, so a spawn-egg rabbit
    /// stays at y + 1. One whole 0.25..1.25 arm box would let it fall through to
    /// the plate (−0.75), 0.75 too low. Case #1033 of `oracle --only piston`.
    #[test]
    fn a_mob_spawned_into_a_long_piston_head_rests_on_the_grid_line() {
        let head = BlockPos::new(0, 64, 0);
        let mut level = TestLevel::new();
        level.set(
            head,
            BlockState(blocks::PISTON_HEAD)
                .with(FACING, Direction::Down)
                .with(SHORT, false),
        );
        level.set(
            head.above(),
            BlockState(blocks::PISTON)
                .with(FACING, Direction::Down)
                .with(EXTENDED, true),
        );
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);
        // 兔子 0.4 宽，摆在 y + 1 的格心。
        // A 0.4-wide rabbit put at the cell centre one block up.
        let rabbit = Aabb::new(0.3, 65.0, 0.3, 0.7, 65.5, 0.7);
        assert_eq!(spawn_y_offset(&world, head, false, rabbit), 1.0);
        // 短活塞头的臂不出格，网格里没有 1.0 以内的线：照常落到臂顶。
        // A short head's arm stays inside the cell: the rabbit lands on its top.
        let mut level = TestLevel::new();
        level.set(
            head,
            BlockState(blocks::PISTON_HEAD)
                .with(FACING, Direction::Down)
                .with(SHORT, true),
        );
        let world = World::new(&mut level, &mut ticks);
        assert_eq!(spawn_y_offset(&world, head, false, rabbit), 1.0);
    }
}

#[cfg(test)]
mod offspring_tests {
    use super::*;
    use crate::{BlockTicks, entity::mob::interact::MobInteractRequest, testing::TestLevel};
    use mc_bamboo_data::items;

    fn egg_request(item: i32, creative: bool) -> MobInteractRequest {
        MobInteractRequest {
            player_uid: 7,
            player_uuid: [7; 16],
            hand: mc_bamboo_core::Hand::Main,
            held: mc_bamboo_protocol::item::ItemStack::new(item, 2),
            other_item: mc_bamboo_data::items::AIR,
            creative,
            player_height: 1.8,
            sneaking: false,
            difficulty: 2,
            hit_pos: None,
            spectator: false,
            position: Vec3::new(2.5, 62.0, 0.5),
        }
    }

    #[test]
    fn a_matching_egg_uses_the_offsprings_baby_start_age() {
        for (kind, egg, age) in [
            (MobType::Squid, items::SQUID_SPAWN_EGG, -24000),
            (MobType::GlowSquid, items::GLOW_SQUID_SPAWN_EGG, -24000),
            (MobType::Sniffer, items::SNIFFER_SPAWN_EGG, -48000),
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let at = Vec3::new(0.5, 62.0, 0.5);
            let parent = summon_mob(&mut world, kind, at, None).expect("summoned");
            let other = world.interact_mob(parent, &egg_request(items::COW_SPAWN_EGG, false));
            assert!(!other.result.consumes_action(), "cow egg on {kind:?}");
            assert_eq!(world.entities_mut().entity_uids(), vec![parent]);
            let outcome = world.interact_mob(parent, &egg_request(egg, false));
            assert_eq!(outcome.result, crate::InteractionResult::SuccessServer);
            assert!(outcome.shrink_held);
            let babies: Vec<_> = world
                .entities_mut()
                .entity_uids()
                .into_iter()
                .filter(|&id| id != parent)
                .collect();
            assert_eq!(babies.len(), 1);
            let baby = world.entity(babies[0]).expect("the baby");
            assert_eq!(baby.position, at);
            assert_eq!(baby.y_rot, 0.0);
            let mob = baby.kind.mob().expect("the offspring is a mob");
            assert_eq!(mob.mob_type, kind);
            assert_eq!(mob.age, age, "{kind:?}");
            let creative = world.interact_mob(parent, &egg_request(egg, true));
            assert!(!creative.shrink_held, "creative keeps the egg");
        }
    }

    #[test]
    fn a_baby_sniffer_in_a_spawn_group_uses_its_baby_start_age() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let kind = MobType::Sniffer;
        let mut entity = Entity::by_mob_type(kind, Vec3::new(0.5, 62.0, 0.5));
        let mut group = Some(SpawnGroup::Ageable(AgeableGroupData {
            group_size: 1,
            should_spawn_baby: true,
            baby_spawn_chance: 1.0,
        }));
        finalize_spawn_with_group(&mut world, kind, &mut entity, &mut group);
        let mob = entity.kind.mob().unwrap();
        assert!(mob.is_baby());
        assert_eq!(mob.age, -48000);
    }
}
