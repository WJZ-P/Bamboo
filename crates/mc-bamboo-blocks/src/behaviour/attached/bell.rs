//! `BellBlock`。

use std::any::Any;

use mc_bamboo_core::{Aabb, Axis, BlockPos, Direction, Vec3};
use mc_bamboo_data::{Block, registries::mob_effect, sounds::sound_event};
use mc_bamboo_nbt::Tag;

use crate::{
    BlockEntity,
    behaviour::{
        Behaviour, Plain,
        common::{FaceAttached, can_support_center, default_state},
    },
    context::{PlaceContext, UseContext},
    entity::{
        EntityUid, KindPublic,
        mob::{
            brain::memory::{MemoryType, MemoryValue},
            effects::EffectInstance,
            goals::closer_to_center_than,
        },
    },
    interact::InteractionResult,
    state::{BELL_ATTACHMENT, BellAttachType, BlockState, HORIZONTAL_FACING, POWERED, SupportType},
    world::World,
};

/// 点在钟的这个高度以上时敲不响，那里是挂钟的横梁。
const MAX_RING_HEIGHT: f32 = 0.8124;

/// `BellBlock`。敲响之后的事在 [`BellEntity`] 里，这里只决定敲不敲得响。
pub(super) struct Bell;

/// `getConnectedDirection`：钟朝外的那个方向，支撑在它的反方向。
fn connected_direction(state: BlockState) -> Direction {
    match state.get(BELL_ATTACHMENT) {
        BellAttachType::Floor => Direction::Up,
        BellAttachType::Ceiling => Direction::Down,
        BellAttachType::SingleWall | BellAttachType::DoubleWall => {
            state.get(HORIZONTAL_FACING).opposite()
        }
    }
}

/// `isProperHit`：钟的侧面才敲得响，挂法决定了是哪两面。
pub(crate) fn is_proper_hit(state: BlockState, clicked: Direction, click_y: f64) -> bool {
    if clicked.axis() == Axis::Y || click_y > f64::from(MAX_RING_HEIGHT) {
        return false;
    }
    let along_facing = state.get(HORIZONTAL_FACING).axis() == clicked.axis();
    match state.get(BELL_ATTACHMENT) {
        BellAttachType::Floor => along_facing,
        BellAttachType::SingleWall | BellAttachType::DoubleWall => !along_facing,
        BellAttachType::Ceiling => true,
    }
}

/// 谁敲的钟：`attemptToRing` 的 `entity`，`BLOCK_CHANGE` 的源。
///
/// Who rang the bell: `attemptToRing`'s `entity`, the source of `BLOCK_CHANGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ringer {
    pub entity: Option<crate::entity::EntityUid>,
    pub player: bool,
}

/// `BellBlock.attemptToRing(entity, level, pos, direction)`：`BellBlockEntity.onHit` 排方块事件
/// （1，方向；没给方向时用钟的朝向），敲钟发声，再以敲钟者为源发 `BLOCK_CHANGE`。惊动村民和
/// 袭击者的部分在方块事件里，见 [`BellEntity`]。
///
/// `BellBlock.attemptToRing(entity, level, pos, direction)`: `BellBlockEntity.onHit` queues block
/// event (1, direction; the bell's facing when none is given), the bell sounds, and
/// `BLOCK_CHANGE` is posted with the ringer as source. Alerting villagers and raiders happens in
/// the block event, see [`BellEntity`].
pub fn ring(world: &mut World, pos: BlockPos, direction: Option<Direction>, ringer: Ringer) {
    let state = world.block_state(pos);
    // `be instanceof BellBlockEntity`：这一格已经不是钟时什么都不做。
    // `be instanceof BellBlockEntity`: nothing happens once this cell is no longer a bell.
    if !state.is(mc_bamboo_data::blocks::BELL) {
        return;
    }
    let direction = direction.unwrap_or_else(|| state.get(HORIZONTAL_FACING));
    // 世界方块事件拒绝时钟不响：不排方块事件、不出声、不惊动村民、不发游戏事件。
    // A veto leaves the bell silent: no block event, sound, villager alert or game event.
    if world.vetoes_bell(ringer.entity, pos, direction) {
        return;
    }
    with_bell(world, pos, |bell, _| bell.on_hit());
    world.block_event(pos, state.block(), 1, direction.id());
    world.play_block_sound(pos, sound_event("minecraft:block.bell.use"), 2.0, 1.0);
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        crate::game_event::dispatch::EventContext {
            source_entity: ringer.entity,
            source_player: ringer.entity.filter(|_| ringer.player),
            ..Default::default()
        },
    );
}

/// 摇晃的刻数，`DURATION`。 / Ticks of swinging, `DURATION`.
const DURATION: i32 = 50;
/// 袭击者发光的刻数，`GLOW_DURATION`。 / `GLOW_DURATION`.
const GLOW_DURATION: i32 = 60;
/// 两次搜索之间至少隔这么多刻，`MIN_TICKS_BETWEEN_SEARCHES`。
///
/// `MIN_TICKS_BETWEEN_SEARCHES`.
const MIN_TICKS_BETWEEN_SEARCHES: i64 = 60;
/// 共鸣到发光隔的刻数，`MAX_RESONATION_TICKS`。
///
/// Ticks from the resonance to the glow, `MAX_RESONATION_TICKS`.
const MAX_RESONATION_TICKS: i32 = 40;
/// 敲响到共鸣隔的刻数，`TICKS_BEFORE_RESONATION`。
///
/// Ticks from the ring to the resonance, `TICKS_BEFORE_RESONATION`.
const TICKS_BEFORE_RESONATION: i32 = 5;
/// 搜索范围（方块包围盒往外扩），`SEARCH_RADIUS`。 / `SEARCH_RADIUS`.
const SEARCH_RADIUS: f64 = 48.0;
/// 听得到钟声、能引起共鸣的距离，`HEAR_BELL_RADIUS`。 / `HEAR_BELL_RADIUS`.
const HEAR_BELL_RADIUS: f64 = 32.0;
/// 袭击者发光的距离，`HIGHLIGHT_RAIDERS_RADIUS`。 / `HIGHLIGHT_RAIDERS_RADIUS`.
const HIGHLIGHT_RAIDERS_RADIUS: f64 = 48.0;

/// `BellBlockEntity`：敲响之后的计时。32 格内有袭击者时第 5 刻放共鸣声，再过 40 刻让 48 格内的
/// 袭击者发光 3 秒。
///
/// 官方每口钟一直带着方块实体和 ticker，字段都不存档。这里敲响时才建，摇完、共鸣完、又过了
/// 搜索间隔（这时和新建的没有区别）就自己删掉，平时的钟没有每刻开销。
///
/// `BellBlockEntity`: the timers after a ring. With a raider within 32 blocks the bell resonates
/// on tick 5, and 40 ticks later raiders within 48 blocks glow for 3 seconds.
///
/// Every vanilla bell keeps its block entity and ticker and saves none of the fields. Here it is
/// created by a ring and removes itself once the swing, the resonance and the search interval are
/// over, when it no longer differs from a new one. An idle bell costs nothing per tick.
#[derive(Debug)]
pub struct BellEntity {
    pos: BlockPos,
    /// `lastRingTimestamp`。
    last_ring: i64,
    ticks: i32,
    shaking: bool,
    /// `nearbyEntities`：上次搜到的生物；没搜过是 `None`。
    ///
    /// `nearbyEntities`: the mobs of the last search, `None` before the first one.
    nearby: Option<Vec<EntityUid>>,
    /// `nearbyEntities` 里属于 `#raiders` 的。种类不会变，每刻的检查只看这些。
    ///
    /// The `#raiders` among them. A mob's type is fixed, so the per-tick check only reads these.
    raiders: Vec<EntityUid>,
    resonating: bool,
    resonation_ticks: i32,
}

/// 这一格的 [`BellEntity`]，没有就建一个。 / This cell's [`BellEntity`], created when missing.
fn with_bell(world: &mut World, pos: BlockPos, f: impl FnOnce(&mut BellEntity, &mut World)) {
    if !world.has_block_entity(pos) {
        world.set_block_entity(Box::new(BellEntity::new(pos)));
    }
    let _ = world.with_block_entity(pos, f);
}

impl BellEntity {
    const fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            last_ring: 0,
            ticks: 0,
            shaking: false,
            nearby: None,
            raiders: Vec::new(),
            resonating: false,
            resonation_ticks: 0,
        }
    }

    /// `onHit` 里改字段的部分。 / The field changes of `onHit`.
    fn on_hit(&mut self) {
        if self.shaking {
            self.ticks = 0;
        } else {
            self.shaking = true;
        }
    }

    /// `triggerEvent(1, direction)`。
    fn on_ring_event(&mut self, world: &mut World) {
        self.update_entities(world);
        self.resonation_ticks = 0;
        self.ticks = 0;
        self.shaking = true;
    }

    /// `updateEntities`：隔够了才重新搜 48 格内的生物，再给 32 格内活着的写
    /// `HEARD_BELL_TIME`（没有大脑的写了也没人读）。
    ///
    /// `updateEntities`: search the mobs within 48 blocks again once the interval has passed, then
    /// set `HEARD_BELL_TIME` on the alive ones within 32 (nothing reads it without a brain).
    fn update_entities(&mut self, world: &mut World) {
        let now = world.game_time();
        if self.nearby.is_none() || now > self.last_ring + MIN_TICKS_BETWEEN_SEARCHES {
            self.last_ring = now;
            self.raiders.clear();
            let mut nearby = Vec::new();
            let min = Vec3::new(
                f64::from(self.pos.x),
                f64::from(self.pos.y),
                f64::from(self.pos.z),
            );
            let area = Aabb::new(min.x, min.y, min.z, min.x + 1.0, min.y + 1.0, min.z + 1.0)
                .inflate(SEARCH_RADIUS, SEARCH_RADIUS, SEARCH_RADIUS);
            world.level().for_each_entity_in(area, &mut |public| {
                if !public.removed
                    && let KindPublic::Mob(mob) = &public.kind
                {
                    nearby.push(public.uid);
                    if mob.mob_type.in_entity_tag("minecraft:raiders") {
                        self.raiders.push(public.uid);
                    }
                }
            });
            self.nearby = Some(nearby);
        }
        for &uid in self.nearby.iter().flatten() {
            if !self.reaches(world, uid, HEAR_BELL_RADIUS) {
                continue;
            }
            world.with_entity_mut(uid, &mut |entity| {
                entity.with_mob(|_, mob| {
                    if let Some(brain) = mob.brain.as_mut() {
                        brain
                            .memories
                            .set(MemoryType::HeardBellTime, MemoryValue::Long(now));
                    }
                });
            });
        }
    }

    /// `isAlive() && !isRemoved() && pos.closerToCenterThan(position(), radius)`。
    fn reaches(&self, world: &World, uid: EntityUid, radius: f64) -> bool {
        world
            .level()
            .entities_table()
            .public_at(uid)
            .is_some_and(|public| {
                !public.removed
                    && matches!(&public.kind, KindPublic::Mob(mob) if mob.is_alive())
                    && closer_to_center_than(self.pos, public.position, radius)
            })
    }
}

impl BlockEntity for BellEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    /// `BellBlockEntity.serverTick`。
    fn tick(&mut self, world: &mut World) {
        if self.shaking {
            self.ticks += 1;
        }
        if self.ticks >= DURATION {
            self.shaking = false;
            self.ticks = 0;
        }
        if self.ticks >= TICKS_BEFORE_RESONATION
            && self.resonation_ticks == 0
            && self
                .raiders
                .iter()
                .any(|&uid| self.reaches(world, uid, HEAR_BELL_RADIUS))
        {
            self.resonating = true;
            world.play_block_sound(
                self.pos,
                sound_event("minecraft:block.bell.resonate"),
                1.0,
                1.0,
            );
        }
        if self.resonating {
            if self.resonation_ticks < MAX_RESONATION_TICKS {
                self.resonation_ticks += 1;
            } else {
                // `makeRaidersGlow`。客户端自己的 ticker 在这一刻放钟边的彩色粒子，服务端不发。
                // `makeRaidersGlow`. The client's own ticker shows the coloured particles around
                // the bell at this point; the server sends none.
                for &uid in &self.raiders {
                    if self.reaches(world, uid, HIGHLIGHT_RAIDERS_RADIUS) {
                        world.add_mob_effect(
                            uid,
                            EffectInstance::new(mob_effect::GLOWING, GLOW_DURATION),
                        );
                    }
                }
                self.resonating = false;
            }
        }
        if !self.shaking
            && !self.resonating
            && world.game_time() > self.last_ring + MIN_TICKS_BETWEEN_SEARCHES
        {
            world.remove_block_entity(self.pos);
        }
    }

    fn rebase(&mut self, delta: i64) {
        self.last_ring += delta;
    }

    /// 没有要存的内容。 / Nothing of its own is saved.
    fn saved_stamp(&self) -> Option<u64> {
        Some(0)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    /// 官方不存任何字段，读盘的钟就是新建的。 / Vanilla saves no field; a loaded bell is a new one.
    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        Ok(Vec::new())
    }
}

/// 点在顶面或者底面：立在地上或者挂在天花板上。
fn floor_or_ceiling_state(
    default: BlockState,
    ctx: &PlaceContext,
    world: &World,
) -> Option<BlockState> {
    let attachment = if ctx.clicked_face() == Direction::Down {
        BellAttachType::Ceiling
    } else {
        BellAttachType::Floor
    };
    let state = default
        .with(BELL_ATTACHMENT, attachment)
        .with(HORIZONTAL_FACING, ctx.horizontal_direction());
    state.can_survive(world, ctx.clicked_pos()).then_some(state)
}

/// 这条轴上两边都是完整的面。
fn has_walls_on_both_sides(world: &World, pos: BlockPos, axis: Axis) -> bool {
    let sturdy = |side: Direction| {
        world.is_face_sturdy(pos.relative(side), side.opposite(), SupportType::Full)
    };
    sturdy(axis.negative()) && sturdy(axis.positive())
}

/// 点在侧面：挂在墙上，挂不住时退回地上或者天花板，朝向不变。
fn wall_state(default: BlockState, ctx: &PlaceContext, world: &World) -> Option<BlockState> {
    let pos = ctx.clicked_pos();
    let face = ctx.clicked_face();
    let attachment = if has_walls_on_both_sides(world, pos, face.axis()) {
        BellAttachType::DoubleWall
    } else {
        BellAttachType::SingleWall
    };
    let state = default
        .with(HORIZONTAL_FACING, face.opposite())
        .with(BELL_ATTACHMENT, attachment);
    if state.can_survive(world, pos) {
        return Some(state);
    }
    let attachment = if world.is_face_sturdy(pos.below(), Direction::Up, SupportType::Full) {
        BellAttachType::Floor
    } else {
        BellAttachType::Ceiling
    };
    let state = state.with(BELL_ATTACHMENT, attachment);
    state.can_survive(world, pos).then_some(state)
}

/// `updateShape` 里挂在两面墙之间的钟和单面墙上的钟互相转换的部分。
///
/// 这里看的是传进来的邻居，不是世界里的；邻居是 `moving_piston` 时形状来自它的方块实体。
fn wall_shape_change(
    state: BlockState,
    world: &World,
    direction: Direction,
    neighbor_pos: BlockPos,
    neighbor: BlockState,
) -> Option<BlockState> {
    let sturdy = |face| world.is_state_face_sturdy(neighbor, neighbor_pos, face, SupportType::Full);
    let attachment = state.get(BELL_ATTACHMENT);
    let facing = state.get(HORIZONTAL_FACING);
    if direction.axis() != facing.axis() {
        return None;
    }
    if attachment == BellAttachType::DoubleWall && !sturdy(direction) {
        let single = state
            .with(BELL_ATTACHMENT, BellAttachType::SingleWall)
            .with(HORIZONTAL_FACING, direction.opposite());
        return Some(single);
    }
    let behind = connected_direction(state);
    if attachment == BellAttachType::SingleWall && behind == direction && sturdy(facing) {
        return Some(state.with(BELL_ATTACHMENT, BellAttachType::DoubleWall));
    }
    None
}

impl Behaviour for Bell {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        if ctx.clicked_face().axis() == Axis::Y {
            floor_or_ceiling_state(default_state(block), ctx, world)
        } else {
            wall_state(default_state(block), ctx, world)
        }
    }

    fn can_survive(&self, state: BlockState, world: &World, pos: BlockPos) -> bool {
        let support = connected_direction(state).opposite();
        if support == Direction::Up {
            can_support_center(world, pos.above(), Direction::Down)
        } else {
            FaceAttached::can_attach(world, pos, support)
        }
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
        let support = connected_direction(state).opposite();
        if support == direction
            && !state.can_survive(world, pos)
            && state.get(BELL_ATTACHMENT) != BellAttachType::DoubleWall
        {
            return BlockState::AIR;
        }
        wall_shape_change(state, world, direction, neighbor_pos, neighbor).unwrap_or_else(|| {
            Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
        })
    }

    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        let signal = world.has_neighbor_signal(pos);
        if signal != state.get(POWERED) {
            if signal {
                // 官方先敲钟再改状态。
                ring(world, pos, None, Ringer::default());
            }
            world.set_block_and_update(pos, state.with(POWERED, signal));
        }
    }

    /// `BellBlockEntity.triggerEvent`：事件 1 是敲响，惊动村民、开始计时，并发给客户端放动画。
    ///
    /// `BellBlockEntity.triggerEvent`: event 1 is a ring. It alerts villagers, starts the timers
    /// and goes to the clients for the swing.
    fn trigger_event(
        &self,
        _state: BlockState,
        world: &mut World,
        pos: BlockPos,
        param_a: i32,
        _param_b: i32,
    ) -> bool {
        if param_a != 1 {
            return false;
        }
        with_bell(world, pos, BellEntity::on_ring_event);
        true
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        let click_y = ctx.click_location().y - f64::from(ctx.clicked_pos().y);
        if is_proper_hit(state, ctx.clicked_face(), click_y) {
            ring(
                world,
                ctx.clicked_pos(),
                Some(ctx.clicked_face()),
                Ringer {
                    entity: Some(ctx.actor.uid),
                    player: true,
                },
            );
            InteractionResult::Success
        } else {
            InteractionResult::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlockTicks, Effect,
        entity::mob::{MobType, spawn},
        testing::TestLevel,
    };
    use mc_bamboo_data::blocks;

    const BELL: BlockPos = BlockPos::new(0, 64, 0);

    /// 一刻的后半段：方块事件，然后方块实体。返回这一刻放了几次共鸣声。
    ///
    /// The end of a tick: block events, then block entities. Returns how many resonance sounds
    /// played.
    fn tick(level: &mut TestLevel, ticks: &mut BlockTicks, act: impl FnOnce(&mut World)) -> usize {
        ticks.set_time(ticks.now() + 1);
        let mut world = World::new(level, ticks);
        act(&mut world);
        world.run_block_events();
        world.tick_block_entities();
        world
            .into_effects()
            .iter()
            .filter(|effect| {
                matches!(
                    effect,
                    Effect::Sound { sound, volume: 1.0, pitch: 1.0, except_initiator: false, .. }
                        if *sound == i32::from(sound_event("minecraft:block.bell.resonate"))
                )
            })
            .count()
    }

    fn bell_level() -> (TestLevel, BlockTicks) {
        let mut level = TestLevel::new();
        level.set(BELL, BlockState(blocks::BELL));
        let mut ticks = BlockTicks::default();
        ticks.set_time(500);
        (level, ticks)
    }

    /// 钟还带着计时。 / Whether the bell still has its timers.
    fn ringing(level: &TestLevel) -> bool {
        level.block_entity::<BellEntity>(BELL).is_some()
    }

    fn ring_it(world: &mut World) {
        ring(world, BELL, None, Ringer::default());
    }

    fn summon(world: &mut World, kind: MobType, x: f64) -> EntityUid {
        spawn::summon_mob(world, kind, Vec3::new(x, 64.0, 0.5), None).expect("mob")
    }

    fn glow(level: &TestLevel, uid: EntityUid) -> Option<i32> {
        let entity = level.entities().get(uid)?;
        let effect = entity.kind.mob()?.effects.get(mob_effect::GLOWING)?;
        Some(effect.duration)
    }

    /// 32 格内有袭击者时，敲响后第 5 刻共鸣一声，再过 40 刻 48 格内的袭击者发光 60 刻。别的生物
    /// 和更远的不发光。结束后方块实体自己删掉。
    ///
    /// With a raider within 32 blocks the bell resonates once on tick 5, and 40 ticks later the
    /// raiders within 48 blocks glow for 60 ticks. Other mobs and farther ones do not. The block
    /// entity then removes itself.
    #[test]
    fn a_ring_near_raiders_resonates_and_makes_them_glow() {
        let (mut level, mut ticks) = bell_level();
        let mut mobs = Vec::new();
        assert!(!ringing(&level), "an idle bell has no ticker");
        let mut heard = Vec::new();
        for at in 1..=70 {
            let sounds = tick(&mut level, &mut ticks, |world| {
                if at == 1 {
                    mobs = [
                        (MobType::Pillager, 10.5),
                        (MobType::Ravager, 44.5),
                        (MobType::Pillager, 49.5),
                        (MobType::Zombie, 5.5),
                    ]
                    .map(|(kind, x)| summon(world, kind, x))
                    .to_vec();
                    ring_it(world);
                }
                // 通电换状态不打断计时。 / Turning powered does not interrupt the timers.
                if at == 3 {
                    let state = world.block_state(BELL).with(POWERED, true);
                    world.set_block(BELL, state, 3);
                }
            });
            heard.extend(std::iter::repeat_n(at, sounds));
            let glows: Vec<_> = mobs.iter().map(|&uid| glow(&level, uid)).collect();
            let wanted = (at >= 45).then_some(60);
            assert_eq!(glows, [wanted, wanted, None, None], "{at}");
            assert_eq!(ringing(&level), at <= 61, "{at}");
        }
        assert_eq!(heard, [5]);
    }

    /// 附近没有袭击者、或者袭击者在 32 格外时不共鸣，也不发光。
    ///
    /// No resonance and no glow without a raider, or with one beyond 32 blocks.
    #[test]
    fn a_ring_without_a_near_raider_stays_silent() {
        for kind in [
            None,
            Some((MobType::Pillager, 33.5)),
            Some((MobType::Zombie, 3.5)),
        ] {
            let (mut level, mut ticks) = bell_level();
            let mut mob = None;
            for at in 1..=70 {
                let sounds = tick(&mut level, &mut ticks, |world| {
                    if at == 1 {
                        mob = kind.map(|(kind, x)| summon(world, kind, x));
                        ring_it(world);
                    }
                });
                assert_eq!(sounds, 0, "{kind:?} {at}");
            }
            assert_eq!(mob.and_then(|uid| glow(&level, uid)), None, "{kind:?}");
            assert!(!ringing(&level));
        }
    }

    /// 共鸣前再敲：摇晃的刻数清零，共鸣推迟到最后一次敲响后的第 5 刻；60 刻内再敲不重新搜，新来
    /// 的袭击者不算。
    ///
    /// Ringing again before the resonance restarts the swing, so it comes 5 ticks after the last
    /// ring. Within 60 ticks another ring does not search again, so a new raider does not count.
    #[test]
    fn ringing_again_restarts_the_count_but_not_the_search() {
        let (mut level, mut ticks) = bell_level();
        let mut heard = Vec::new();
        let mut late = None;
        for at in 1..=60 {
            let sounds = tick(&mut level, &mut ticks, |world| {
                if at == 1 {
                    summon(world, MobType::Pillager, 10.5);
                }
                if at == 1 || at == 4 {
                    ring_it(world);
                }
                if at == 3 {
                    late = Some(summon(world, MobType::Pillager, 8.5));
                }
            });
            heard.extend(std::iter::repeat_n(at, sounds));
        }
        assert_eq!(heard, [8]);
        assert_eq!(late.and_then(|uid| glow(&level, uid)), None);
    }

    /// 摇着的钟被拆掉，计时跟着没了。 / Breaking a ringing bell drops its timers.
    #[test]
    fn a_broken_bell_stops_counting() {
        let (mut level, mut ticks) = bell_level();
        for at in 1..=50 {
            let sounds = tick(&mut level, &mut ticks, |world| {
                if at == 1 {
                    summon(world, MobType::Pillager, 10.5);
                    ring_it(world);
                }
                if at == 3 {
                    world.set_block(BELL, BlockState(blocks::AIR), 3);
                }
            });
            assert_eq!(sounds, 0, "{at}");
            assert_eq!(ringing(&level), at < 3, "{at}");
        }
    }
}
