//! 中立生物的持久愤怒：官方 `NeutralMob` 接口里和种类无关的部分。
//!
//! 北极熊先用；狼、蜜蜂、末影人、僵尸猪灵这些实现 `NeutralMob` 的种类可以直接复用：
//! 状态放在 [`Mob::anger`]，每刻在自己的 `tick` 末尾调 [`update`]，存读盘调
//! [`write_nbt`] / [`read_nbt`]。
//!
//! Persistent anger of neutral mobs: the species-independent part of vanilla
//! `NeutralMob`. Polar bears use it first; wolves, bees, endermen and other
//! `NeutralMob`s can reuse it. State lives in [`Mob::anger`]; call [`update`] at the end
//! of the mob's tick and [`write_nbt`] / [`read_nbt`] when saving.

use mc_bamboo_nbt::Tag;

use super::{Mob, goals, nbt};
use crate::entity::{
    Entity, EntityUid, KindPublic,
    ctx::{BlockView, Command, EntityCtx, PlayerView},
};

/// 同一维度内玩家死亡的位置和持久身份。
/// The location and persistent identity of a player dying in this dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerDeath {
    /// 死亡那一刻所在的方块。 / Block occupied at the instant of death.
    pub pos: mc_bamboo_core::BlockPos,
    /// 死者的 UUID。 / UUID of the deceased.
    pub uuid: [u8; 16],
}

impl PlayerDeath {
    /// `ServerPlayer.tellNeutralMobsThatIDied` 使用单位方块盒。
    /// The unit block box used by `ServerPlayer.tellNeutralMobsThatIDied`.
    pub fn area(self) -> mc_bamboo_core::Aabb {
        mc_bamboo_core::Aabb::new(0., 0., 0., 1., 1., 1.)
            .at(self.pos)
            .inflate(32., 10., 32.)
    }

    /// 只访问空间索引命中的六类生物，只重写记着死者的行。
    /// Visit the six indexed neutral types and rewrite only rows remembering this player.
    pub fn notify(self, store: &mut crate::entity::Entities) {
        use super::MobType::*;
        use crate::entity::store::KindState;
        let types =
            [Bee, IronGolem, PolarBear, Wolf, Enderman, ZombifiedPiglin].map(|t| t.entity_type());
        let mut targets = Vec::new();
        store.for_each_of_types_in(self.area(), &types, &mut |entity| {
            if !entity.removed
                && let Some(row) = store.row_of(entity.uid).and_then(|i| store.row_at(i))
                && let KindState::Mob(mob) = &row.state.kind
                && persistent_target(mob) == Some(self.uuid)
            {
                targets.push(entity.uid);
            }
        });
        for uid in targets {
            store.with_mut(uid, |entity| {
                entity.with_mob(|me, mob| self.forgive(me, mob));
            });
        }
    }

    /// 正在攻击玩家的生物可能暂时借出了实体表。
    /// The mob attacking the player may be checked out of the entity store.
    pub(in crate::entity) fn forgive(self, me: &mut Entity, mob: &mut Mob) {
        if persistent_target(mob) != Some(self.uuid) {
            return;
        }
        match mob.mob_type {
            super::MobType::Enderman => super::enderman::stop_being_angry(me, mob),
            super::MobType::Wolf => super::wolf::stop_being_angry(me, mob),
            _ => {
                stop_being_angry(mob);
                if mob.mob_type == super::MobType::Bee {
                    mob.bee.anger_end_time = NO_ANGER_END_TIME;
                }
            }
        }
        mob.last_hurt_by_mob_timestamp = me.tick_count;
    }
}

fn persistent_target(mob: &Mob) -> Option<[u8; 16]> {
    match mob.mob_type {
        super::MobType::Enderman => mob.enderman.angry_at,
        super::MobType::Wolf => mob.wolf.angry_at,
        _ => mob.anger.target,
    }
}

/// 读档当刻解析到的活物，可作为仇恨引用，即使不能成为战斗目标。
/// Living entity resolved at load, even if unsuitable as a combat target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LoadedTarget {
    pub(in crate::entity) uid: EntityUid,
    pub(in crate::entity) kind: Option<super::MobType>,
    pub(in crate::entity) attackable: bool,
}

impl LoadedTarget {
    /// 已发布生物，不加载区块。 / An already published mob, without loading chunks.
    pub fn mob(entity: &crate::entity::EntityPublic) -> Option<Self> {
        if entity.removed || !matches!(entity.kind, KindPublic::Mob(_)) {
            return None;
        }
        crate::entity::identity::Claim::row(entity).living()
    }

    /// 已登录玩家的 `Mob.asValidTarget` 条件。 / Player conditions for `Mob.asValidTarget`.
    pub fn player(view: PlayerView) -> Self {
        Self {
            uid: view.uid,
            kind: None,
            attackable: view.alive && !view.creative && !view.spectator,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AngerRead {
    pub(super) remaining: Option<i32>,
    resolved: Option<LoadedTarget>,
}

pub(super) fn begin_read(me: &mut Entity, mob: &mut Mob, input: &Tag) {
    use super::MobType::*;
    use crate::archive::tag;
    if !matches!(
        mob.mob_type,
        Bee | IronGolem | PolarBear | Enderman | Wolf | ZombifiedPiglin
    ) {
        return;
    }
    let remaining = if tag::field(input, "anger_end_time")
        .and_then(|t| tag::java_i64(t).ok())
        .is_none()
    {
        tag::field(input, "AngerTime").and_then(|t| tag::java_i32(t).ok())
    } else {
        None
    };
    mob.anger_read = (remaining.is_some() || persistent_target(mob).is_some()).then(|| {
        Box::new(AngerRead {
            remaining,
            resolved: None,
        })
    });
    if persistent_target(mob).is_none() {
        super::enderman::set_target(me, mob, None);
    }
}

impl Mob {
    /// 仇恨引用或旧式相对计时仍需要世界上下文。
    /// The reference or legacy relative time still needs world context.
    pub fn needs_anger_read(&self) -> bool {
        self.anger_read.is_some()
    }

    /// 读档后、发布前要从世界解析的持久引用。
    /// A persistent reference to resolve between decoding and publication.
    pub fn angry_at_to_resolve(&self) -> Option<[u8; 16]> {
        self.anger_read
            .as_ref()
            .and_then(|_| persistent_target(self))
    }

    /// 柱交付时保存查找结果；实体随机种子分配后再执行种类的 setTarget。
    /// Keep the lookup until the mob has its entity seed for species-specific setTarget.
    pub fn prepare_loaded_anger(&mut self, now: i64, difficulty: i32, found: Option<LoadedTarget>) {
        let uuid = persistent_target(self);
        let Some(pending) = self.anger_read.as_mut() else {
            return;
        };
        if let Some(ticks) = pending.remaining.take() {
            let end = now.wrapping_add(i64::from(ticks));
            match self.mob_type {
                super::MobType::Wolf => self.wolf.anger_end_time = end,
                super::MobType::Enderman => self.enderman.anger_end_time = end,
                _ => {
                    self.anger.end_time = end;
                    if self.mob_type == super::MobType::Bee {
                        self.bee.anger_end_time = end;
                    }
                }
            }
        }
        pending.resolved = found.map(|mut target| {
            target.attackable &= !(target.kind.is_none() && difficulty == 0
                || self.mob_type == super::MobType::Wolf
                    && self.tame.owner.is_some()
                    && self.tame.owner == uuid
                || self.mob_type == super::MobType::IronGolem
                    && (target.kind == Some(super::MobType::Creeper)
                        || target.kind.is_none() && self.iron_golem.is_player_created()));
            target
        });
    }
}

/// 查找发生在读档当刻。后续 AI 只看本岛，远端目标进入本岛后可按持久 UUID 重新获得。
/// Lookup is at load time. Later AI sees its own island and can reacquire the persistent UUID locally.
pub(crate) fn finish_read(me: &mut Entity, mob: &mut Mob) {
    let Some(read) = mob.anger_read.take() else {
        return;
    };
    let found = read.resolved.map(|target| target.uid);
    super::zombified_piglin::before_set_target(me, mob, mob.target.is_some(), found);
    super::enderman::install_target(me, mob, found);
    mob.target = read
        .resolved
        .filter(|target| target.attackable)
        .map(|target| target.uid);
}

/// `NeutralMob.NO_ANGER_END_TIME`。
const NO_ANGER_END_TIME: i64 = -1;

/// `persistentAngerEndTime` 和 `persistentAngerTarget`。
///
/// `persistentAngerEndTime` and `persistentAngerTarget`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Anger {
    /// 愤怒结束的绝对时刻（`World::game_time` 的时基，岛合并时平移）。Java 字段的初值是 0。
    ///
    /// The absolute game time the anger ends at (the `World::game_time` base, shifted when
    /// islands merge). The Java field starts at 0.
    pub end_time: i64,
    /// 愤怒对象的 UUID（`EntityReference`）。
    ///
    /// The UUID of the anger target (an `EntityReference`).
    pub target: Option<[u8; 16]>,
}

impl Anger {
    /// `NeutralMob.isAngry`：结束时刻为正且还没到。
    ///
    /// `NeutralMob.isAngry`: the end time is positive and still ahead.
    pub const fn is_angry(&self, now: i64) -> bool {
        self.end_time > 0 && self.end_time - now > 0
    }

    /// 岛合并时平移结束时刻；0 和 -1 是「没有」的标记，不动。
    ///
    /// Shifts the end time when islands merge; 0 and -1 mean "none" and stay.
    pub(super) const fn rebase(&mut self, delta: i64) {
        if self.end_time > 0 {
            self.end_time = self.end_time.saturating_add(delta);
        }
    }
}

/// `Mob.target` 这一刻指向的活物：UUID、是不是玩家、是不是已经死了。查不到（离岛）时是 `None`。
///
/// The living thing `Mob.target` points at: UUID, whether it is a player and whether it is
/// dead. `None` when it cannot be found (off this island).
struct RawTarget {
    uuid: Option<[u8; 16]>,
    player: Option<PlayerView>,
    dead: bool,
}

fn raw_target(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<RawTarget> {
    if let Some(player) = goals::player_by_uid(ctx.blocks(), uid) {
        return Some(RawTarget {
            uuid: player.uuid,
            dead: !player.alive,
            player: Some(player),
        });
    }
    let other = ctx.other(uid)?;
    let KindPublic::Mob(public) = &other.kind else {
        return None;
    };
    Some(RawTarget {
        uuid: Some(other.uuid),
        player: None,
        dead: !public.is_alive(),
    })
}

/// `NeutralMob.isValidPlayerTarget`：非创造、非旁观的玩家，且不是和平难度。
///
/// `NeutralMob.isValidPlayerTarget`: a non-creative, non-spectator player outside peaceful.
fn valid_player_target(player: &PlayerView, difficulty: i32) -> bool {
    !player.creative && !player.spectator && difficulty != 0
}

/// `NeutralMob.stopBeingAngry`：忘掉打过自己的生物、愤怒对象和当前目标。
///
/// `NeutralMob.stopBeingAngry`: forget the last attacker, the anger target and the target.
pub(super) fn stop_being_angry(mob: &mut Mob) {
    mob.last_hurt_by_mob = None;
    mob.last_hurt_by_mob_ref = None;
    mob.anger.target = None;
    mob.set_attack_target(None);
    mob.anger.end_time = NO_ANGER_END_TIME;
}

/// `NeutralMob.updatePersistentAnger(level, stayAngryIfTargetPresent)`。`remaining` 是
/// `startPersistentAngerTimer` 抽的刻数（`PERSISTENT_ANGER_TIME.sample(random)`），由种类给。
///
/// `NeutralMob.updatePersistentAnger(level, stayAngryIfTargetPresent)`. `remaining` draws
/// the species' `PERSISTENT_ANGER_TIME.sample(random)` for `startPersistentAngerTimer`.
pub(super) fn update(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &dyn EntityCtx,
    stay_angry_if_target_present: bool,
    remaining: fn(&mut Entity) -> i64,
) {
    let now = ctx.blocks().game_time();
    let difficulty = ctx.blocks().difficulty();
    let previous = mob.target.and_then(|uid| raw_target(ctx, uid));
    let anger_target = mob.anger.target;
    // 目标是别的生物、已经死了、又正好是愤怒对象：消气。
    // A dead mob target that is also the anger target ends the anger.
    if let Some(previous) = &previous
        && previous.dead
        && previous.player.is_none()
        && anger_target.is_some()
        && anger_target == previous.uuid
    {
        stop_being_angry(mob);
        return;
    }
    // `getTarget()`：打不了的目标读成 null。
    // `getTarget()`: a target that cannot be attacked reads as null.
    let target = previous.filter(|_| goals::combat_target(me, mob, ctx).is_some());
    if let Some(target) = &target {
        let new_target = anger_target.is_none() || anger_target != target.uuid;
        if new_target {
            mob.anger.target = target.uuid;
        }
        if new_target || stay_angry_if_target_present {
            mob.anger.end_time = now + remaining(me);
        }
    }
    let valid_player = target
        .as_ref()
        .and_then(|target| target.player.as_ref())
        .is_some_and(|player| valid_player_target(player, difficulty));
    if anger_target.is_some()
        && !mob.anger.is_angry(now)
        && (!valid_player || !stay_angry_if_target_present)
    {
        stop_being_angry(mob);
    }
    // 愤怒对象是创造 / 旁观的玩家，或者难度是和平：消气。官方这里用的是进函数时读到的对象。
    // A creative or spectator anger target, or peaceful difficulty, ends the anger. Vanilla
    // tests the reference it read on entry.
    if let Some(uuid) = anger_target
        && let Some(player) = player_by_uuid(ctx, uuid)
        && (player.creative || player.spectator || difficulty == 0)
    {
        stop_being_angry(mob);
    }
}

fn player_by_uuid(ctx: &dyn EntityCtx, uuid: [u8; 16]) -> Option<PlayerView> {
    let mut found = None;
    ctx.blocks().for_each_player(&mut |player| {
        if player.uuid == Some(uuid) {
            found = Some(*player);
        }
    });
    found
}

/// 对特定玩家的愤怒，以及无目标时规则开启的全体玩家愤怒。
/// Anger at a specific player, or at all players while the rule is enabled and no target is set.
pub(super) fn is_angry_at_player(mob: &Mob, player: &PlayerView, view: &dyn BlockView) -> bool {
    valid_player_target(player, view.difficulty())
        && player.alive
        && (mob.anger.target.is_some() && mob.anger.target == player.uuid
            || mob.anger.target.is_none()
                && mob.anger.is_angry(view.game_time())
                && view.block_game_rules().universal_anger)
}

pub(super) fn should_reset(mob: &Mob, ctx: &dyn EntityCtx, last: i32) -> bool {
    mob.last_hurt_by_mob_timestamp > last
        && ctx.blocks().block_game_rules().universal_anger
        && mob
            .last_hurt_by_mob
            .is_some_and(|id| goals::player_by_uid(ctx.blocks(), id).is_some())
}

pub(super) fn reset(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, alert: bool) {
    let now = ctx.blocks().game_time();
    refresh(me, mob, now);
    if alert {
        let pos = me.position;
        let range = mob
            .attributes
            .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
        let area =
            mc_bamboo_core::Aabb::new(pos.x, pos.y, pos.z, pos.x + 1.0, pos.y + 1.0, pos.z + 1.0)
                .inflate(range, 10.0, range);
        let mut others = Vec::new();
        ctx.for_each_other_of_types_in(area, &[mob.mob_type.entity_type()], &mut |other| {
            if other.uid != me.id && !other.removed {
                others.push(other.uid);
            }
        });
        if !others.is_empty() {
            ctx.emit(Command::RefreshUniversalAnger { others, now }, me);
        }
    }
}

pub(in crate::entity) fn refresh(me: &mut Entity, mob: &mut Mob, now: i64) {
    if mob.mob_type == super::MobType::Enderman {
        super::enderman::refresh_anger(me, mob, now);
    } else if mob.mob_type == super::MobType::Wolf {
        super::wolf::stop_being_angry(me, mob);
        super::wolf::start_persistent_anger_timer(me, mob, now);
    } else {
        stop_being_angry(mob);
        mob.anger.end_time = now + i64::from(400 + me.random.next_int_bounded(381));
        if mob.mob_type == super::MobType::Bee {
            // 蜜蜂同步的 `DATA_ANGER_END_TIME` 当场跟上，不等自己下一刻的 `customServerAiStep`。
            // The bee's synced `DATA_ANGER_END_TIME` follows at once.
            mob.bee.anger_end_time = mob.anger.end_time;
        }
    }
}

/// `NeutralMob.addPersistentAngerSaveData`：`anger_end_time` 一定写，`angry_at` 有才写。
///
/// `NeutralMob.addPersistentAngerSaveData`: `anger_end_time` always, `angry_at` when set.
pub(super) fn write_nbt(mob: &Mob, out: &mut Vec<(String, Tag)>) {
    out.push(("anger_end_time".to_owned(), Tag::Long(mob.anger.end_time)));
    if let Some(uuid) = &mob.anger.target {
        out.push(("angry_at".to_owned(), nbt::uuid_tag(uuid)));
    }
}

/// 解码持久字段；世界查找与旧版计时换算在实体发布前完成。
/// Decode persistent fields before world lookup and legacy time conversion at publication.
pub(super) fn read_nbt(mob: &mut Mob, tag: &Tag) {
    mob.anger.end_time = crate::archive::tag::long_or(tag, "anger_end_time", NO_ANGER_END_TIME);
    mob.anger.target = nbt::uuid_field(tag, "angry_at");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::mob::MobType;

    #[test]
    fn new_mobs_resolve_anger_across_islands_and_dimensions() {
        use crate::{
            BlockTicks, World,
            entity::{EntityIds, EntityStore, mob::spawn},
            testing::TestLevel,
        };
        use mc_bamboo_core::{BlockPos, DimId, Vec3};
        let ids = EntityIds::new();
        let mut near = TestLevel::new();
        near.set_entities(EntityStore::with_ids(ids.clone()));
        let mut far = EntityStore::with_ids(ids.clone());
        let mut nether = EntityStore::with_ids(ids.clone());
        nether.set_dimension(DimId::Nether);
        let uuid = 77u128.to_be_bytes();
        let mut cow = Entity::cow(Vec3::new(4096.5, 65.0, 0.5));
        cow.set_uuid(uuid);
        let away = nether.spawn(cow.clone());
        let local = far.spawn(cow);
        assert_ne!(away, local);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut near, &mut ticks);
        let pos = Vec3::new(0.5, 65.0, 0.5);
        let fields = vec![
            ("angry_at".to_owned(), Tag::IntArray(vec![0, 0, 0, 77])),
            ("anger_end_time".to_owned(), Tag::Long(145)),
        ];
        let data = Tag::Compound(fields.clone());
        let mut check = |expected| {
            let tree =
                spawn::prepare_summon(&mut world, "minecraft:zombified_piglin", pos, Some(&data))
                    .unwrap();
            let cmd = tree.add_to_world(&mut world).unwrap();
            let egg = spawn::spawn_item_use_egg(
                &mut world,
                MobType::ZombifiedPiglin,
                BlockPos::containing(pos),
                false,
                false,
                None,
                Some(&fields),
            );
            for uid in [cmd, egg] {
                let e = world.entity(uid).unwrap();
                let mob = e.kind.mob().unwrap();
                assert_eq!(mob.anger.target, Some(uuid));
                assert_eq!(mob.target, expected);
            }
        };
        check(Some(local));
        far.with_mut(local, |e| e.kind.mob_mut().unwrap().health = 0.0);
        check(None);
        let mut restored = far.get(local).unwrap();
        restored.kind.mob_mut().unwrap().health = 5.0;
        far.reload(local, restored.split(), None);
        check(Some(local));
        far.remove(local);
        check(Some(away));
        nether.remove(away);
        check(None);
        ids.claim_player(DimId::End, uuid, 2).unwrap();
        let mut end = EntityStore::with_ids(ids);
        end.set_dimension(DimId::End);
        for active in [true, false, true] {
            end.update_player_target(&uuid, 2, active);
            check(active.then_some(2));
        }
    }

    #[test]
    fn anger_lasts_until_the_end_time() {
        let anger = Anger {
            end_time: 100,
            target: None,
        };
        assert!(anger.is_angry(99));
        assert!(!anger.is_angry(100));
        // Java 字段的初值 0 和 -1 都不算生气。
        // Neither the Java default 0 nor -1 counts as angry.
        assert!(!Anger::default().is_angry(-5));
    }

    #[test]
    fn rebase_moves_only_real_end_times() {
        let mut anger = Anger {
            end_time: 100,
            target: None,
        };
        anger.rebase(50);
        assert_eq!(anger.end_time, 150);
        let mut none = Anger {
            end_time: NO_ANGER_END_TIME,
            target: None,
        };
        none.rebase(50);
        assert_eq!(none.end_time, NO_ANGER_END_TIME);
    }

    #[test]
    fn save_data_round_trips() {
        let mut mob = Mob::new(MobType::PolarBear);
        mob.anger = Anger {
            end_time: 1234,
            target: Some([7; 16]),
        };
        let mut entries = Vec::new();
        write_nbt(&mob, &mut entries);
        let mut loaded = Mob::new(MobType::PolarBear);
        read_nbt(&mut loaded, &Tag::Compound(entries));
        assert_eq!(loaded.anger, mob.anger);
        // 没有键时结束时刻是 -1。
        // Without the key the end time is -1.
        read_nbt(&mut loaded, &Tag::Compound(Vec::new()));
        assert_eq!(loaded.anger.end_time, NO_ANGER_END_TIME);
        assert_eq!(loaded.anger.target, None);
    }
}
