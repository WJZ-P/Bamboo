//! `BedBlock`、`StrawBedBlock`，官方的共同父类是 `AbstractBedBlock`。
//!
//! 规则是维度层的 `bed_rule` / `straw_bed_rule`（[`Level::dimension`](crate::Level::dimension)）。
//! 主世界的 `canSleep` 是 `when_dark`（官方 `Level.isDarkOutside` 读 `getSkyDarken()`），
//! 右键完整的床会走 `ServerPlayer.startSleepInBed` 的全部条件；成功后床的 `occupied` 置位，
//! 失败时按 `BedSleepingProblem` 给玩家发快捷栏提示。玩家睡姿、重生点、睡眠统计和醒来
//! 由游戏层处理，方块侧只把结果放进 `Effect::SleepInBed`。
//! 下界和末地的规则 `destroyOnUse` 为真：右键普通床会拆掉床再爆炸，草垫只是碎掉。
//!
//! The rules are the dimension layer's `bed_rule` / `straw_bed_rule`. In the Nether
//! and the End `destroyOnUse` holds: a bed is removed and explodes, a straw bed breaks.

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{
    Block, BlockClass,
    dimension::{BedRule, BedRuleTest},
    sounds::sound_event,
};

use crate::{
    behaviour::{Behaviour, Plain, common::default_state},
    context::{Actor, PlaceContext, UseContext},
    interact::InteractionResult,
    level::{BedProblem, Effect},
    state::{BED_PART, BedPart, BlockState, HORIZONTAL_FACING, OCCUPIED},
    world::{UPDATE_ALL, UPDATE_SUPPRESS_DROPS, World},
};

/// `AbstractBedBlock`。
pub(super) struct Bed;

/// `getNeighbourDirection`：另一半在哪个方向。
fn neighbour_direction(part: BedPart, facing: Direction) -> Direction {
    if part == BedPart::Foot {
        facing
    } else {
        facing.opposite()
    }
}

/// 官方 `ServerPlayer.isReachableBedBlock`：玩家离床（或另一半）水平 3 格、垂直 2 格以内。
///
/// Official `ServerPlayer.isReachableBedBlock`: within 3 blocks horizontally and
/// 2 blocks vertically of the bed (or its other half).
fn reachable(actor: &Actor, pos: BlockPos) -> bool {
    let center_x = f64::from(pos.x) + 0.5;
    let center_z = f64::from(pos.z) + 0.5;
    (actor.position.x - center_x).abs() <= 3.0
        && (actor.position.y - f64::from(pos.y)).abs() <= 2.0
        && (actor.position.z - center_z).abs() <= 3.0
}

/// `ServerPlayer.freeAt`：这一格不让人窒息就能站。
///
/// `ServerPlayer.freeAt`: a non-suffocating block.
fn free_at(world: &World, pos: BlockPos) -> bool {
    !world.block_state(pos).is_suffocating()
}

/// `ServerPlayer.bedBlocked`：床尾和床头正上方有一格被挡住。
///
/// `ServerPlayer.bedBlocked`: either the space above the foot or above the
/// head is blocked.
fn bed_blocked(world: &World, pos: BlockPos, facing: Direction) -> bool {
    let above = pos.above();
    !free_at(world, above) || !free_at(world, above.relative(facing.opposite()))
}

/// 草垫和普通床各自取维度与时间线叠加后的规则。
/// Straw beds and regular beds use separate rules after dimension and timeline layers.
pub(crate) fn bed_rule(world: &World, state: BlockState) -> BedRule {
    crate::timeline::bed_rule(
        world.dimension(),
        state.class() == BlockClass::StrawBedBlock,
        || world.level().clock_ticks(),
    )
}

/// `BedRule.Rule.test(level)`：`when_dark` 读 `Level.isDarkOutside()`。
pub(crate) fn rule_holds(world: &World, test: BedRuleTest) -> bool {
    match test {
        BedRuleTest::Always => true,
        BedRuleTest::WhenDark => world.is_dark_outside(),
        BedRuleTest::Never => false,
    }
}

/// 床头的实际睡眠高度。草床用相连床脚的形状。
/// Sleep height at the head, using the connected foot shape for straw beds.
pub fn sleep_height(blocks: &dyn crate::entity::ctx::BlockView, pos: BlockPos) -> Option<f64> {
    let state = blocks.block_state(pos);
    if !state.is_a(mc_bamboo_data::BlockAncestor::AbstractBedBlock) {
        return None;
    }
    let (state, pos) =
        if state.class() == BlockClass::StrawBedBlock && state.get(BED_PART) == BedPart::Head {
            let foot = pos.relative(state.get(HORIZONTAL_FACING).opposite());
            let other = blocks.block_state(foot);
            if !other.is_same_block(state) || other.get(BED_PART) != BedPart::Foot {
                return None;
            }
            (other, foot)
        } else {
            (state, pos)
        };
    crate::shape::outline_boxes(state, pos)
        .iter()
        .map(|b| b.max_y)
        .reduce(f64::max)
}

impl World<'_> {
    /// `Player.tick` 在玩家脚下的床变得不能睡时起床。
    /// Player.tick wakes a sleeper if the bed at their feet no longer permits sleep.
    pub fn bed_denies_sleep(&self, pos: BlockPos) -> bool {
        let state = self.block_state(pos);
        state.is_a(mc_bamboo_data::BlockAncestor::AbstractBedBlock)
            && !rule_holds(self, bed_rule(self, state).can_sleep)
    }

    /// 解除床的占用并执行离床规则，返回移除前的朝向。
    /// Vacate the bed and apply its leave rule, preserving its original facing.
    pub(crate) fn vacate_bed(&mut self, pos: BlockPos) -> Option<mc_bamboo_core::Direction> {
        if !self.is_loaded(pos) {
            return None;
        }
        let state = self.block_state(pos);
        if !state.is_a(mc_bamboo_data::BlockAncestor::AbstractBedBlock) {
            return None;
        }
        let facing = state.get(HORIZONTAL_FACING);
        self.set_block_and_update(pos, state.with(OCCUPIED, false));
        if state.class() == BlockClass::StrawBedBlock && bed_rule(self, state).destroy_on_leave {
            destroy_on_use(state, self, pos);
        }
        Some(facing)
    }

    /// 解除占用，执行草床的离床规则，再按玩家碰撞箱寻找下床处。
    /// Vacate the bed, apply its leave rule and find a safe standing position.
    pub fn leave_player_bed(
        &mut self,
        pos: BlockPos,
        yaw: f32,
    ) -> Option<crate::respawn::RespawnSpot> {
        let facing = self.vacate_bed(pos)?;
        let border = self.world_border();
        let body = crate::entity::mob::villager::DismountBody {
            height: crate::respawn::PLAYER_HEIGHT,
            player_border: Some(&border),
        };
        let position =
            crate::entity::mob::villager::find_stand_up_position(self, pos, facing, yaw, body)
                .unwrap_or_else(|| {
                    Vec3::new(
                        f64::from(pos.x) + 0.5,
                        f64::from(pos.y) + 1.1,
                        f64::from(pos.z) + 0.5,
                    )
                });
        Some(crate::respawn::RespawnSpot {
            position,
            yaw: crate::respawn::look_at_yaw(position, pos),
            pitch: 0.0,
        })
    }
}

fn wake_occupying_villager(world: &mut World, head: BlockPos) -> bool {
    let mut first = None;
    let area = crate::shape::Aabb::new(0.0, 0.0, 0.0, 1.0, 1.0, 1.0).at(head);
    let villager = mc_bamboo_data::registries::entity_type::VILLAGER;
    world
        .level()
        .for_each_entity_of_types_in(area, &[villager], &mut |other| {
            if let crate::entity::KindPublic::Mob(mob) = &other.kind
                && mob.sleeping_pos.is_some()
                && !other.removed
                && first.is_none()
            {
                first = Some(other.uid);
            }
        });
    first
        .and_then(|uid| {
            world.run_on_mob(uid, |me, mob, ctx| {
                crate::entity::mob::villager::stop_sleeping(me, mob, None, ctx)
            })
        })
        .is_some()
}

/// `BedBlock.destroyOnUse` / `StrawBedBlock.destroyOnUse`，`head` 是床头。
///
/// 普通床：`removeBlock(head)`，床尾随形状更新一起没了（官方随后再查一次床尾，那时已经是
/// 空气）；然后在床头中心按 `bad_respawn_point` 爆炸，强度 5、带火、`BLOCK` 交互。
/// 草垫：`destroyBed` 先放 `straw_bed.break_leave`，再把床头换成空气。
///
/// `BedBlock.destroyOnUse` / `StrawBedBlock.destroyOnUse` at the head. A bed removes the
/// head (the foot follows through the shape update) and explodes at the head centre:
/// power 5, fire, `BLOCK` interaction, `bad_respawn_point` damage. A straw bed plays
/// `straw_bed.break_leave` and turns the head into air.
fn destroy_on_use(state: BlockState, world: &mut World, head: BlockPos) -> InteractionResult {
    if state.class() == BlockClass::StrawBedBlock {
        world.play_block_sound(
            head,
            sound_event("minecraft:block.straw_bed.break_leave"),
            1.0,
            1.0,
        );
        world.set_block_and_update(head, BlockState::AIR);
        return InteractionResult::SuccessServer;
    }
    world.remove_block(head);
    let foot = head.relative(state.get(HORIZONTAL_FACING).opposite());
    if world.block_state(foot).is_same_block(state) {
        world.remove_block(foot);
    }
    let center = Vec3::new(
        f64::from(head.x) + 0.5,
        f64::from(head.y) + 0.5,
        f64::from(head.z) + 0.5,
    );
    world.explode_bad_respawn_point(center, None);
    InteractionResult::SuccessServer
}

impl Behaviour for Bed {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let facing = ctx.horizontal_direction();
        let head = ctx.clicked_pos().relative(facing);
        let free = world.block_state(head).can_be_replaced(ctx, world)
            && world.is_within_world_border(head);
        free.then(|| default_state(block).with(HORIZONTAL_FACING, facing))
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        let part = state.get(BED_PART);
        if direction != neighbour_direction(part, state.get(HORIZONTAL_FACING)) {
            return Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor);
        }
        if neighbor.is_same_block(state) && neighbor.get(BED_PART) != part {
            state.with(OCCUPIED, neighbor.get(OCCUPIED))
        } else {
            BlockState::AIR
        }
    }

    fn set_placed_by(&self, state: BlockState, world: &mut World, pos: BlockPos, _placer: &Actor) {
        let head = pos.relative(state.get(HORIZONTAL_FACING));
        world.set_block_and_update(head, state.with(BED_PART, BedPart::Head));
    }

    fn player_will_destroy(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        player: &Actor,
    ) -> BlockState {
        if state.get(BED_PART) == BedPart::Foot {
            remove_head_silently(state, world, pos);
        }
        Plain.player_will_destroy(state, world, pos, player)
    }

    /// `AbstractBedBlock.useWithoutItem` → `ServerPlayer.startSleepInBed`。
    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        let part = state.get(BED_PART);
        let facing = state.get(HORIZONTAL_FACING);
        let direction = neighbour_direction(part, facing);
        let other = world.block_state(ctx.clicked_pos().relative(direction));
        // 不是一整张床：官方 `CONSUME`，不进玩家的睡觉流程。
        if !other.is_same_block(state) || other.get(BED_PART) == part {
            return InteractionResult::Consume;
        }
        // 官方 `AbstractBedBlock.useWithoutItem`：点到床尾时 `pos = pos.relative(facing)`
        // 换到床头，点到床头时不动；`getBedRule` / `startSleepInBed` 都用这一格，
        // `LivingEntity.startSleeping` 也把 `occupied` 置在床头。
        //
        // Official `AbstractBedBlock.useWithoutItem`: clicking the foot moves
        // `pos` to the head (`pos.relative(facing)`); clicking the head leaves
        // it. `getBedRule`, `startSleepInBed` and `LivingEntity.startSleeping`
        // all use that head position, including its `occupied` flag.
        let head = if part == BedPart::Foot {
            ctx.clicked_pos().relative(facing)
        } else {
            ctx.clicked_pos()
        };
        let head_state = world.block_state(head);
        let rule = bed_rule(world, head_state);
        if rule.destroy_on_use {
            // `errorMessage.ifPresent(player::sendOverlayMessage)`：原版的下界、末地没有提示。
            if let Some(Some(message)) = crate::timeline::bed_frame(
                world.dimension(),
                head_state.class() == BlockClass::StrawBedBlock,
                || world.level().clock_ticks(),
                |frame| frame.message.clone(),
            ) {
                world.push_effect(Effect::OverlayText(message));
            } else if let Some(key) = rule.error_message {
                world.push_effect(Effect::Overlay {
                    key,
                    first: None,
                    second: None,
                });
            }
            return destroy_on_use(head_state, world, head);
        }
        if head_state.get(OCCUPIED) {
            if wake_occupying_villager(world, head) {
                return InteractionResult::SuccessServer;
            }
            // 已经有人睡：官方先试着踢村民，没有村民就发 `block.minecraft.bed.occupied`。
            world.push_effect(Effect::Overlay {
                key: "block.minecraft.bed.occupied",
                first: None,
                second: None,
            });
            return InteractionResult::SuccessServer;
        }
        let set_spawn = rule_holds(world, rule.can_set_spawn);
        let can_sleep = rule_holds(world, rule.can_sleep);
        let problem = sleep_problem(world, ctx, head, facing, set_spawn, can_sleep);
        // 世界方块事件（Paper 的 `PlayerBedEnterEvent`）：拒绝时什么都不发生；监听方可以让
        // 「不是时候」「不安全」照样睡下。没人听时只测一位。
        //
        // The world block event: a refusal does nothing; listeners may let "not now" and
        // "not safe" sleep anyway. Unheard it costs one bit test.
        let Some(problem) = world.bed_enter(ctx.actor.uid, head, problem) else {
            return InteractionResult::SuccessServer;
        };
        if problem.is_none() {
            // `LivingEntity.startSleeping`：`Level.setBlockAndUpdate(pos, state.setValue(OCCUPIED, true))`。
            // 形状更新会把 `occupied` 传给另一半，也会让旁边多余的床脚变空气。
            world.set_block_and_update(head, head_state.with(OCCUPIED, true));
        }
        world.push_effect(Effect::SleepInBed {
            pos: head,
            set_spawn,
            problem,
        });
        InteractionResult::SuccessServer
    }

    /// `StrawBedBlock` 放的是 2014 号事件，不是破坏效果。
    fn spawn_destroy_particles(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if state.class() == BlockClass::StrawBedBlock {
            world.level_event(2014, pos, state.0 as i32);
        } else {
            Plain.spawn_destroy_particles(state, world, pos);
        }
    }
}

/// `ServerPlayer.startSleepInBed` 的各个失败条件，按字节码顺序。
///
/// The failure branches of `ServerPlayer.startSleepInBed`, in bytecode order.
fn sleep_problem(
    world: &World,
    ctx: &UseContext,
    foot: BlockPos,
    facing: Direction,
    set_spawn: bool,
    can_sleep: bool,
) -> Option<BedProblem> {
    let actor = ctx.actor;
    // `canSleep(level)` / `canSetSpawn(level)` 由调用方按规则先求好。
    if !reachable(actor, foot) && !reachable(actor, foot.relative(facing.opposite())) {
        return Some(BedProblem::TooFarAway);
    }
    if bed_blocked(world, foot, facing) {
        return Some(BedProblem::Obstructed);
    }
    // `canSetSpawn` 为真时官方先设重生点，再检查 `canSleep`；
    // 重生点由游戏层的 `Effect::SleepInBed` 处理。
    let _ = set_spawn;
    if !can_sleep {
        return Some(BedProblem::NotPossibleNow);
    }
    // `isCreative()` 跳过怪物检查。Bamboo 的创造模式就是 `instabuild` 能力，两者等价。
    if !actor.prevents_block_drops && world.monster_prevents_rest(foot, actor.uuid) {
        return Some(BedProblem::NotSafe);
    }
    // `Player.startSleepInBed` 里 `startSleeping(pos)` 还会检查床的形状非空：
    // 这里两半都在，`getSleepHeight` 的 VoxelShape 一定非空。
    None
}

/// `playerWillDestroy` 里的那一段：破坏床尾时先静默地拿走床头，这样不会多掉一份。
fn remove_head_silently(foot: BlockState, world: &mut World, pos: BlockPos) {
    let head_pos = pos.relative(foot.get(HORIZONTAL_FACING));
    let head = world.block_state(head_pos);
    if !head.is_same_block(foot) || head.get(BED_PART) != BedPart::Head {
        return;
    }
    world.set_block(
        head_pos,
        BlockState::AIR,
        UPDATE_ALL | UPDATE_SUPPRESS_DROPS,
    );
    world.push_effect(Effect::Destroyed {
        pos: head_pos,
        state: head,
        except_initiator: true,
    });
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        behaviour::building::test_support::{FLOOR, level_with_floor, top_of},
        testing::{actor_holding, break_block, use_item},
    };

    const FOOT: BlockPos = FLOOR.above();

    fn placed_bed() -> crate::testing::TestLevel {
        let mut level = level_with_floor();
        level.set(FLOOR.south(), BlockState(blocks::STONE));
        use_item(&mut level, &actor_holding(items::RED_BED), top_of(FLOOR));
        level
    }

    /// `ServerPlayer.bedInRange`：站在床尾旁边、床面高度上。
    fn sleeper() -> crate::context::Actor {
        crate::context::Actor {
            position: mc_bamboo_core::Vec3::new(
                f64::from(FOOT.x) + 0.5,
                f64::from(FOOT.y),
                f64::from(FOOT.z) + 0.5,
            ),
            ..actor_holding(items::AIR)
        }
    }

    #[test]
    fn placing_a_bed_builds_both_halves_ahead_of_the_player() {
        let level = placed_bed();
        let foot = level.get(FOOT);
        let head = level.get(FOOT.south());
        assert!(foot.is(blocks::RED_BED));
        assert_eq!(foot.get(HORIZONTAL_FACING), Direction::South);
        assert_eq!(foot.get(BED_PART), BedPart::Foot);
        assert_eq!(head, foot.with(BED_PART, BedPart::Head));
    }

    /// oracle 的场景都在原点附近，碰不到世界边界。
    #[test]
    fn the_head_of_a_bed_stays_inside_the_world_border() {
        let mut actor = actor_holding(items::RED_BED);
        actor.yaw = 270.0;
        for (x, expected) in [
            (29_999_982, InteractionResult::Success),
            (29_999_983, InteractionResult::Fail),
        ] {
            let floor = BlockPos::new(x, 64, 0);
            let mut level = crate::testing::TestLevel::new();
            level.set(floor, BlockState(blocks::STONE));
            let outcome = use_item(&mut level, &actor, top_of(floor));
            assert_eq!(outcome.result, expected);
        }
    }

    /// 白天 `when_dark` 不让睡：床的 `occupied` 不变，只有一条提示。
    #[test]
    fn a_bright_day_refuses_to_sleep() {
        let mut level = placed_bed();
        let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert!(!level.get(FOOT).get(OCCUPIED));
        assert!(outcome.effects.iter().any(|effect| matches!(
            effect,
            Effect::SleepInBed {
                problem: Some(BedProblem::NotPossibleNow),
                ..
            }
        )));
    }

    /// 上床事件：拒绝时床不占用、不发睡觉结果；白天被放行时照样睡下；夜里被改成不睡时
    /// 什么都不发生。
    ///
    /// The bed enter event: a refusal occupies nothing and reports nothing; a daytime
    /// override sleeps anyway; a night turned down does nothing.
    #[test]
    fn listeners_refuse_or_force_sleep() {
        use crate::block_hooks::{BED_ENTER, tests::Veto};
        use crate::entity::hooks::EntityHooks;
        use crate::level::LevelEntities;
        use std::sync::Arc;
        let enter = |darken, value: Option<i32>| {
            let mut level = placed_bed();
            level.sky_darken = darken;
            let sink = Arc::new(Veto::with_amount(value));
            level.entities_table_mut().hooks =
                EntityHooks::new(0, sink.clone()).with_blocks(BED_ENTER);
            let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
            let report = outcome.effects.iter().find_map(|effect| match effect {
                Effect::SleepInBed { problem, .. } => Some(*problem),
                _ => None,
            });
            (outcome.result, level.get(FOOT).get(OCCUPIED), report)
        };
        // 拒绝：什么都不发生。 / Refused: nothing happens.
        assert_eq!(
            enter(11, None),
            (InteractionResult::SuccessServer, false, None)
        );
        // 白天放行：睡下。 / Daytime forced: sleeps.
        assert_eq!(
            enter(0, Some(1)),
            (InteractionResult::SuccessServer, true, Some(None))
        );
        // 白天不改：官方的「不是时候」。 / Daytime untouched: vanilla's "not now".
        assert_eq!(
            enter(0, Some(0)),
            (
                InteractionResult::SuccessServer,
                false,
                Some(Some(BedProblem::NotPossibleNow))
            )
        );
        // 夜里改成不睡：没有提示。 / Night turned down: no message.
        assert_eq!(
            enter(11, Some(0)),
            (InteractionResult::SuccessServer, false, None)
        );
    }

    /// 夜里能睡：床尾和床头的 `occupied` 都置位。
    #[test]
    fn a_dark_night_occupies_both_halves() {
        let mut level = placed_bed();
        level.sky_darken = 11;
        let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert!(level.get(FOOT).get(OCCUPIED));
        assert!(level.get(FOOT.south()).get(OCCUPIED));
        assert!(
            outcome
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::SleepInBed { problem: None, .. }))
        );
    }

    #[test]
    fn an_occupied_bed_only_ejects_a_sleeping_villager() {
        let mut level = placed_bed();
        level.sky_darken = 11;
        let head = FOOT.south();
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let villager = world.spawn_entity(crate::entity::Entity::by_mob_type(
            crate::entity::mob::MobType::Villager,
            Vec3::new(
                f64::from(head.x) + 0.5,
                f64::from(head.y) + 0.5625,
                f64::from(head.z) + 0.5,
            ),
        ));
        world.run_on_mob(villager, |me, mob, ctx| {
            crate::entity::mob::villager::start_sleeping(me, mob, ctx, head)
        });
        let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
        assert!(!level.get(head).get(OCCUPIED));
        assert!(
            !outcome
                .effects
                .iter()
                .any(|e| matches!(e, Effect::Overlay { .. } | Effect::SleepInBed { .. }))
        );
        use_item(&mut level, &sleeper(), top_of(FOOT));
        let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
        assert!(level.get(head).get(OCCUPIED));
        assert!(outcome.effects.iter().any(|e| matches!(
            e,
            Effect::Overlay {
                key: "block.minecraft.bed.occupied",
                ..
            }
        )));
    }

    /// 下界和末地的 `bed_rule` 是 `destroy_on_use`：右键床尾也会换到床头，拆掉两半再在床头中心
    /// 爆炸（强度 5），不进睡觉流程。夜里也一样（固定时间的维度不算夜里）。
    ///
    /// In the Nether and the End a bed is removed and explodes at the head centre.
    #[test]
    fn a_bed_explodes_outside_the_overworld() {
        for dimension in [
            &mc_bamboo_data::dimension::NETHER,
            &mc_bamboo_data::dimension::END,
        ] {
            let mut level = placed_bed();
            level.dimension = dimension;
            level.sky_darken = 11;
            let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
            assert_eq!(outcome.result, InteractionResult::SuccessServer);
            assert!(level.get(FOOT).is_air());
            assert!(level.get(FOOT.south()).is_air());
            let head = FOOT.south();
            let center = Vec3::new(
                f64::from(head.x) + 0.5,
                f64::from(head.y) + 0.5,
                f64::from(head.z) + 0.5,
            );
            assert!(outcome.effects.iter().any(|effect| matches!(
                effect,
                Effect::Explode { center: at, radius, .. } if *at == center && *radius == 5.0
            )));
            assert!(
                !outcome
                    .effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::SleepInBed { .. }))
            );
        }
    }

    /// 草垫在下界不炸：放一声 `straw_bed.break_leave`，床头换成空气，床尾跟着没了。
    ///
    /// A straw bed in the Nether just breaks: a sound, then both halves are gone.
    #[test]
    fn a_straw_bed_breaks_in_the_nether() {
        let mut level = level_with_floor();
        level.set(FLOOR.south(), BlockState(blocks::STONE));
        use_item(&mut level, &actor_holding(items::STRAW_BED), top_of(FLOOR));
        assert!(level.get(FOOT).is(blocks::STRAW_BED));
        level.dimension = &mc_bamboo_data::dimension::NETHER;
        let outcome = use_item(&mut level, &sleeper(), top_of(FOOT));
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert!(level.get(FOOT).is_air());
        assert!(level.get(FOOT.south()).is_air());
        assert!(outcome.effects.iter().any(|effect| matches!(
            effect,
            Effect::Sound { sound, .. }
                if *sound == i32::from(sound_event("minecraft:block.straw_bed.break_leave"))
        )));
        assert!(
            !outcome
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::Explode { .. }))
        );
    }

    #[test]
    fn breaking_either_half_removes_the_bed() {
        for broken in [FOOT, FOOT.south()] {
            let mut level = placed_bed();
            break_block(&mut level, broken);
            assert!(level.get(FOOT).is_air(), "{broken:?} 的床尾应该没了");
            assert!(
                level.get(FOOT.south()).is_air(),
                "{broken:?} 的床头应该没了"
            );
        }
    }
}
