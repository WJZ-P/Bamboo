//! 官方 `PatrollingMonster` → `Raider` 这两层的公共部分：巡逻状态、存档键、
//! 四个袭击目标、`LongDistancePatrolGoal`、`Raider.HoldGroundAttackGoal`、看别的生物的
//! `LookAtPlayerGoal(Mob.class)`，以及队长头上的灾厄旗帜。女巫、掠夺者、卫道士和
//! 劫掠兽共用。
//!
//! 袭击状态由 [`crate::entity::raid::RaidView`] 的本刻快照提供；改状态（当队长、
//! 死亡离队）走命令在游戏层落地。
//!
//! The shared part of vanilla `PatrollingMonster` → `Raider`: patrol state, save keys,
//! the four raid goals, `LongDistancePatrolGoal`, `Raider.HoldGroundAttackGoal`, the
//! mob-watching `LookAtPlayerGoal(Mob.class)` and the ominous banner on a leader's head.
//! Witches, pillagers, vindicators and ravagers share it. Raid state comes from the
//! start-of-tick [`crate::entity::raid::RaidView`] snapshot; state changes are applied
//! by the world thread.

use mc_bamboo_core::{Aabb, BlockPos, Vec3, mth};
use mc_bamboo_data::{items, registries::banner_pattern, tags::block_tags};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{
    Mob,
    goals::{self, Flag},
    living,
};
use crate::{
    World,
    entity::{
        Entity, EntityUid, KindPublic,
        ctx::{BlockView, Command, EntityCtx},
    },
};

/// `PatrollingMonster` 和 `Raider` 的字段。
///
/// The fields of `PatrollingMonster` and `Raider`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Raider {
    /// `patrolTarget`。
    pub patrol_target: Option<BlockPos>,
    /// `patrolLeader`。
    pub patrol_leader: bool,
    /// `patrolling`。
    pub patrolling: bool,
    /// `Raider.wave`：袭击里的波次，也是存档键。
    ///
    /// `Raider.wave`: the wave this raider joined, also a save key.
    pub wave: i32,
    /// `Raider.canJoinRaid`。
    pub can_join_raid: bool,
    /// `getCurrentRaid()`：按实体上的 `RaidId` 关联本刻快照；`None` 表示不在袭击里。
    ///
    /// `getCurrentRaid()`: the raid id attached to the entity, matched against this
    /// tick's snapshot; `None` means no raid.
    pub raid_id: Option<i32>,
    /// `Raider.ticksOutsideRaid`。
    pub ticks_outside_raid: i32,
    /// `IS_CELEBRATING` 同步布尔（袭击者庆祝姿势）。
    pub celebrating: bool,
    /// `RaiderMoveThroughVillageGoal` 已到过的 POI（官方最多保留 3 个）。
    pub visited: [Option<BlockPos>; 3],
    /// `RaiderMoveThroughVillageGoal` 的卡住标志。
    pub stuck: bool,
    /// `ObtainRaidLeaderBannerGoal` 正在追的旗帜物品 uid。
    pub pursued_banner: Option<EntityUid>,
    /// `PathfindToRaidGoal` 的下一次招募刻（按实体 tickCount）。
    pub recruitment_tick: i32,
}

impl Raider {
    /// `setPatrolTarget`：设目标并开始巡逻。
    ///
    /// `setPatrolTarget`: set the target and start patrolling.
    pub(crate) const fn set_patrol_target(&mut self, target: BlockPos) {
        self.patrol_target = Some(target);
        self.patrolling = true;
    }

    /// `PatrollingMonster.setPatrolLeader`：官方还会把 `patrolling` 置真。
    pub(crate) const fn set_patrol_leader(&mut self, leader: bool) {
        self.patrol_leader = leader;
        self.patrolling = true;
    }

    /// `hasActiveRaid()`：有袭击、袭击还活着且本刻快照也是同一场。
    pub(crate) fn has_active_raid(&self, view: &dyn BlockView, position: Vec3) -> bool {
        raid_view(self, view, position).is_some_and(|raid| raid.active && !raid.is_stopped)
    }

    /// `getCurrentRaid()`：把实体上的 `RaidId` 和本刻的 `ServerLevel.getRaidAt` 对齐。
    ///
    /// `getCurrentRaid()`: match the saved/assigned `RaidId` against this tick's
    /// `ServerLevel.getRaidAt` snapshot.
    pub(crate) fn raid_view(
        &self,
        view: &dyn BlockView,
        position: Vec3,
    ) -> Option<crate::entity::raid::RaidView> {
        raid_view(self, view, position)
    }

    /// `PatrollingMonster.addAdditionalSaveData` 加 `Raider.addAdditionalSaveData`。
    ///
    /// `PatrollingMonster.addAdditionalSaveData` plus `Raider.addAdditionalSaveData`.
    pub(super) fn save(&self, out: &mut Vec<(String, Tag)>) {
        if let Some(pos) = self.patrol_target {
            out.push((
                "patrol_target".to_owned(),
                Tag::IntArray(vec![pos.x, pos.y, pos.z]),
            ));
        }
        out.push((
            "PatrolLeader".to_owned(),
            Tag::Byte(i8::from(self.patrol_leader)),
        ));
        out.push((
            "Patrolling".to_owned(),
            Tag::Byte(i8::from(self.patrolling)),
        ));
        out.push(("Wave".to_owned(), Tag::Int(self.wave)));
        out.push((
            "CanJoinRaid".to_owned(),
            Tag::Byte(i8::from(self.can_join_raid)),
        ));
        if let Some(id) = self.raid_id {
            out.push(("RaidId".to_owned(), Tag::Int(id)));
        }
    }

    /// 两层的 `readAdditionalSaveData`。
    ///
    /// The two `readAdditionalSaveData` layers.
    pub(super) fn load(tag: &Tag) -> Self {
        use crate::archive::tag;
        let target = tag::int_array(tag, "patrol_target");
        Self {
            patrol_target: (target.len() == 3)
                .then(|| BlockPos::new(target[0], target[1], target[2])),
            patrol_leader: tag::bool_or(tag, "PatrolLeader", false),
            patrolling: tag::bool_or(tag, "Patrolling", false),
            wave: tag::int_or(tag, "Wave", 0),
            can_join_raid: tag::bool_or(tag, "CanJoinRaid", false),
            raid_id: match tag::field(tag, "RaidId") {
                Some(Tag::Int(id)) => Some(*id),
                _ => None,
            },
            ..Self::default()
        }
    }
}

/// 本刻 `getCurrentRaid()`：实体记着 `RaidId` 且位置附近能查到同一场袭击。
fn raid_view(
    raider: &Raider,
    view: &dyn BlockView,
    position: Vec3,
) -> Option<crate::entity::raid::RaidView> {
    let id = raider.raid_id?;
    let here = view.raid_at(BlockPos::containing(position))?;
    (here.id == id).then_some(here)
}

/// `PatrollingMonster.removeWhenFarAway`：没在巡逻、或离最近玩家超过 128 格才会消失；
/// `Raider` 覆写为加入袭击时不消失。
///
/// `PatrollingMonster.removeWhenFarAway`: only when not patrolling, or more than 128
/// blocks from the nearest player; `Raider` keeps mobs inside a raid.
pub(super) fn removes_when_far_away(mob: &Mob, distance_sqr: f64) -> bool {
    !mob.raider.patrolling || distance_sqr > 16384.0
}

/// `PatrollingMonster.findPatrolTarget`：自己随机源取两次 `nextInt(1000)`。
///
/// `PatrollingMonster.findPatrolTarget`: two `nextInt(1000)` draws from the mob's random.
pub(crate) fn find_patrol_target(me: &mut Entity, mob: &mut Mob) {
    let at = me.block_position();
    let x = -500 + me.random.next_int_bounded(1000);
    let z = -500 + me.random.next_int_bounded(1000);
    mob.raider
        .set_patrol_target(BlockPos::new(at.x + x, at.y, at.z + z));
}

/// `PatrollingMonster.finalizeSpawn` 在 `Mob.finalizeSpawn` 之前的那一段：6% 当队长
/// （巡逻、事件、结构生成不抽），队长戴灾厄旗帜且必掉，巡逻生成的开始巡逻。
///
/// The part of `PatrollingMonster.finalizeSpawn` before `Mob.finalizeSpawn`: a 6% leader
/// roll (skipped for patrol, event and structure spawns), the always-dropped ominous
/// banner on a leader, and patrolling for patrol spawns.
pub(super) fn finalize_patrol(
    mob: &mut Mob,
    random: &dyn crate::random::RandomSource,
    reason: super::spawn::SpawnReason,
    can_be_leader: bool,
) {
    use super::spawn::SpawnReason;
    // 巡逻、事件、结构生成三种原因整段跳过，连随机数都不取（结构生成的唤魔者不会当队长）。
    // Patrol, event and structure spawns skip the roll entirely, draw included
    // (a structure-spawned evoker never leads).
    let rolls = !matches!(
        reason,
        SpawnReason::Patrol | SpawnReason::Event | SpawnReason::Structure
    );
    if rolls && random.next_float() < 0.06 && can_be_leader {
        mob.raider.patrol_leader = true;
    }
    if mob.raider.patrol_leader {
        mob.equipment.set(EquipmentSlot::Head, ominous_banner());
        mob.equipment.set_drop_chance(EquipmentSlot::Head, 2.0);
    }
    if reason == SpawnReason::Patrol {
        mob.raider.patrolling = true;
    }
}

/// `Raider.isCaptain()`：是巡逻队长，并且头上那件和灾厄旗帜 `ItemStack.matches`。
///
/// `Raider.isCaptain()`: a patrol leader whose head item `ItemStack.matches` the ominous
/// banner.
pub fn is_captain(mob: &Mob) -> bool {
    mob.raider.patrol_leader
        && mob
            .equipment
            .get(EquipmentSlot::Head)
            .matches(&ominous_banner())
}

/// `Raider.applyRaidBuffs`：卫道士套锋利、掠夺者套快速装填，其余袭击者不取数
/// 也不换装备。`enchant_odds` 是 `Raid.getEnchantOdds()`，`wave` 是这一波的编号。
///
/// `Raider.applyRaidBuffs`: vindicators get Sharpness and pillagers Quick Charge;
/// the other raiders draw nothing and keep their gear.
pub fn apply_raid_buffs(me: &mut Entity, mob: &mut Mob, enchant_odds: f32, wave: i32) {
    apply_raid_buffs_in(me, mob, enchant_odds, wave, None)
}

/// 根据刷出位置的局部难度套用世界里的袭击附魔。
/// Apply the world's raid providers with local difficulty at the spawn position.
pub fn apply_raid_buffs_in(
    me: &mut Entity,
    mob: &mut Mob,
    enchant_odds: f32,
    wave: i32,
    providers: Option<(&dyn crate::enchantment::EnchantmentProviders, f32)>,
) {
    if mob.mob_type == super::MobType::Vindicator {
        super::vindicator::apply_raid_buffs(me, mob, enchant_odds, wave, providers);
    } else if mob.mob_type == super::MobType::Pillager {
        super::pillager::apply_raid_buffs(me, mob, enchant_odds, wave, providers);
    }
}

/// 给物品加一条附魔（等级只升不降），照官方 `ItemEnchantments.Mutable.upgrade`。
///
/// Add one enchantment to a stack (raising a level only), mirroring vanilla
/// `ItemEnchantments.Mutable.upgrade`.
pub(crate) fn add_enchantment(stack: &mut ItemStack, name: &str, level: i32) {
    use mc_bamboo_data::registries::data_component_type::ENCHANTMENTS;
    use mc_bamboo_protocol::components::{ComponentValue, defaults};
    let Some(id) = crate::enchantment::id(name) else {
        return;
    };
    let mut levels = match defaults::resolve(stack.item, &stack.patch(), ENCHANTMENTS) {
        Some(ComponentValue::Enchantments(levels)) => levels.clone(),
        _ => Vec::new(),
    };
    match levels.iter_mut().find(|(existing, _)| *existing == id) {
        Some((_, old)) => *old = (*old).max(level),
        None => levels.push((id, level)),
    }
    crate::item_exchange::set_component(stack, ENCHANTMENTS, ComponentValue::Enchantments(levels));
}

/// `Raider.getOminousBannerInstance`：白旗加八层图案、隐藏图案提示、物品名和稀有度。
///
/// `Raid.getOminousBannerInstance`: a white banner with eight pattern layers, the hidden
/// pattern tooltip, the item name and the rarity.
pub fn ominous_banner() -> ItemStack {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{
        ComponentPatch, ComponentValue, PatchEntry, cursor::Holder, value::BannerLayer,
    };
    // `DyeColor` 的 ID：灰 7、淡灰 8、青 9、黑 15。
    // `DyeColor` ids: gray 7, light gray 8, cyan 9, black 15.
    const GRAY: i32 = 7;
    const LIGHT_GRAY: i32 = 8;
    const CYAN: i32 = 9;
    const BLACK: i32 = 15;
    let layers = [
        (banner_pattern::RHOMBUS, CYAN),
        (banner_pattern::STRIPE_BOTTOM, LIGHT_GRAY),
        (banner_pattern::STRIPE_CENTER, GRAY),
        (banner_pattern::BORDER, LIGHT_GRAY),
        (banner_pattern::STRIPE_MIDDLE, BLACK),
        (banner_pattern::HALF_HORIZONTAL, LIGHT_GRAY),
        (banner_pattern::CIRCLE, LIGHT_GRAY),
        (banner_pattern::BORDER, BLACK),
    ]
    .into_iter()
    // 写死的是核心 ID；包给旗帜图案重新编号时换成本世界的 ID，被藏掉的图案跳过（官方
    // `getOrThrow` 会在这里失败）。
    // These are core ids; a world whose packs renumber banner patterns uses its own ids, and a
    // hidden pattern is skipped (official `getOrThrow` fails here).
    .filter_map(|(pattern, color)| {
        Some(BannerLayer {
            pattern: Holder::Id(mc_bamboo_data::keyed::from_core(
                mc_bamboo_data::keyed::BANNER_PATTERN,
                pattern,
            )?),
            color,
        })
    })
    .collect();
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::BANNER_PATTERNS,
        PatchEntry::Set(ComponentValue::BannerPatterns(layers)),
    );
    patch.put(
        kinds::TOOLTIP_DISPLAY,
        PatchEntry::Set(ComponentValue::TooltipDisplay {
            hide_tooltip: false,
            hidden_components: vec![kinds::BANNER_PATTERNS],
        }),
    );
    patch.put(
        kinds::ITEM_NAME,
        PatchEntry::Set(ComponentValue::ItemName(
            mc_bamboo_protocol::text::Component::translate("block.minecraft.ominous_banner", []),
        )),
    );
    // `Rarity.UNCOMMON` 的 ID 是 1。
    // `Rarity.UNCOMMON` has id 1.
    patch.put(kinds::RARITY, PatchEntry::Set(ComponentValue::Rarity(1)));
    let (added, removed) = patch.to_opaque();
    ItemStack {
        added,
        removed,
        ..ItemStack::new(items::WHITE_BANNER, 1)
    }
}

/// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`：这一列最高的「挡运动或含
/// 流体、且不是树叶」的方块上面一格；整列都没有时是世界底部。逐格往下扫，和高度图的
/// 定义等价。
///
/// `getHeightmapPos(MOTION_BLOCKING_NO_LEAVES, pos).getY()`: one above the highest block
/// that blocks motion or holds fluid and is not leaves, or the world bottom for an empty
/// column. Scans downward, which is equivalent to the heightmap's definition.
pub(crate) fn no_leaves_height(
    state_at: impl Fn(BlockPos) -> crate::BlockState,
    min_y: i32,
    max_y: i32,
    x: i32,
    z: i32,
) -> i32 {
    for y in (min_y..=max_y).rev() {
        let state = state_at(BlockPos::new(x, y, z));
        // `MOTION_BLOCKING_NO_LEAVES` 的谓词就是这条标签加流体，标签里已经排除了树叶。
        // The `MOTION_BLOCKING_NO_LEAVES` predicate is this tag plus fluids; the tag
        // already excludes leaves.
        if state.is_tagged(block_tags::BLOCKS_MOTION_IN_HEIGHTMAP_NO_LEAVES)
            || !state.fluid().is_empty()
        {
            return y + 1;
        }
    }
    min_y
}

fn view_no_leaves_height(view: &dyn BlockView, x: i32, z: i32) -> i32 {
    no_leaves_height(
        |pos| view.block_state(pos),
        view.min_y(),
        view.max_y(),
        x,
        z,
    )
}

/// `AbstractIllager.RaiderOpenDoorGoal`（`OpenDoorGoal(mob, false)`）自己的
/// `DoorInteractGoal` 字段；和破门目标各有一份，不共用生物上的门状态。
///
/// The `DoorInteractGoal` fields of `AbstractIllager.RaiderOpenDoorGoal`
/// (`OpenDoorGoal(mob, false)`), kept apart from the break-door goal's.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenDoor {
    /// `doorPos`，初值 `BlockPos.ZERO`。
    pub pos: BlockPos,
    /// `hasDoor`。
    pub has_door: bool,
    /// `forgetTime`。
    pub forget_time: i32,
}

impl Default for OpenDoor {
    fn default() -> Self {
        Self {
            pos: BlockPos::new(0, 0, 0),
            has_door: false,
            forget_time: 0,
        }
    }
}

impl OpenDoor {
    /// `DoorInteractGoal.setOpen`：有门才交给 `DoorBlock.setOpen`（那边再查方块还是不是门、
    /// 开关状态是否不同）。
    ///
    /// `DoorInteractGoal.setOpen`: only with a door, handing over to `DoorBlock.setOpen`,
    /// which checks the block and the current state again.
    fn set_open(&self, me: &mut Entity, ctx: &mut dyn EntityCtx, open: bool) {
        if self.has_door {
            ctx.emit(
                crate::entity::ctx::Command::SetDoorOpen {
                    pos: self.pos,
                    open,
                },
                me,
            );
        }
    }
}

/// 掠夺者一支自己的目标。
///
/// The goals of the raider branch.
#[derive(Debug, Clone, PartialEq)]
pub enum RaiderGoal {
    /// `PatrollingMonster.LongDistancePatrolGoal(mob, speed, leaderSpeed)`。
    LongDistancePatrol {
        speed: f64,
        leader_speed: f64,
        cooldown_until: i64,
    },
    /// `Raider.HoldGroundAttackGoal(mob, hostileRadius)`。
    HoldGround { hostile_radius_sqr: f32 },
    /// `RangedCrossbowAttackGoal`。
    Crossbow(super::crossbow::CrossbowAttack),
    /// `LookAtPlayerGoal(mob, Mob.class, lookDistance)`：看最近的别的生物。
    ///
    /// `LookAtPlayerGoal(mob, Mob.class, lookDistance)`: watch the nearest other mob.
    LookAtMob {
        look_distance: f32,
        probability: f32,
        look_at: Option<EntityUid>,
        look_time: i32,
    },
    /// `Raider.ObtainRaidLeaderBannerGoal`（优先级 1）。
    ObtainBanner {
        /// 路径找不到的物品按官方缓存 600 刻；这里记 `(uid, 到期刻)`。
        unreachable: Vec<(EntityUid, i64)>,
        path: Option<Vec<BlockPos>>,
    },
    /// `PathfindToRaidGoal`（优先级 3）。
    PathfindToRaid,
    /// `Raider.RaiderMoveThroughVillageGoal(raider, 1.05, 1)`（优先级 4）。
    MoveThroughVillage { poi: Option<BlockPos> },
    /// `Raider.RaiderCelebration`（优先级 5）。
    Celebration,
    /// `AbstractIllager.RaiderOpenDoorGoal`（优先级 3，卫道士）。
    OpenDoor(OpenDoor),
    /// `Vindicator.VindicatorBreakDoorGoal`（优先级 2）。
    BreakDoor,
    /// `Vindicator.VindicatorJohnnyAttackGoal`（目标优先级 4）。
    Johnny {
        interval: i32,
        unseen_ticks: i32,
        found: Option<EntityUid>,
    },
}

/// 四个 `Raider` 通用目标和按官方优先级排好的构造。
impl RaiderGoal {
    /// `Raider.registerGoals` 的四个目标（按优先级）。
    pub(super) fn raid_goals() -> [(i32, Self); 4] {
        [
            (
                1,
                Self::ObtainBanner {
                    unreachable: Vec::new(),
                    path: None,
                },
            ),
            (3, Self::PathfindToRaid),
            (4, Self::MoveThroughVillage { poi: None }),
            (5, Self::Celebration),
        ]
    }
}

/// 把 `[(优先级, RaiderGoal)]` 包成 `Goal::Raider`，供各生物的 `goals()` 拼接。
///
/// Wraps `[(priority, RaiderGoal)]` into `Goal::Raider` for the per-mob `goals()`.
pub(super) fn raider_goals(goals: [(i32, RaiderGoal); 4]) -> Vec<(i32, goals::Goal)> {
    goals
        .into_iter()
        .map(|(priority, goal)| (priority, goals::Goal::Raider(goal)))
        .collect()
}

impl RaiderGoal {
    /// `LongDistancePatrolGoal(mob, 0.7, 0.595)`，`PatrollingMonster.registerGoals` 注册的那个。
    ///
    /// `LongDistancePatrolGoal(mob, 0.7, 0.595)` as `PatrollingMonster.registerGoals` adds it.
    pub(super) const fn patrol() -> Self {
        Self::LongDistancePatrol {
            speed: 0.7,
            leader_speed: 0.595,
            cooldown_until: -1,
        }
    }

    pub(super) const fn flags(&self) -> &'static [Flag] {
        match self {
            Self::LongDistancePatrol { .. } => &[Flag::Move],
            Self::HoldGround { .. } | Self::Crossbow(_) => &[Flag::Move, Flag::Look],
            Self::LookAtMob { .. } => &[Flag::Look],
            Self::ObtainBanner { .. }
            | Self::PathfindToRaid
            | Self::MoveThroughVillage { .. }
            | Self::Celebration => &[Flag::Move],
            // `OpenDoorGoal` 和 `DoorInteractGoal` 都不设标志位。
            Self::OpenDoor(_) | Self::BreakDoor => &[],
            Self::Johnny { .. } => &[Flag::Target],
        }
    }

    /// `requiresUpdateEveryTick`：守阵、弩和两个门目标（`DoorInteractGoal`）为真。
    ///
    /// `requiresUpdateEveryTick`: true for hold-ground, the crossbow goal and the two door
    /// goals (`DoorInteractGoal`).
    pub(super) const fn every_tick(&self) -> bool {
        matches!(
            self,
            Self::HoldGround { .. } | Self::Crossbow(_) | Self::BreakDoor | Self::OpenDoor(_)
        )
    }

    pub(super) const fn name(&self) -> &'static str {
        match self {
            Self::LongDistancePatrol { .. } => "LongDistancePatrolGoal",
            Self::HoldGround { .. } => "HoldGroundAttackGoal",
            Self::Crossbow(_) => "RangedCrossbowAttackGoal",
            Self::LookAtMob { .. } => "LookAtPlayerGoal",
            Self::ObtainBanner { .. } => "ObtainRaidLeaderBannerGoal",
            Self::PathfindToRaid => "PathfindToRaidGoal",
            Self::MoveThroughVillage { .. } => "RaiderMoveThroughVillageGoal",
            Self::Celebration => "RaiderCelebration",
            Self::OpenDoor(_) => "RaiderOpenDoorGoal",
            Self::BreakDoor => "VindicatorBreakDoorGoal",
            Self::Johnny { .. } => "VindicatorJohnnyAttackGoal",
        }
    }

    pub(super) fn can_use(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) -> bool {
        match self {
            Self::LongDistancePatrol { cooldown_until, .. } => {
                let on_cooldown = ctx.blocks().game_time() < *cooldown_until;
                mob.raider.patrolling
                    && goals::current_combat_target(me, mob, ctx).is_none()
                    && mob
                        .controlling_passenger(me.passengers.first().copied())
                        .is_none()
                    && mob.raider.patrol_target.is_some()
                    && !on_cooldown
            }
            Self::HoldGround { .. } => hold_ground_can_use(me, mob, ctx),
            Self::Crossbow(_) => super::crossbow::CrossbowAttack::can_use(me, mob, ctx),
            Self::LookAtMob {
                look_distance,
                probability,
                look_at,
                ..
            } => {
                if me.random.next_float() >= *probability {
                    return false;
                }
                *look_at = nearest_mob(me, mob, ctx, f64::from(*look_distance));
                look_at.is_some()
            }
            Self::ObtainBanner { unreachable, path } => {
                obtain_banner_can_use(me, mob, ctx, unreachable, path)
            }
            Self::PathfindToRaid => pathfind_can_use(me, mob, ctx),
            Self::MoveThroughVillage { poi } => {
                update_visited(mob);
                *poi = move_through_poi(me, mob, ctx);
                poi.is_some()
            }
            Self::Celebration => celebration_can_use(me, mob, ctx),
            // `RaiderOpenDoorGoal.canUse`：先 `OpenDoorGoal.canUse`（写自己的 `doorPos` /
            // `hasDoor`），再问 `hasActiveRaid()`。
            // `RaiderOpenDoorGoal.canUse`: `OpenDoorGoal.canUse` (writing its own `doorPos` /
            // `hasDoor`) before `hasActiveRaid()`.
            Self::OpenDoor(door) => {
                let Some((pos, wooden)) = super::goals::scan_door(me, mob, ctx.blocks()) else {
                    return false;
                };
                door.pos = pos;
                door.has_door = wooden;
                wooden && mob.raider.has_active_raid(ctx.blocks(), me.position)
            }
            Self::BreakDoor => {
                mob.raider.has_active_raid(ctx.blocks(), me.position)
                    && me.random.next_int_bounded(goals::reduced_tick_delay(10)) == 0
                    && super::goals::break_door_can_use(me, mob, ctx.blocks())
            }
            Self::Johnny {
                interval, found, ..
            } => {
                if !mob.vindicator.johnny {
                    return false;
                }
                if *interval > 0 && me.random.next_int_bounded(*interval) != 0 {
                    return false;
                }
                *found = goals::nearest_attackable_any(me, mob, ctx);
                found.is_some()
            }
        }
    }

    pub(super) fn can_continue(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) -> bool {
        match self {
            Self::LookAtMob {
                look_distance,
                look_at,
                look_time,
                ..
            } => {
                let Some((target, alive)) = look_at.and_then(|uid| goals::target_view(ctx, uid))
                else {
                    return false;
                };
                let limit = f64::from(*look_distance * *look_distance);
                alive && me.position.distance_to_sqr(target.position) <= limit && *look_time > 0
            }
            Self::ObtainBanner { .. } => {
                // 官方 `canContinueToUse` 查 `pathToBanner != null`（start 没清它），
                // 这里 `path` 字段在 `start` 里已经取走，改成查导航路径没走完。
                let Some(uid) = mob.raider.pursued_banner else {
                    return false;
                };
                if ctx.other(uid).is_none_or(|public| public.removed) {
                    return false;
                }
                !mob.navigation.is_done() && !cannot_pick_up_banner(me, mob, ctx)
            }
            Self::PathfindToRaid => {
                let Some(raid) = mob.raider.raid_view(ctx.blocks(), me.position) else {
                    return false;
                };
                raid.active
                    && !raid.is_over
                    && !ctx.blocks().poi_is_close_to_village(me.block_position(), 1)
            }
            Self::MoveThroughVillage { poi } => {
                let Some(pos) = *poi else {
                    return false;
                };
                !mob.navigation.is_done()
                    && goals::current_combat_target(me, mob, ctx).is_none()
                    && !goals::closer_to_center_than(
                        pos,
                        me.position,
                        mob.dimensions().0 as f64 + 1.0,
                    )
                    && !mob.raider.stuck
            }
            Self::Celebration => celebration_can_use(me, mob, ctx),
            Self::BreakDoor => {
                mob.raider.has_active_raid(ctx.blocks(), me.position)
                    && super::goals::break_door_can_continue(me, mob, ctx.blocks())
            }
            // `OpenDoorGoal(mob, closeDoor = false).canContinueToUse`：`closeDoor` 为假，
            // 开门后下一次检查就停下（`stop` 把门关上）。
            // `OpenDoorGoal(mob, closeDoor = false).canContinueToUse` is false, so the goal
            // stops at the next check and `stop` closes the door again.
            Self::OpenDoor(_) => false,
            Self::Johnny { unseen_ticks, .. } => {
                goals::target_still_seen(me, mob, ctx, unseen_ticks, 1.0, 60)
            }
            _ => self.can_use(me, mob, ctx),
        }
    }

    pub(super) fn start(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::LongDistancePatrol { .. } | Self::Crossbow(_) => {}
            Self::HoldGround { .. } => {
                mob.navigation.stop();
                shout(me, mob, ctx, false);
            }
            Self::LookAtMob { look_time, .. } => {
                *look_time = goals::reduced_tick_delay(40 + me.random.next_int_bounded(40));
            }
            Self::ObtainBanner { path, .. } => {
                if let Some(nodes) = path.take() {
                    let nav = living::nav_mob(me, mob, ctx.blocks());
                    let targets: Vec<BlockPos> = nodes;
                    let found =
                        mob.navigation
                            .create_path_to_targets(ctx.blocks(), &nav, &targets, 1);
                    // 官方 `moveTo(pathToBanner, 1.15F)`：速度倍率是 float `1.15F` 宽化的
                    // double `1.149999976158142`。
                    mob.navigation
                        .move_to_path(ctx.blocks(), &nav, found, f64::from(1.15_f32));
                }
            }
            Self::PathfindToRaid => {}
            Self::MoveThroughVillage { poi } => {
                if let Some(pos) = *poi {
                    mob.no_action_time = 0;
                    let nav = living::nav_mob(me, mob, ctx.blocks());
                    // 官方构造 `RaiderMoveThroughVillageGoal(this, 1.05F, 1)`：速度倍率是
                    // float `1.05F` 宽化成的 double `1.0499999523162842`，不是字面量 `1.05`。
                    mob.navigation.move_to(
                        ctx.blocks(),
                        &nav,
                        Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)),
                        f64::from(1.05_f32),
                    );
                    mob.raider.stuck = false;
                }
            }
            Self::Celebration => mob.raider.celebrating = true,
            Self::BreakDoor => {
                super::goals::break_door_start(me, mob, ctx.blocks());
                mob.no_action_time = 0;
            }
            // `OpenDoorGoal.start` 不调父类：`forgetTime = 20`，`setOpen(true)`。
            // `OpenDoorGoal.start` skips the superclass: `forgetTime = 20`, `setOpen(true)`.
            Self::OpenDoor(door) => {
                door.forget_time = 20;
                door.set_open(me, ctx, true);
            }
            Self::Johnny {
                found,
                unseen_ticks,
                ..
            } => {
                super::enderman::set_target(me, mob, *found);
                *unseen_ticks = 0;
                mob.no_action_time = 0;
            }
        }
    }

    pub(super) fn stop(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::LongDistancePatrol { .. } => {}
            Self::HoldGround { .. } => {
                if goals::current_combat_target(me, mob, ctx).is_some() {
                    shout(me, mob, ctx, true);
                    mob.aggressive = true;
                }
            }
            Self::Crossbow(goal) => goal.stop(me, mob, ctx),
            Self::LookAtMob { look_at, .. } => *look_at = None,
            Self::ObtainBanner { path, .. } => {
                *path = None;
                mob.raider.pursued_banner = None;
            }
            Self::MoveThroughVillage { poi } => {
                if let Some(pos) = *poi
                    && goals::closer_to_center_than(pos, me.position, 1.0)
                {
                    add_visited(mob, pos);
                }
                *poi = None;
            }
            Self::Celebration => mob.raider.celebrating = false,
            Self::PathfindToRaid => {}
            Self::BreakDoor => super::goals::break_door_stop(me, mob, ctx),
            Self::OpenDoor(door) => door.set_open(me, ctx, false),
            Self::Johnny { found, .. } => {
                super::enderman::set_target(me, mob, None);
                *found = None;
            }
        }
    }

    pub(super) fn tick(&mut self, me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
        match self {
            Self::LongDistancePatrol {
                speed,
                leader_speed,
                cooldown_until,
            } => patrol_tick(me, mob, ctx, *speed, *leader_speed, cooldown_until),
            Self::HoldGround { hostile_radius_sqr } => {
                hold_ground_tick(me, mob, ctx, *hostile_radius_sqr);
            }
            Self::Crossbow(goal) => goal.tick(me, mob, ctx),
            Self::LookAtMob {
                look_at, look_time, ..
            } => {
                let Some((target, alive)) = look_at.and_then(|uid| goals::target_view(ctx, uid))
                else {
                    return;
                };
                if alive {
                    mob.look.set_look_at(
                        target.position.x,
                        target.eye_y(),
                        target.position.z,
                        super::control::HEAD_ROT_SPEED as f32,
                        goals::max_head_x_rot(mob),
                    );
                    *look_time -= 1;
                }
            }
            Self::ObtainBanner { .. } => {
                let mut close = false;
                if let Some(uid) = mob.raider.pursued_banner {
                    ctx.with_other(uid, &mut |public| {
                        close = me.position.distance_to_sqr(public.position) < 1.414 * 1.414;
                    });
                }
                if close && let Some(uid) = mob.raider.pursued_banner {
                    // 官方 `Raider.pickUpItem` 的灾厄旗帜分支在目标里直接改自己（`mob`
                    // 在这里可用）；掉旧头盔、登记队长和移除掉落物在落地时对着旗帜当时的
                    // 状态做，并行驱动里别人先拿走了就换回去。
                    // The ominous banner branch of `Raider.pickUpItem` changes this raider
                    // here, where `mob` is available; dropping the old helmet, registering
                    // the leader and removing the item happen at commit against the banner as
                    // it is then, and are undone when someone took it first in the parallel
                    // driver.
                    let Some(banner) = ctx.other(uid).and_then(|public| match &public.kind {
                        crate::entity::KindPublic::Item { stack, .. } => Some(stack.clone()),
                        _ => None,
                    }) else {
                        return;
                    };
                    pick_up_leader_banner(me, mob, ctx, uid, &banner);
                }
            }
            Self::PathfindToRaid => pathfind_tick(me, mob, ctx),
            Self::MoveThroughVillage { poi } => {
                if !mob.navigation.is_done() {
                    return;
                }
                let Some(pos) = *poi else {
                    return;
                };
                let centre = Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y),
                    f64::from(pos.z) + 0.5,
                );
                let mut next =
                    goals::pos_towards(me, mob, ctx.blocks(), 16, 7, centre, 0.3141592741012573);
                if next.is_none() {
                    next =
                        goals::pos_towards(me, mob, ctx.blocks(), 8, 7, centre, 1.5707963705062866);
                }
                let Some(at) = next else {
                    mob.raider.stuck = true;
                    return;
                };
                let nav = living::nav_mob(me, mob, ctx.blocks());
                // 速度倍率同 `start`：float `1.05F` 宽化成的 double。
                mob.navigation
                    .move_to(ctx.blocks(), &nav, at, f64::from(1.05_f32));
            }
            Self::Celebration => {
                if !mob.silent && me.random.next_int_bounded(goals::reduced_tick_delay(100)) == 0 {
                    living::make_sound(me, mob, celebrate_sound(mob.mob_type));
                }
                // `RaiderCelebration.tick` 第二句是 `!isPassenger()`，不是「没有袭击」。
                if me.vehicle.is_none()
                    && me.random.next_int_bounded(goals::reduced_tick_delay(50)) == 0
                {
                    mob.jump.jump = true;
                }
            }
            Self::BreakDoor => super::goals::break_door_tick(me, mob, ctx),
            // `OpenDoorGoal.tick`：`forgetTime--`，再按 `DoorInteractGoal.tick` 记有没有走过门；
            // 开门方向从没被 `start` 设过（还是 0），`passed` 永远是假，这里不再存它。
            // `OpenDoorGoal.tick`: `forgetTime--`, then `DoorInteractGoal.tick`; the opening
            // direction is never set by this `start` (still 0), so `passed` stays false.
            Self::OpenDoor(door) => door.forget_time -= 1,
            Self::Johnny { .. } => {}
        }
    }
}

/// 袭击者自己的庆祝声，`RaiderCelebration.tick` 每 100 刻（折半）抽一次。
fn celebrate_sound(kind: super::MobType) -> &'static str {
    match kind {
        super::MobType::Pillager => "minecraft:entity.pillager.celebrate",
        super::MobType::Vindicator => "minecraft:entity.vindicator.celebrate",
        super::MobType::Ravager => "minecraft:entity.ravager.celebrate",
        super::MobType::Evoker => "minecraft:entity.evoker.celebrate",
        // 幻术师不在袭击波次表里，不会庆祝；这里给它环境音当占位（和官方
        // `Illusioner.getCelebrateSound()` 返回 `ILLUSIONER_AMBIENT` 一致）。
        super::MobType::Illusioner => "minecraft:entity.illusioner.ambient",
        _ => "minecraft:entity.witch.celebrate",
    }
}

/// `RaiderCelebration.canUse`：活着、没有目标、袭击判负（村民输）。
fn celebration_can_use(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    mob.health > 0.0
        && goals::current_combat_target(me, mob, ctx).is_none()
        && mob
            .raider
            .raid_view(ctx.blocks(), me.position)
            .is_some_and(|raid| raid.is_loss)
}

/// `Raider.pickUpItem` 的队长分支；其余旗帜回退到普通换装。
/// Handle a vacant raid captaincy, falling back to ordinary equipment for other banners.
pub(super) fn pick_up_leader_banner(
    me: &mut Entity,
    mob: &mut super::Mob,
    ctx: &mut dyn EntityCtx,
    uid: EntityUid,
    banner: &ItemStack,
) -> bool {
    if !banner.matches(&ominous_banner()) {
        return false;
    }
    let Some(raid) = mob.raider.raid_view(ctx.blocks(), me.position) else {
        return false;
    };
    let wave = mob.raider.wave;
    if !raid.active || raid.leaders.get(wave as usize).copied().unwrap_or(0) != 0 {
        return false;
    }
    let old = mob.equipment.get(EquipmentSlot::Head).clone();
    let chance = mob.equipment.drop_chance(EquipmentSlot::Head);
    // `!old.isEmpty()` 短路：旧头盔空着时不抽 `nextFloat`。
    // `!old.isEmpty()` short-circuits: no `nextFloat` for an empty head.
    let drop_old = !old.is_empty() && {
        let roll = (me.random.next_float() - 0.1_f32).max(0.0_f32);
        f64::from(roll) < f64::from(chance)
    };
    let was_leader = mob.raider.patrol_leader;
    // `setItemSlot(HEAD, banner)` 的 `onEquipItem`。 / `onEquipItem` of `setItemSlot(HEAD, banner)`.
    super::living::equip_event(me, ctx, &old, banner);
    mob.equipment.set(EquipmentSlot::Head, banner.clone());
    mob.equipment.set_drop_chance(EquipmentSlot::Head, 2.0);
    mob.raider.set_patrol_leader(true);
    ctx.emit(
        Command::RaiderPickUpBanner {
            item: uid,
            kind: mob.mob_type,
            old,
            old_drop_chance: chance,
            drop_old,
            was_leader,
            raid: Some((raid.id, wave)),
        },
        me,
    );
    true
}

/// `cannotPickUpBanner`：没有活跃袭击、袭击结束、不能当队长、已经戴着旗帜，
/// 或这一波还有活着的队长。
fn cannot_pick_up_banner(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    let Some(raid) = mob.raider.raid_view(ctx.blocks(), me.position) else {
        return true;
    };
    if !raid.active || raid.is_over {
        return true;
    }
    if matches!(
        mob.mob_type,
        super::MobType::Ravager | super::MobType::Witch
    ) {
        return true;
    }
    if mob
        .equipment
        .get(EquipmentSlot::Head)
        .matches(&ominous_banner())
    {
        return true;
    }
    let wave = mob.raider.wave.max(0) as usize;
    wave < raid.leaders.len()
        && raid.leaders[wave] != 0
        && ctx
            .other(raid.leaders[wave])
            .is_some_and(|public| !public.removed)
}

/// `ObtainRaidLeaderBannerGoal.canUse`：跟随距离内找可捡的灾厄旗帜掉落物，
/// 到不了的物品缓存 600 刻（`Int2LongOpenHashMap`）。
fn obtain_banner_can_use(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    unreachable: &mut Vec<(EntityUid, i64)>,
    path: &mut Option<Vec<BlockPos>>,
) -> bool {
    if cannot_pick_up_banner(me, mob, ctx) {
        return false;
    }
    let time = ctx.blocks().game_time();
    unreachable.retain(|(_, until)| *until > time);
    let range = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
    let mut candidates = Vec::new();
    ctx.for_each_other_in(me.bounding_box().inflate(range, 8.0, range), &mut |other| {
        if let crate::entity::KindPublic::Item {
            stack,
            pickup_delay,
            ..
        } = &other.kind
            && !other.removed
            && *pickup_delay == 0
            && stack.matches(&ominous_banner())
        {
            candidates.push((other.uid, other.position));
        }
    });
    let mut fresh = Vec::new();
    for (uid, position) in candidates {
        if unreachable.iter().any(|(blocked, _)| *blocked == uid) {
            fresh.push((uid, time + 600));
            continue;
        }
        let nav = living::nav_mob(me, mob, ctx.blocks());
        let found =
            mob.navigation
                .create_path(ctx.blocks(), &nav, BlockPos::containing(position), 1);
        if found.is_some_and(|p| p.reached) {
            *path = Some(vec![BlockPos::containing(position)]);
            mob.raider.pursued_banner = Some(uid);
            return true;
        }
        fresh.push((uid, time + 600));
    }
    *unreachable = fresh;
    false
}

/// `PathfindToRaidGoal.canUse`：没有目标、没有骑手控制、活跃袭击、不在村庄里。
fn pathfind_can_use(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> bool {
    goals::current_combat_target(me, mob, ctx).is_none()
        && mob
            .controlling_passenger(me.passengers.first().copied())
            .is_none()
        && mob
            .raider
            .raid_view(ctx.blocks(), me.position)
            .is_some_and(|raid| raid.active && !raid.is_over)
        && !ctx.blocks().poi_is_close_to_village(me.block_position(), 1)
}

/// `PathfindToRaidGoal.tick`：每 20 刻招募附近袭击者，没在寻路时朝袭击中心走。
fn pathfind_tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let Some(raid) = mob.raider.raid_view(ctx.blocks(), me.position) else {
        return;
    };
    if raid.active {
        if me.tick_count > mob.raider.recruitment_tick {
            mob.raider.recruitment_tick = me.tick_count + 20;
            // `recruitNearby`：16 格盒子里没有活跃袭击且能加入袭击的同类。
            let mut others = Vec::new();
            ctx.for_each_other_in(me.bounding_box().inflate(16.0, 16.0, 16.0), &mut |other| {
                if let crate::entity::KindPublic::Mob(public) = &other.kind
                    && public.mob_type.is_raider()
                    && !other.removed
                {
                    others.push(other.uid);
                }
            });
            if !others.is_empty() {
                ctx.emit(
                    Command::RaiderJoinRaid {
                        id: raid.id,
                        wave: mob.raider.wave,
                        others,
                    },
                    me,
                );
            }
        }
        if !mob.navigation.is_done() {
            return;
        }
        let centre = Vec3::new(
            f64::from(raid.center.x) + 0.5,
            f64::from(raid.center.y),
            f64::from(raid.center.z) + 0.5,
        );
        if let Some(at) =
            goals::default_random_pos_towards(me, mob, ctx.blocks(), 15, 4, centre, 1.5707964)
        {
            let nav = living::nav_mob(me, mob, ctx.blocks());
            mob.navigation.move_to(ctx.blocks(), &nav, at, 1.0);
        }
    }
}

/// `RaiderMoveThroughVillageGoal.updateVisited`：最多留 3 个已到过的 POI。
fn update_visited(mob: &mut Mob) {
    if mob.raider.visited[2].is_some() {
        mob.raider.visited.rotate_left(1);
        mob.raider.visited[2] = None;
    }
}

fn add_visited(mob: &mut Mob, pos: BlockPos) {
    for slot in &mut mob.raider.visited {
        if slot.is_none() {
            *slot = Some(pos);
            return;
        }
    }
}

/// `hasSuitablePoi`：半径 48 内随机挑一个没去过的 `home` POI，按官方洗牌顺序。
fn move_through_poi(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) -> Option<BlockPos> {
    let raid = mob.raider.raid_view(ctx.blocks(), me.position)?;
    if !raid.active || raid.is_over || goals::current_combat_target(me, mob, ctx).is_some() {
        return None;
    }
    let mask = super::villager::poi_name_mask("home");
    let mut list: Vec<BlockPos> = ctx
        .blocks()
        .poi_in_range(me.block_position(), 48, mask, 2)
        .into_iter()
        .map(|(_, pos)| pos)
        .filter(|pos| !mob.raider.visited.contains(&Some(*pos)))
        .collect();
    if list.is_empty() {
        return None;
    }
    for i in (1..list.len()).rev() {
        let j = me.random.next_int_bounded((i + 1) as i32) as usize;
        list.swap(i, j);
    }
    Some(list[0])
}

/// `HoldGroundAttackGoal.canUse`：没在袭击里、在巡逻、有目标、还没进攻击状态，并且上次打它的
/// 不是玩家。
///
/// `HoldGroundAttackGoal.canUse`: no raid, patrolling, a target, not yet aggressive, and
/// not last hurt by a player.
fn hold_ground_can_use(me: &Entity, mob: &Mob, ctx: &dyn EntityCtx) -> bool {
    mob.raider.patrolling
        && goals::current_combat_target(me, mob, ctx).is_some()
        && !mob.aggressive
        && mob
            .last_hurt_by_mob
            .is_none_or(|uid| goals::player_by_uid(ctx.blocks(), uid).is_none())
}

/// `HoldGroundAttackGoal.tick`：目标在敌对半径外就盯着它、五十分之一叫一声；进了半径就进攻。
///
/// `HoldGroundAttackGoal.tick`: outside the hostile radius stare at the target and grunt
/// one tick in fifty; inside it turn aggressive.
fn hold_ground_tick(me: &mut Entity, mob: &mut Mob, ctx: &dyn EntityCtx, radius_sqr: f32) {
    let Some(target) = goals::current_combat_target(me, mob, ctx) else {
        return;
    };
    if me.position.distance_to_sqr(target.position) > f64::from(radius_sqr) {
        mob.look.set_look_at(
            target.position.x,
            target.eye_y(),
            target.position.z,
            30.0,
            30.0,
        );
        if me.random.next_int_bounded(50) == 0 {
            living::play_ambient_sound(me, mob);
        }
    } else {
        mob.aggressive = true;
    }
}

/// `HoldGroundAttackGoal.start` / `stop` 里的喊话：`shoutTargeting`（非战斗、8 格、不看视线和
/// 隐身）选中的同伴拿到自己的目标，`stop` 时同伴还进攻击状态。
///
/// The shout of `HoldGroundAttackGoal.start` / `stop`: raiders picked by `shoutTargeting`
/// (non-combat, 8 blocks, no sight or invisibility test) take this mob's target, and on
/// `stop` they also turn aggressive.
fn shout(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx, aggressive: bool) {
    let Some(target) = mob.target else {
        return;
    };
    let mut others = Vec::new();
    ctx.for_each_other_in(me.bounding_box().inflate(8.0, 8.0, 8.0), &mut |other| {
        if let KindPublic::Mob(public) = &other.kind
            && public.mob_type.is_raider()
            && !other.removed
            && public.is_alive()
            && me.position.distance_to_sqr(other.position) <= 64.0
        {
            others.push(other.uid);
        }
    });
    if !others.is_empty() {
        ctx.emit(
            Command::RaiderShout {
                others,
                target,
                aggressive,
            },
            me,
        );
    }
}

/// 戴旗之前头上的东西，和 tick 里掷出的「掉不掉」。
///
/// What the raider wore before the banner, and the drop roll made in the tick.
pub(crate) struct OldHelmet {
    pub(crate) stack: ItemStack,
    pub(crate) drop_chance: f32,
    pub(crate) drop: bool,
    pub(crate) was_leader: bool,
}

/// 落地 [`Command::RaiderPickUpBanner`]。旗帜和队长身份在 tick 里已经戴上（`mob` 在那里）。
///
/// 旗帜还在（精确驱动永远如此）：按官方顺序掉旧头盔、登记本波队长、移除掉落物。并行驱动里
/// 别的袭击者先落地拿走了：这只什么也没捡到，头上换回旧头盔和它的掉落几率，队长身份恢复
/// 原样，不掉东西、不登记。`me` 在并行驱动里是完整实体；精确驱动里是占位，但走不到这条分支。
///
/// Applies [`Command::RaiderPickUpBanner`]. The banner and the captain flag were already
/// set in the tick, where `mob` is available.
///
/// While the banner is still there (always, under the precise driver): drop the old
/// helmet, register the wave leader and remove the item, in vanilla order. When another
/// raider committed first in the parallel driver and took it, this one picked nothing up:
/// its old helmet and drop chance come back, the captain flag returns to what it was, and
/// nothing drops or registers. `me` is complete in the parallel driver; under the precise
/// driver it is a placeholder, but that branch is never reached there.
pub(crate) fn apply_pick_up_banner(
    world: &mut World,
    me: &mut Entity,
    item: EntityUid,
    kind: super::MobType,
    old: OldHelmet,
    raid: Option<(i32, i32)>,
) {
    let mut stack = None;
    world.with_entity_mut(item, &mut |entity| {
        if !entity.removed
            && let Some(g) = entity.ground()
            && !g.stack.is_empty()
        {
            stack = Some((g.stack.clone(), g.thrower));
        }
    });
    let Some((banner, thrower)) = stack else {
        me.with_mob(|_, mob| {
            mob.equipment.set(EquipmentSlot::Head, old.stack);
            mob.equipment
                .set_drop_chance(EquipmentSlot::Head, old.drop_chance);
            mob.raider.set_patrol_leader(old.was_leader);
        });
        return;
    };
    if old.drop {
        world.drop_from_entity(me, me.position, old.stack);
    }
    let amount = banner.count;
    super::pickup::on_item_pickup(world, thrower, banner, me.id, kind);
    world.push_effect(crate::Effect::TakeItemEntity {
        item,
        taker: me.id,
        amount,
    });
    world.remove_entity(item);
    if let Some((id, wave)) = raid {
        world.push_effect(crate::Effect::RaidSetLeader {
            id,
            wave,
            leader: me.id,
        });
    }
}

/// 落地 [`Command::RaiderJoinRaid`]：把附近没参加袭击的袭击者登记进名册。
pub(crate) fn apply_join_raid(world: &mut World, others: &[EntityUid], id: i32, wave: i32) {
    for &other in others {
        world.with_entity_mut(other, &mut |entity| {
            entity.with_mob(|_, mob| {
                if mob.mob_type.is_raider() && mob.raider.raid_id.is_none() {
                    mob.raider.raid_id = Some(id);
                    mob.raider.wave = wave;
                    mob.raider.can_join_raid = true;
                    mob.raider.ticks_outside_raid = 0;
                }
            });
        });
    }
}

/// 落地 [`Command::RaiderShout`]：`entity.setTarget(target)`，`stop` 那次再
/// `setAggressive(true)`。
///
/// Applies [`Command::RaiderShout`]: `entity.setTarget(target)`, plus
/// `setAggressive(true)` for the `stop` call.
pub(crate) fn apply_shout(
    world: &mut World,
    others: &[EntityUid],
    target: EntityUid,
    aggressive: bool,
) {
    for &other in others {
        world.with_entity_mut(other, &mut |entity| {
            if let Some(mob) = entity.kind.mob_mut() {
                if !mob.set_attack_target(Some(target)) {
                    return;
                }
                if aggressive {
                    mob.aggressive = true;
                }
            }
        });
    }
}

/// `LongDistancePatrolGoal.findPatrolCompanions`：16 格盒子里别的 `PatrollingMonster`
/// （`canJoinPatrol()` 没有袭击时恒真）。
///
/// `LongDistancePatrolGoal.findPatrolCompanions`: the other `PatrollingMonster`s in the
/// 16-block box (`canJoinPatrol()` is always true without raids).
fn patrol_companions(me: &Entity, ctx: &dyn EntityCtx) -> Vec<EntityUid> {
    let mut others = Vec::new();
    ctx.for_each_other_in(me.bounding_box().inflate(16.0, 16.0, 16.0), &mut |other| {
        if let KindPublic::Mob(public) = &other.kind
            && public.mob_type.is_raider()
            && !other.removed
        {
            others.push(other.uid);
        }
    });
    others
}

/// `LongDistancePatrolGoal.tick`。
fn patrol_tick(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    speed: f64,
    leader_speed: f64,
    cooldown_until: &mut i64,
) {
    let patrol = super::pathfinding::Action::Inspect(super::pathfinding::Use::Patrol);
    // 独立寻路阶段：请求挂着时按「没有路径」等；结果到了才走成功 / 失败两支。
    let resuming = mob.navigation.replay_action() == Some(patrol);
    if !resuming {
        if !mob.navigation.is_done() {
            return;
        }
        if mob.navigation.awaiting() {
            return;
        }
    }
    let leader = mob.raider.patrol_leader;
    let companions = patrol_companions(me, ctx);
    let Some(target) = mob.raider.patrol_target else {
        return;
    };
    if mob.raider.patrolling && companions.is_empty() {
        mob.raider.patrolling = false;
    } else if leader && closer_to_center_than(target, me.position, 10.0) {
        find_patrol_target(me, mob);
    } else {
        let path_target = patrol_step(ctx.blocks(), me.position, target);
        let nav = living::nav_mob(me, mob, ctx.blocks());
        mob.navigation
            .set_next_action(super::pathfinding::Action::Inspect(
                super::pathfinding::Use::Patrol,
            ));
        let path = mob.navigation.create_path(
            ctx.blocks(),
            &nav,
            BlockPos::containing(Vec3::new(
                f64::from(path_target.x),
                f64::from(path_target.y),
                f64::from(path_target.z),
            )),
            1,
        );
        if mob.navigation.awaiting() {
            return;
        }
        let moved = path.is_some()
            && mob.navigation.move_to_path(
                ctx.blocks(),
                &nav,
                path,
                if leader { leader_speed } else { speed },
            );
        if !moved {
            move_randomly(me, mob, ctx.blocks(), speed);
            *cooldown_until = ctx.blocks().game_time() + 200;
        } else if leader {
            ctx.emit(
                Command::SetPatrolTarget {
                    others: companions,
                    target: path_target,
                },
                me,
            );
        }
    }
}

/// `Vec3i.closerToCenterThan`：到方块中心（三个轴都加 0.5）的距离。
///
/// `Vec3i.closerToCenterThan`: the distance to the block centre (0.5 on all three axes).
fn closer_to_center_than(pos: BlockPos, at: Vec3, distance: f64) -> bool {
    let dx = f64::from(pos.x) + 0.5 - at.x;
    let dy = f64::from(pos.y) + 0.5 - at.y;
    let dz = f64::from(pos.z) + 0.5 - at.z;
    dx * dx + dy * dy + dz * dz < distance * distance
}

/// `LongDistancePatrolGoal.tick` 里算下一段路的终点：把「自己到远处目标」的向量按
/// `yRot(90.0F)` 转一下（官方传的是 90 弧度）、缩到 0.4 加回目标，再朝它走 10 格，
/// 落到 `MOTION_BLOCKING_NO_LEAVES` 高度图上。
///
/// The next leg of `LongDistancePatrolGoal.tick`: rotate the self-to-target vector with
/// `yRot(90.0F)` (vanilla passes 90 radians), scale by 0.4, add the target back, walk 10
/// blocks towards that and snap to the `MOTION_BLOCKING_NO_LEAVES` heightmap.
fn patrol_step(view: &dyn BlockView, position: Vec3, target: BlockPos) -> BlockPos {
    let far = Vec3::new(
        f64::from(target.x) + 0.5,
        f64::from(target.y),
        f64::from(target.z) + 0.5,
    );
    let distance = position.subtract(far);
    let cos = f64::from(mth::cos(f64::from(90.0_f32)));
    let sin = f64::from(mth::sin(f64::from(90.0_f32)));
    let rotated = Vec3::new(
        distance.x * cos + distance.z * sin,
        distance.y,
        distance.z * cos - distance.x * sin,
    );
    let far = rotated.scale(0.4).add(far);
    let step = far.subtract(position).normalize().scale(10.0).add(position);
    let at = BlockPos::containing(step);
    BlockPos::new(at.x, view_no_leaves_height(view, at.x, at.z), at.z)
}

/// `LongDistancePatrolGoal.moveRandomly`：自己随机源取两次 `nextInt(16)`。
///
/// `LongDistancePatrolGoal.moveRandomly`: two `nextInt(16)` draws from the mob's random.
fn move_randomly(me: &mut Entity, mob: &mut Mob, view: &dyn BlockView, speed: f64) -> bool {
    let at = me.block_position();
    let x = at.x - 8 + me.random.next_int_bounded(16);
    let z = at.z - 8 + me.random.next_int_bounded(16);
    let y = view_no_leaves_height(view, x, z);
    let nav = living::nav_mob(me, mob, view);
    mob.navigation.move_to(
        view,
        &nav,
        Vec3::new(f64::from(x), f64::from(y), f64::from(z)),
        speed,
    )
}

/// 落地 [`Command::SetPatrolTarget`]：队长给同伴 `setPatrolTarget(pathTarget)`。
///
/// Applies [`Command::SetPatrolTarget`]: the leader's `setPatrolTarget(pathTarget)` on
/// its companions.
pub(crate) fn apply_patrol_target(world: &mut World, others: &[EntityUid], target: BlockPos) {
    for &other in others {
        world.with_entity_mut(other, &mut |entity| {
            if let Some(mob) = entity.kind.mob_mut()
                && mob.mob_type.is_raider()
            {
                mob.raider.set_patrol_target(target);
            }
        });
    }
}

/// `LookAtPlayerGoal.canUse` 的非玩家分支：`getEntitiesOfClass(Mob.class,
/// bb.inflate(d, 3, d))` 里过了 `lookAtContext`（非战斗、`d` 格、看得见）的最近一只，
/// 距离从它的脚量到自己的眼睛。`d` 格按目标的 `getVisibilityPercent(this)` 缩放
/// （隐身、潜行、头上戴的同类头颅），下限 2 格。
///
/// The non-player branch of `LookAtPlayerGoal.canUse`: the nearest of
/// `getEntitiesOfClass(Mob.class, bb.inflate(d, 3, d))` passing `lookAtContext`
/// (non-combat, `d` blocks, in sight), measured from its feet to this mob's eyes. The `d`
/// blocks scale by the target's `getVisibilityPercent(this)` (invisibility, sneaking, a
/// matching head), with a floor of 2.
fn nearest_mob(me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx, range: f64) -> Option<EntityUid> {
    let eye = Vec3::new(me.position.x, living::eye_y(me, mob), me.position.z);
    let observer = Some(mob.mob_type.entity_type());
    let mut candidates: Vec<(EntityUid, Vec3, f64)> = Vec::new();
    ctx.for_each_other_in(me.bounding_box().inflate(range, 3.0, range), &mut |other| {
        if let KindPublic::Mob(public) = &other.kind
            && !other.removed
            && public.is_alive()
        {
            candidates.push((
                other.uid,
                other.position,
                public.visibility_percent(observer),
            ));
        }
    });
    let mut best = -1.0_f64;
    let mut found = None;
    for (uid, position, visibility) in candidates {
        let limit = mth::java_max(range * visibility, 2.0);
        if me.position.distance_to_sqr(position) > limit * limit {
            continue;
        }
        let Some((target, _)) = goals::target_view(ctx, uid) else {
            continue;
        };
        if !living::has_line_of_sight(me, mob, ctx.blocks(), uid, target.eye_position()) {
            continue;
        }
        let distance = position.distance_to_sqr(eye);
        if best == -1.0 || distance < best {
            best = distance;
            found = Some(uid);
        }
    }
    found
}

/// 搜索盒：`AABB.unitCubeFromLowerCorner(position).inflate(within, 10, within)`。
///
/// The search box `AABB.unitCubeFromLowerCorner(position).inflate(within, 10, within)`.
fn alert_area(at: Vec3, within: f64) -> Aabb {
    Aabb::new(at.x, at.y, at.z, at.x + 1.0, at.y + 1.0, at.z + 1.0).inflate(within, 10.0, within)
}

/// `HurtByTargetGoal.alertOthers`（`Pillager` 的 `setAlertOthers()`）：跟随距离内别的同类
/// 把攻击者当目标，已有目标的由落地函数跳过。
///
/// `HurtByTargetGoal.alertOthers` (`setAlertOthers()` on the pillager): the same kind
/// within follow range targets the attacker; the apply step skips those with a target.
pub(super) fn alert_same_kind(me: &mut Entity, mob: &Mob, ctx: &mut dyn EntityCtx) {
    let Some(enemy) = mob.last_hurt_by_mob else {
        return;
    };
    let within = mob
        .attributes
        .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
    let kind = mob.mob_type;
    let mut others = Vec::new();
    ctx.for_each_other_in(alert_area(me.position, within), &mut |other| {
        if let KindPublic::Mob(public) = &other.kind
            && public.mob_type == kind
        {
            others.push(other.uid);
        }
    });
    if !others.is_empty() {
        ctx.emit(Command::AlertMobs { others, enemy }, me);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `LookAtPlayerGoal(Mob.class, d)` 的 `lookAtContext` 是 `forNonCombat().range(d)`：
    /// 范围乘目标的 `getVisibilityPercent`（下限 2 格）。6 格外的僵尸在 8 格内看得到，
    /// 隐身后范围缩成 `8 × 0.7 × 0.1 = 0.56`、取下限 2 格，就看不到了。
    ///
    /// `lookAtContext` is `forNonCombat().range(d)`: the range scales by the target's
    /// `getVisibilityPercent` with a 2 block floor. A zombie 6 blocks away is seen within 8
    /// blocks, but once invisible the range shrinks to `max(8 × 0.7 × 0.1, 2) = 2`.
    #[test]
    fn look_at_mob_scales_the_range_by_visibility() {
        use crate::{BlockTicks, World, entity::ctx::PreciseCtx, testing::TestLevel};
        use mc_bamboo_data::registries::mob_effect;
        for (invisible, expected) in [(false, true), (true, false)] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let mut zombie =
                Entity::by_mob_type(super::super::MobType::Zombie, Vec3::new(6.5, 64.0, 0.5));
            if invisible {
                zombie.with_mob(|_, mob| {
                    mob.effects.add(super::super::effects::EffectInstance::new(
                        mob_effect::INVISIBILITY,
                        200,
                    ));
                });
            }
            let zombie = world.spawn_entity(zombie);
            let mut me =
                Entity::by_mob_type(super::super::MobType::Pillager, Vec3::new(0.5, 64.0, 0.5));
            me.id = 9000;
            let found = me
                .with_mob(|me, mob| {
                    let ctx = PreciseCtx::new(&mut world, me.id);
                    nearest_mob(me, mob, &ctx, 8.0)
                })
                .expect("a pillager is a mob");
            assert_eq!(found == Some(zombie), expected, "invisible {invisible}");
        }
    }

    /// 卫道士的 `RaiderOpenDoorGoal`（`OpenDoorGoal(mob, false)`）：撞墙、路径没走完、
    /// 头顶是木门、在进行中的袭击里才启动；启动开门，`closeDoor` 为假所以马上不再继续，
    /// `stop` 再把门关上。破门目标共用的生物门状态不受影响。
    ///
    /// The vindicator's `RaiderOpenDoorGoal` (`OpenDoorGoal(mob, false)`): it starts only
    /// when blocked, with an unfinished path, a wooden door overhead and an active raid;
    /// `start` opens the door, `closeDoor = false` ends it at the next check and `stop`
    /// closes the door again. The break-door state on the mob is left alone.
    #[test]
    fn raider_open_door_opens_and_closes_the_door() {
        use crate::{
            BlockState, BlockTicks, World, entity::ctx::PreciseCtx, entity::mob::path, state,
            testing::TestLevel,
        };
        let mut level = TestLevel::new();
        level.raid = Some(crate::entity::raid::RaidView {
            id: 5,
            center: BlockPos::new(0, 64, 0),
            has_first_wave_spawned: true,
            is_between_waves: false,
            is_victory: false,
            active: true,
            is_over: false,
            is_loss: false,
            is_stopped: false,
            enchant_odds: 0.0,
            leaders: [0; 8],
            leader_count: 0,
        });
        let door = BlockPos::new(0, 65, 0);
        level.set(door, BlockState(mc_bamboo_data::blocks::OAK_DOOR));
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut me =
            Entity::by_mob_type(super::super::MobType::Vindicator, Vec3::new(0.5, 64.0, 0.5));
        me.id = crate::entity::FIRST_ENTITY_ID;
        me.horizontal_collision = true;
        me.with_mob(|me, mob| {
            mob.navigation.path = Some(path::Path {
                nodes: vec![path::Node {
                    x: 9,
                    y: 64,
                    z: 0,
                    heap_idx: -1,
                    g: 0.0,
                    h: 0.0,
                    f: 0.0,
                    came_from: None,
                    closed: false,
                    walked_distance: 0.0,
                    cost_malus: 0.0,
                    path_type: mc_bamboo_data::PathType::Walkable,
                }],
                next_node_index: 0,
                target: BlockPos::new(9, 64, 0),
                dist_to_target: 0.0,
                reached: false,
                debug: None,
            });
            let break_state = (mob.door_pos, mob.has_door);
            let mut ctx = PreciseCtx::new(&mut world, me.id);
            let mut goal = RaiderGoal::OpenDoor(OpenDoor::default());
            assert!(!goal.can_use(me, mob, &mut ctx), "not in the raid");
            mob.raider.raid_id = Some(5);
            assert!(goal.can_use(me, mob, &mut ctx));
            assert!(goal.every_tick());
            assert_eq!((mob.door_pos, mob.has_door), break_state);
            goal.start(me, mob, &mut ctx);
            assert!(ctx.blocks().block_state(door).get(state::OPEN));
            assert!(!goal.can_continue(me, mob, &mut ctx));
            goal.tick(me, mob, &mut ctx);
            assert!(matches!(&goal, RaiderGoal::OpenDoor(d) if d.forget_time == 19));
            goal.stop(me, mob, &mut ctx);
            assert!(!ctx.blocks().block_state(door).get(state::OPEN));
            // 门的上方一格是空气时不启动（头顶不是门）。
            // Nothing overhead but air: the goal does not start.
            me.position = Vec3::new(0.5, 66.0, 0.5);
            assert!(!goal.can_use(me, mob, &mut ctx));
        })
        .expect("a vindicator is a mob");
    }

    /// `PatrollingMonster.finalizeSpawn`：巡逻、事件、结构生成三种原因不抽队长，一个随机数都不取；
    /// 命令生成照常 6% 抽。
    ///
    /// Patrol, event and structure spawns skip the leader roll and draw nothing;
    /// command spawns roll 6% as usual.
    #[test]
    fn structure_spawns_never_roll_a_patrol_leader() {
        use crate::entity::mob::spawn::SpawnReason;
        let mut leaders = 0;
        // 小而连续的种子在 `java.util.Random` 里第一个数几乎一样，种子从另一个源里取。
        // Small consecutive seeds give near-identical first draws in
        // `java.util.Random`, so take seeds from another source.
        let seeds = crate::random::LegacyRandom::new(7);
        for _ in 0..400 {
            let seed = seeds.next_long();
            for reason in [
                SpawnReason::Structure,
                SpawnReason::Event,
                SpawnReason::Patrol,
            ] {
                let random = crate::random::LegacyRandom::new(seed);
                let mut mob = Mob::new(super::super::MobType::Evoker);
                finalize_patrol(&mut mob, &random, reason, true);
                assert!(!mob.raider.patrol_leader, "{reason:?} 不抽队长");
                assert_eq!(
                    random.next_long(),
                    crate::random::LegacyRandom::new(seed).next_long(),
                    "{reason:?} 不取随机数"
                );
            }
            let random = crate::random::LegacyRandom::new(seed);
            let mut mob = Mob::new(super::super::MobType::Evoker);
            finalize_patrol(&mut mob, &random, SpawnReason::Command, true);
            leaders += usize::from(mob.raider.patrol_leader);
        }
        assert!(
            (10..50).contains(&leaders),
            "命令生成 400 次里约 24 个队长：{leaders}"
        );
    }

    /// 存档键和官方两层的 `addAdditionalSaveData` 一致，缺省值读回来不变。
    ///
    /// The save keys match the two vanilla layers and defaults round-trip.
    #[test]
    fn save_keys_round_trip() {
        let state = Raider {
            patrol_target: Some(BlockPos::new(12, 70, -340)),
            patrol_leader: true,
            patrolling: true,
            wave: 3,
            can_join_raid: true,
            raid_id: Some(7),
            ..Raider::default()
        };
        let mut out = Vec::new();
        state.save(&mut out);
        let keys: Vec<&str> = out.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "patrol_target",
                "PatrolLeader",
                "Patrolling",
                "Wave",
                "CanJoinRaid",
                "RaidId"
            ]
        );
        assert_eq!(Raider::load(&Tag::Compound(out)), state);
        let mut out = Vec::new();
        Raider::default().save(&mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(Raider::load(&Tag::Compound(out)), Raider::default());
    }

    /// 并行驱动里两名袭击者看的是同一份快照，算阶段都戴上了同一面旗帜。落地按 uid
    /// 顺序：先到的拿走旗帜，后到的发现旗帜已经没了，头上要换回原来的头盔、不当队长，
    /// 世界里的灾厄旗帜只能有一面。
    ///
    /// In the parallel driver two raiders see one snapshot and both put the same banner
    /// on during compute. Commits run in uid order: the first takes it, the second finds
    /// it gone and must get its old helmet back and stay a follower, so only one ominous
    /// banner exists.
    #[test]
    fn two_raiders_do_not_both_wear_the_same_banner() {
        use crate::{
            entity::{EntityKind, ctx},
            testing::TestLevel,
            ticks::BlockTicks,
            world::World,
        };
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let item = world.spawn_entity(Entity::ground_item_with_delta(
            Vec3::new(0.5, 64.0, 0.5),
            ominous_banner(),
            Vec3::default(),
        ));
        let helmet = ItemStack::new(items::IRON_HELMET, 1);
        let mut raiders: Vec<Entity> = (0..2)
            .map(|index| {
                let mut entity =
                    Entity::by_mob_type(super::super::MobType::Pillager, Vec3::new(0.5, 64.0, 0.5));
                entity.id = 100 + index;
                entity.with_mob(|_, mob| {
                    mob.equipment.set(EquipmentSlot::Head, ominous_banner());
                    mob.raider.set_patrol_leader(true);
                });
                entity
            })
            .collect();
        for raider in &mut raiders {
            ctx::apply(
                ctx::Command::RaiderPickUpBanner {
                    kind: super::super::MobType::Pillager,
                    item,
                    old: helmet.clone(),
                    old_drop_chance: 0.085,
                    drop_old: false,
                    was_leader: false,
                    raid: None,
                },
                raider,
                &mut world,
            );
        }
        let worn = raiders
            .iter()
            .filter(|raider| {
                raider.kind.mob().is_some_and(|mob| {
                    mob.equipment
                        .get(EquipmentSlot::Head)
                        .matches(&ominous_banner())
                })
            })
            .count();
        let on_ground = world
            .live_entities()
            .iter()
            .filter(|entity| matches!(entity.kind, EntityKind::Item(_)) && !entity.removed)
            .count();
        assert_eq!(worn + on_ground, 1, "one banner in the world");
        let second = raiders[1].kind.mob().unwrap();
        assert!(!second.raider.patrol_leader);
        assert_eq!(second.equipment.get(EquipmentSlot::Head), &helmet);
    }

    /// 灾厄旗帜是白旗，八层图案按官方顺序。
    ///
    /// The ominous banner is a white banner with the eight vanilla layers in order.
    #[test]
    fn ominous_banner_has_eight_layers() {
        use mc_bamboo_data::registries::data_component_type::BANNER_PATTERNS;
        use mc_bamboo_protocol::components::{ComponentValue, defaults};
        let banner = ominous_banner();
        assert_eq!(banner.item, items::WHITE_BANNER);
        let patch = banner.patch();
        let Some(ComponentValue::BannerPatterns(layers)) =
            defaults::resolve(banner.item, &patch, BANNER_PATTERNS)
        else {
            panic!("no banner patterns");
        };
        assert_eq!(layers.len(), 8);
        assert_eq!(layers[0].color, 9);
        assert_eq!(layers[7].color, 15);
    }

    /// 队长要同时是巡逻队长并且戴着灾厄旗帜；普通白旗不算。
    ///
    /// A captain is a patrol leader wearing the ominous banner; a plain white banner
    /// does not count.
    #[test]
    fn a_leader_with_the_banner_is_a_captain() {
        let mut mob = Mob::new(super::super::MobType::Pillager);
        assert!(!is_captain(&mob));
        mob.raider.patrol_leader = true;
        assert!(!is_captain(&mob));
        mob.equipment.set(EquipmentSlot::Head, ominous_banner());
        assert!(is_captain(&mob));
        mob.equipment
            .set(EquipmentSlot::Head, ItemStack::new(items::WHITE_BANNER, 1));
        assert!(!is_captain(&mob));
    }

    /// 巡逻中的生物在 128 格内不会按距离消失。
    ///
    /// A patrolling mob does not despawn by distance within 128 blocks.
    #[test]
    fn patrolling_mobs_stay_within_128_blocks() {
        let mut mob = Mob::new(super::super::MobType::Pillager);
        assert!(removes_when_far_away(&mob, 100.0));
        mob.raider.patrolling = true;
        assert!(!removes_when_far_away(&mob, 16384.0));
        assert!(removes_when_far_away(&mob, 16384.5));
    }

    /// 高度图跳过树叶，落在挡运动的方块上面。
    ///
    /// The heightmap skips leaves and rests on the motion-blocking block.
    #[test]
    fn no_leaves_height_skips_leaves() {
        use mc_bamboo_data::blocks;
        let state_at = |pos: BlockPos| {
            crate::BlockState(match pos.y {
                64 => blocks::STONE,
                66 => blocks::OAK_LEAVES,
                _ => blocks::AIR,
            })
        };
        assert_eq!(no_leaves_height(state_at, -64, 319, 0, 0), 65);
        let empty = |_: BlockPos| crate::BlockState(blocks::AIR);
        assert_eq!(no_leaves_height(empty, -64, 319, 0, 0), -64);
    }
}
