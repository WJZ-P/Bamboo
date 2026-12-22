//! `TransportItemsBetweenContainers`：铜傀儡在铜箱子（源）与普通/陷阱箱子（目标）
//! 之间搬物品的行为。逐条照官方 26.3 字节码：找目标、行走 / 排队 / 60 刻交互、
//! 位置集合记忆与 140 刻冷却。
//!
//! `TransportItemsBetweenContainers`: the copper golem's item-transport behaviour
//! between copper chests (source) and regular / trapped chests (destination). Follows
//! the 26.3 bytecode: target search, travelling / queuing / the 60-tick interaction,
//! the position-set memories and the 140-tick cooldown.

use mc_bamboo_core::{Aabb, Axis, BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, tags::block_tags};
use mc_bamboo_protocol::{
    components::value::GlobalPos, item::ItemStack, packet::play::EquipmentSlot,
};

use super::{
    HORIZONTAL_SEARCH_RADIUS, IDLE_COOLDOWN, MAX_UNREACHABLE_POSITIONS, MAX_VISITED_POSITIONS,
    State, TARGET_INTERACTION_TIME, TRANSPORTED_ITEM_MAX_STACK_SIZE, VERTICAL_SEARCH_RADIUS,
    VISITED_POSITIONS_MEMORY_TIME,
};
use crate::{
    behaviour::machines::chest,
    container,
    entity::{
        ctx::{BlockView, Command},
        mob::{
            MobType,
            brain::{
                Cx,
                memory::{MemoryType, MemoryValue, PositionTracker, WalkTarget},
            },
            equipment::GUARANTEED_DROP_CHANCE,
            living,
        },
    },
    shape::{self, CollisionContext},
    state::{CHEST_TYPE, ChestType},
};

/// 一格箱子的槽位数。 / Slots in one chest block.
const SLOTS_PER_CHEST: usize = 27;

/// `TransportItemsBetweenContainers.TransportItemState`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportState {
    #[default]
    Travelling,
    Queuing,
    Interacting,
}

/// `ContainerInteractionState`：60 刻交互进入时按箱子内容敲定的那一个分支。
/// 名字照官方枚举，统一后缀由 clippy 允许。
#[allow(
    clippy::enum_variant_names,
    reason = "照官方 ContainerInteractionState 的四个枚举名"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interaction {
    PickupItem,
    PickupNoItem,
    PlaceItem,
    PlaceNoItem,
}

impl Interaction {
    /// `CopperGolemAi.getTargetReachedInteractions`：进入交互时的动画状态和第 9 刻的音效。
    fn animation(self) -> (State, &'static str) {
        match self {
            Self::PickupItem => (
                State::GettingItem,
                "minecraft:entity.copper_golem.no_item_get",
            ),
            Self::PickupNoItem => (
                State::GettingNoItem,
                "minecraft:entity.copper_golem.no_item_no_get",
            ),
            Self::PlaceItem => (
                State::DroppingItem,
                "minecraft:entity.copper_golem.item_drop",
            ),
            Self::PlaceNoItem => (
                State::DroppingNoItem,
                "minecraft:entity.copper_golem.item_no_drop",
            ),
        }
    }
}

/// `TransportItemTarget`：只存方块位置，内容在每次查询时从只读视图现读。
///
/// Only the block position is stored; the contents are read afresh from the read-only view at
/// each query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub pos: BlockPos,
}

/// `TransportItemsBetweenContainers` 的实例字段，挂在 `Behavior::Transport` 上。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transport {
    /// `target`，`null` 表示当前没有目标。
    pub target: Option<Target>,
    /// `state`，初值 `TRAVELLING`。
    pub transport_state: TransportState,
    /// `interactionState`，进入 60 刻交互时敲定。
    pub interaction: Option<Interaction>,
    /// `ticksSinceReachingTarget`。
    pub interaction_tick: i32,
}

impl Transport {
    /// `canStillUse`：没有搬运冷却、没在惊慌、没被拴住。
    ///
    /// `canStillUse`: no transport cooldown, not panicking and not leashed.
    pub fn can_use(&self, cx: &Cx) -> bool {
        !cx.memories.has(MemoryType::TransportItemsCooldownTicks)
            && !cx.memories.has(MemoryType::IsPanicking)
            && cx.mob.mob_type == MobType::CopperGolem
            && !crate::entity::mob::leash::is_leashed(&*cx.mob)
    }

    /// `TransportItemsBetweenContainers.tick`。
    pub fn tick(&mut self, cx: &mut Cx) {
        let invalid = self.update_invalid_target(cx);
        if self.target.is_none() {
            self.stop(cx);
            return;
        }
        if invalid {
            return;
        }
        match self.transport_state {
            TransportState::Queuing => {
                let Some(target) = self.target else {
                    return;
                };
                if !another_mob_interacting(cx, target.pos) {
                    self.transport_state = TransportState::Travelling;
                    walk_towards_target(cx, target.pos);
                }
            }
            TransportState::Travelling => self.on_travel(cx),
            TransportState::Interacting => self.on_reached_target(cx),
        }
    }

    /// `Behavior.stop`：回到行走阶段、清掉正在开的箱子并设回 IDLE。
    pub fn stop(&mut self, cx: &mut Cx) {
        self.on_start_travelling(cx);
        cx.mob.navigation.stop();
        cx.memories.erase(MemoryType::WalkTarget);
    }

    /// `onStartTravelling`：调 `onTravelling` 消费者（铜傀儡清开箱位置 + IDLE），
    /// 状态回 TRAVELLING、交互状态和计数清零。
    fn on_start_travelling(&mut self, cx: &mut Cx) {
        cx.mob.copper_golem.opened_chest_pos = None;
        cx.mob.copper_golem.state = State::Idle;
        self.transport_state = TransportState::Travelling;
        self.interaction = None;
        self.interaction_tick = 0;
    }

    /// `stopTargetingCurrentTarget`：清目标、停导航、擦 WALK_TARGET。
    fn stop_targeting_current_target(&mut self, cx: &mut Cx) {
        self.interaction_tick = 0;
        self.target = None;
        cx.mob.navigation.stop();
        cx.memories.erase(MemoryType::WalkTarget);
    }

    /// `clearMemoriesAfterMatchingTargetFound`。
    fn clear_memories_after_match(&mut self, cx: &mut Cx) {
        self.stop_targeting_current_target(cx);
        cx.memories.erase(MemoryType::VisitedBlockPositions);
        cx.memories
            .erase(MemoryType::UnreachableTransportBlockPositions);
    }

    /// `enterCooldownAfterNoMatchingTargetFound`：140 刻冷却，清两处位置集合。
    fn enter_cooldown(&mut self, cx: &mut Cx) {
        self.stop_targeting_current_target(cx);
        cx.memories.set(
            MemoryType::TransportItemsCooldownTicks,
            MemoryValue::Int(IDLE_COOLDOWN),
        );
        cx.memories.erase(MemoryType::VisitedBlockPositions);
        cx.memories
            .erase(MemoryType::UnreachableTransportBlockPositions);
    }

    /// `updateInvalidTarget`：目标失效就重新找，找不到进冷却。
    fn update_invalid_target(&mut self, cx: &mut Cx) -> bool {
        if self.has_valid_target(cx) {
            return false;
        }
        self.stop_targeting_current_target(cx);
        let Some(target) = find_transport_target(cx) else {
            self.enter_cooldown(cx);
            return true;
        };
        self.target = Some(target);
        self.on_start_travelling(cx);
        self.set_visited_block_pos(cx, target.pos);
        true
    }

    /// `hasValidTarget`：目标非空、方块种类仍合适、箱子没被挡住、路径还能走。
    fn has_valid_target(&mut self, cx: &mut Cx) -> bool {
        let Some(target) = self.target else {
            return false;
        };
        let blocks = cx.ctx.blocks();
        if !is_wanted_block(blocks, cx.mob, target.pos) || is_target_blocked(cx, target.pos) {
            return false;
        }
        if self.transport_state != TransportState::Travelling {
            return true;
        }
        if self.has_valid_travelling_path(cx, target.pos) {
            return true;
        }
        self.mark_unreachable(cx, target.pos);
        false
    }

    /// `hasValidTravellingPath`：导航没有路径时按官方 `createPath(pos, 0)` 临时
    /// 算一条（不装进导航），用它的终点（没有终点就用当前位置）判与箱子碰撞盒
    /// 是否相交；只有相交时才再看能不能看到箱子六个面之一。
    fn has_valid_travelling_path(&self, cx: &mut Cx, pos: BlockPos) -> bool {
        let blocks = cx.ctx.blocks();
        // 官方 `getPath()` 为 null 时调 `createPath`：这里只读地算一次，
        // 不改变导航状态（`create_path` 只在 `wall_climber` 时记目标位置）。
        let temporary_path = if cx.mob.navigation.path.is_none() {
            let nav = living::nav_mob(cx.me, cx.mob, blocks);
            cx.mob.navigation.create_path(blocks, &nav, pos, 0)
        } else {
            None
        };
        let path = cx.mob.navigation.path.as_ref().or(temporary_path.as_ref());
        let from = match path.and_then(|path| path.end_node()) {
            Some(end) => Vec3::new(
                f64::from(end.x) + 0.5,
                f64::from(end.y),
                f64::from(end.z) + 0.5,
            ),
            None => cx.me.position,
        };
        let from = middle_y(from, cx.me.bounding_box());
        let range = interaction_range(cx);
        let within = within_target_distance(blocks, cx.me, pos, range, from);
        // 官方：`bad = (path == null && !within)`；`bad` 为假就有效，
        // 为真才走 `targetIsReachableFromPosition(within, ...)`，即
        // `within && canSeeAnyTargetSide(...)`（此时 `within` 已是假）。
        let bad = path.is_none() && !within;
        !bad || (within && can_see_any_target_side(cx, pos, from))
    }

    fn on_travel(&mut self, cx: &mut Cx) {
        let Some(target) = self.target else {
            return;
        };
        let center = middle_y(cx.me.position, cx.me.bounding_box());
        let blocks = cx.ctx.blocks();
        if within_target_distance(blocks, cx.me, target.pos, 3.0, center)
            && another_mob_interacting(cx, target.pos)
        {
            stop_in_place(cx);
            self.transport_state = TransportState::Queuing;
            return;
        }
        let range = interaction_range(cx);
        let in_range = within_target_distance(blocks, cx.me, target.pos, range, center);
        if in_range {
            self.start_on_reached_target_interaction(cx, target.pos);
        } else {
            walk_towards_target(cx, target.pos);
        }
    }

    /// `startOnReachedTargetInteraction`：按箱子内容敲定四种交互分支之一。
    fn start_on_reached_target_interaction(&mut self, cx: &mut Cx, pos: BlockPos) {
        let slots = chest_slots(cx.ctx.blocks(), pos);
        self.interaction = Some(reached_interaction(cx, &slots));
        self.transport_state = TransportState::Interacting;
    }

    /// `onReachedTarget`：每刻看箱子、停步、按交互状态触发动画 / 音效；
    /// 第 60 刻真正取放物品（发 Command）并回到行走阶段。
    fn on_reached_target(&mut self, cx: &mut Cx) {
        let Some(target) = self.target else {
            return;
        };
        let center = middle_y(cx.me.position, cx.me.bounding_box());
        if !within_target_distance(cx.ctx.blocks(), cx.me, target.pos, 2.0, center) {
            self.on_start_travelling(cx);
            return;
        }
        cx.memories.set(
            MemoryType::LookTarget,
            MemoryValue::Look(PositionTracker::at_block(target.pos)),
        );
        stop_in_place(cx);
        self.interaction_tick += 1;
        if let Some(interaction) = self.interaction {
            let (state, sound) = interaction.animation();
            match self.interaction_tick {
                1 => {
                    cx.mob.copper_golem.opened_chest_pos = Some(target.pos);
                    cx.mob.copper_golem.state = state;
                    cx.ctx.emit(
                        Command::CopperGolemChestOpen {
                            pos: target.pos,
                            open: true,
                        },
                        cx.me,
                    );
                }
                9 => living::play_sound(cx.me, cx.mob, sound, 1.0, 1.0),
                // 双箱的 `CompoundContainer.getEntitiesWithContainerOpen` 总是空表，官方这时
                // 不关：傀儡转身去下一处时才清掉位置，箱子由定期复核合上。
                //
                // `CompoundContainer.getEntitiesWithContainerOpen` is always empty, so vanilla
                // does not close a double chest here: the golem forgets it when it moves on
                // and the periodic recheck closes the lid.
                60 if other_half(cx.ctx.blocks(), target.pos).is_none() => {
                    cx.mob.copper_golem.opened_chest_pos = None;
                    cx.ctx.emit(
                        Command::CopperGolemChestOpen {
                            pos: target.pos,
                            open: false,
                        },
                        cx.me,
                    );
                }
                _ => {}
            }
        }
        if self.interaction_tick >= TARGET_INTERACTION_TIME {
            let slots = chest_slots(cx.ctx.blocks(), target.pos);
            match reached_interaction(cx, &slots) {
                Interaction::PickupItem => {
                    // 官方 `pickUpItems` 在行为里直接 setItemSlot；这里改的是
                    // `Cx.mob`（`me.kind` 此刻被借走），箱子内容由命令串行落地。
                    let taken = slots
                        .iter()
                        .find(|stack| !stack.is_empty())
                        .cloned()
                        .unwrap_or_else(ItemStack::empty);
                    if !taken.is_empty() {
                        let mut capped = taken.clone();
                        capped.count = capped.count.min(TRANSPORTED_ITEM_MAX_STACK_SIZE);
                        cx.mob.equipment.set(EquipmentSlot::MainHand, capped);
                        // `setGuaranteedDrop`：死的时候原样掉出来，几率跟着存盘。
                        // `setGuaranteedDrop`: death gives it back; the chance is saved.
                        cx.mob
                            .equipment
                            .set_drop_chance(EquipmentSlot::MainHand, GUARANTEED_DROP_CHANCE);
                        cx.ctx
                            .emit(Command::CopperGolemPickUp { pos: target.pos }, cx.me);
                        self.clear_memories_after_match(cx);
                    } else {
                        self.stop_targeting_current_target(cx);
                    }
                }
                Interaction::PickupNoItem | Interaction::PlaceNoItem => {
                    self.stop_targeting_current_target(cx);
                }
                Interaction::PlaceItem => {
                    let held = cx.mob.equipment.get(EquipmentSlot::MainHand).clone();
                    let remaining = simulate_put_down(&slots, &held);
                    let emptied = remaining.is_empty();
                    cx.mob.equipment.set(EquipmentSlot::MainHand, remaining);
                    cx.ctx.emit(
                        Command::CopperGolemPutDown {
                            pos: target.pos,
                            held,
                        },
                        cx.me,
                    );
                    // 没放完就留着访问记录，剩下的才会拿去别的箱子（`putDownItem`）。
                    // Keep the visited positions while something is left, or the golem would
                    // come back to the same full chest (`putDownItem`).
                    if emptied {
                        self.clear_memories_after_match(cx);
                    } else {
                        self.stop_targeting_current_target(cx);
                    }
                }
            }
            self.on_start_travelling(cx);
        }
    }

    /// `setVisitedBlockPos`：`Set<GlobalPos>` 追加，超过 10 个进冷却。
    fn set_visited_block_pos(&mut self, cx: &mut Cx, pos: BlockPos) {
        let mut visited = visited_positions(cx);
        visited.push(GlobalPos {
            dimension: cx.dimension_key().to_owned(),
            pos,
        });
        if visited.len() > MAX_VISITED_POSITIONS {
            self.enter_cooldown(cx);
        } else {
            cx.memories.set_with_ttl(
                MemoryType::VisitedBlockPositions,
                MemoryValue::GlobalPosList(visited),
                VISITED_POSITIONS_MEMORY_TIME,
            );
        }
    }

    /// `markVisitedBlockPosAsUnreachable`：从 visited 移除、加进 unreachable。
    fn mark_unreachable(&mut self, cx: &mut Cx, pos: BlockPos) {
        let global = GlobalPos {
            dimension: cx.dimension_key().to_owned(),
            pos,
        };
        let mut visited = visited_positions(cx);
        visited.retain(|entry| entry != &global);
        let mut unreachable = unreachable_positions(cx);
        if !unreachable.contains(&global) {
            unreachable.push(global);
        }
        if unreachable.len() > MAX_UNREACHABLE_POSITIONS {
            self.enter_cooldown(cx);
        } else {
            cx.memories.set_with_ttl(
                MemoryType::VisitedBlockPositions,
                MemoryValue::GlobalPosList(visited),
                VISITED_POSITIONS_MEMORY_TIME,
            );
            cx.memories.set_with_ttl(
                MemoryType::UnreachableTransportBlockPositions,
                MemoryValue::GlobalPosList(unreachable),
                VISITED_POSITIONS_MEMORY_TIME,
            );
        }
    }
}

/// `Memories.get(VISITED_BLOCK_POSITIONS)`；空集合当不存在。
fn visited_positions(cx: &Cx) -> Vec<GlobalPos> {
    cx.memories
        .global_pos_list(MemoryType::VisitedBlockPositions)
        .unwrap_or(&[])
        .to_vec()
}

fn unreachable_positions(cx: &Cx) -> Vec<GlobalPos> {
    cx.memories
        .global_pos_list(MemoryType::UnreachableTransportBlockPositions)
        .unwrap_or(&[])
        .to_vec()
}

/// `getInteractionRange`：路径走完是 1.0，否则 0.5。
fn interaction_range(cx: &Cx) -> f64 {
    if cx.mob.navigation.path.is_some() && cx.mob.navigation.is_done() {
        1.0
    } else {
        0.5
    }
}

/// `setMiddleYPosition`：位置抬高半个碰撞盒高度。
fn middle_y(position: Vec3, box_: Aabb) -> Vec3 {
    Vec3::new(
        position.x,
        position.y + box_.size(Axis::Y) / 2.0,
        position.z,
    )
}

/// `isWithinTargetDistance`：以实体碰撞盒大小造一个以 `from` 为中心的盒子，
/// 和「箱子碰撞形状的包围盒按 (d, 0.5, d) 外扩」求交。
fn within_target_distance(
    blocks: &dyn BlockView,
    me: &crate::entity::Entity,
    pos: BlockPos,
    distance: f64,
    from: Vec3,
) -> bool {
    let body = me.bounding_box();
    let mob_box = Aabb::new(
        from.x - body.size(Axis::X) / 2.0,
        from.y - body.size(Axis::Y) / 2.0,
        from.z - body.size(Axis::Z) / 2.0,
        from.x + body.size(Axis::X) / 2.0,
        from.y + body.size(Axis::Y) / 2.0,
        from.z + body.size(Axis::Z) / 2.0,
    );
    let state = blocks.block_state(pos);
    let boxes = shape::collision_boxes(state, pos, CollisionContext::Empty);
    let mut target_box = Aabb::new(1.0, 1.0, 1.0, 0.0, 0.0, 0.0);
    for bounds in boxes.iter() {
        target_box = union(target_box, *bounds);
    }
    if target_box.min_x > target_box.max_x {
        return false;
    }
    let inflated = target_box.inflate(distance, 0.5, distance).at(pos);
    mob_box.intersects(inflated)
}

fn union(a: Aabb, b: Aabb) -> Aabb {
    Aabb::new(
        a.min_x.min(b.min_x),
        a.min_y.min(b.min_y),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_y.max(b.max_y),
        a.max_z.max(b.max_z),
    )
}

/// `canSeeAnyTargetSide`：从 `from` 朝箱子中心六个方向偏移 0.5 做射线，
/// 命中目标格就算看得见。这里用只读视图的 `clip_collider`。
fn can_see_any_target_side(cx: &Cx, pos: BlockPos, from: Vec3) -> bool {
    let center = Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    );
    let context = CollisionContext::Empty;
    for direction in Direction::ALL {
        let (dx, dy, dz) = direction.normal();
        let to = center.add(Vec3::new(
            f64::from(dx) * 0.5,
            f64::from(dy) * 0.5,
            f64::from(dz) * 0.5,
        ));
        if cx
            .ctx
            .blocks()
            .clip_collider(from, to, context)
            .is_some_and(|hit| hit.pos == pos)
        {
            return true;
        }
    }
    false
}

/// `stopInPlace`：停导航、清零水平输入、只保留竖直速度。
fn stop_in_place(cx: &mut Cx) {
    cx.mob.navigation.stop();
    cx.mob.mover.speed_modifier = 0.0;
    cx.me.delta.x = 0.0;
    cx.me.delta.z = 0.0;
}

/// `BehaviorUtils.setWalkAndLookTargetMemories(mob, pos, 1.0, 0)`。
fn walk_towards_target(cx: &mut Cx, pos: BlockPos) {
    let point = Vec3::new(
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    );
    cx.memories.set(
        MemoryType::LookTarget,
        MemoryValue::Look(PositionTracker::at_point(point)),
    );
    cx.memories.set(
        MemoryType::WalkTarget,
        MemoryValue::Walk(WalkTarget::to_point(point, 1.0, 0)),
    );
}

/// `doReachedTargetInteraction`：按主手和箱子内容敲定四种交互分支。
fn reached_interaction(cx: &Cx, slots: &[ItemStack]) -> Interaction {
    let held = cx.mob.equipment.get(EquipmentSlot::MainHand);
    let mut stacks = slots.iter().filter(|stack| !stack.is_empty()).peekable();
    let empty = stacks.peek().is_none();
    if held.is_empty() {
        if empty {
            Interaction::PickupNoItem
        } else {
            Interaction::PickupItem
        }
    } else if empty || stacks.any(|stack| stack.item == held.item) {
        Interaction::PlaceItem
    } else {
        Interaction::PlaceNoItem
    }
}

/// `isAnotherMobInteractingWithTarget` / `shouldQueueForTarget`：
/// `CopperGolemAi.shouldQueueForTarget`：官方读箱子方块实体的
/// `getEntitiesWithContainerOpen().isEmpty()`；Bamboo 的
/// `ContainerOpenersCounter.openCount` 就是那张表的计数（玩家和铜傀儡共用）。
fn another_mob_interacting(cx: &Cx, pos: BlockPos) -> bool {
    cx.ctx.blocks().container_open_count(pos) > 0
}

/// `isWantedBlock`：空手找铜箱子（源），拿着物品找普通 / 陷阱箱子（目标）。
fn is_wanted_block(blocks: &dyn BlockView, mob: &crate::entity::mob::Mob, pos: BlockPos) -> bool {
    let state = blocks.block_state(pos);
    if mob.equipment.get(EquipmentSlot::MainHand).is_empty() {
        state.is_tagged(block_tags::COPPER_CHESTS)
    } else {
        state.is(blocks::CHEST) || state.is(blocks::TRAPPED_CHEST)
    }
}

/// `ChestBlock.isChestBlockedAt`：`isBlockedChestByBlock`（上方是红石导体）
/// 或 `isCatSittingOnChest`（箱子上方一格盒内有坐下姿势的猫）。
fn is_target_blocked(cx: &Cx, pos: BlockPos) -> bool {
    let blocks = cx.ctx.blocks();
    if blocks.block_state(pos.above()).is_redstone_conductor() {
        return true;
    }
    let area = Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y + 1),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y + 2),
        f64::from(pos.z + 1),
    );
    let mut sitting_cat = false;
    cx.ctx.for_each_other_in(area, &mut |other| {
        if let crate::entity::KindPublic::Mob(mob) = &other.kind
            && mob.mob_type == MobType::Cat
            && mob.tame_flags & crate::entity::mob::tame::FLAG_SITTING != 0
        {
            sitting_cat = true;
        }
    });
    sitting_cat
}

/// `getTransportTarget`：搜索盒内全部箱子，按 `distToCenterSqr` 取最近的有效目标。
fn find_transport_target(cx: &Cx) -> Option<Target> {
    let blocks = cx.ctx.blocks();
    let passenger = cx.me.vehicle.is_some();
    let horizontal = if passenger {
        1
    } else {
        HORIZONTAL_SEARCH_RADIUS
    };
    let vertical = if passenger { 1 } else { VERTICAL_SEARCH_RADIUS };
    let origin = cx.me.block_position();
    let mut seen = visited_positions(cx);
    seen.append(&mut unreachable_positions(cx));
    let mut best: Option<Target> = None;
    let mut best_distance = f64::MAX;
    // 范围就是 `AABB(blockPosition).inflate(horizontal, vertical, horizontal)` 里的格子。
    // The box is exactly the cells in `AABB(blockPosition).inflate(horizontal, vertical, horizontal)`.
    for pos in blocks.chest_positions_in(origin, horizontal, vertical) {
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        let distance = cx.me.position.distance_to_sqr(center);
        if distance >= best_distance {
            continue;
        }
        // `isContainerLocked` 只看这一格：大箱子锁了一半，另一半照样是目标。
        // `isContainerLocked` looks at this cell alone: with one half of a double chest locked
        // the other is still a target.
        if !is_wanted_block(blocks, cx.mob, pos) || blocks.container_locked(pos) {
            continue;
        }
        // 大箱子是一个目标：去过哪一半都算去过（`getConnectedTargets`），压住哪一半都开不了
        // （`ChestBlock.combine`）。
        // A double chest is one target: having been at either half counts (`getConnectedTargets`)
        // and either half being blocked keeps it shut (`ChestBlock.combine`).
        let halves = [Some(pos), other_half(blocks, pos)];
        if halves
            .into_iter()
            .flatten()
            .any(|half| seen.iter().any(|entry| entry.pos == half) || is_target_blocked(cx, half))
        {
            continue;
        }
        best = Some(Target { pos });
        best_distance = distance;
    }
    best
}

/// 大箱子的另一半在哪。单箱是 `None`。
///
/// The other half of a double chest, or `None` for a single one.
fn other_half(blocks: &dyn BlockView, pos: BlockPos) -> Option<BlockPos> {
    chest::other_chest_half(|at| blocks.block_state(at), pos, blocks.block_state(pos))
}

/// `TransportItemTarget.getBlockEntityContainer`：单箱 27 格；大箱子是 `CompoundContainer`，右半
/// 在前，一共 54 格。没放过东西的一半读到的是空表，按空格子补齐。
///
/// `TransportItemTarget.getBlockEntityContainer`: 27 slots, or the 54 of a `CompoundContainer`
/// with the right half first. A half that never held anything reads as an empty list and is
/// filled up with empty slots.
fn chest_slots(blocks: &dyn BlockView, pos: BlockPos) -> Vec<ItemStack> {
    let own = |at| {
        let mut slots = blocks.container_slots(at);
        slots.resize(SLOTS_PER_CHEST, ItemStack::empty());
        slots
    };
    let Some(other) = other_half(blocks, pos) else {
        return own(pos);
    };
    let right_first = blocks.block_state(pos).get(CHEST_TYPE) == ChestType::Right;
    let (first, second) = if right_first {
        (pos, other)
    } else {
        (other, pos)
    };
    let mut slots = own(first);
    slots.append(&mut own(second));
    slots
}

/// `addItemsToContainer` 对一份只读槽位快照的推演，用来在行为里同步主手剩余量；
/// 真正改箱子的是 `Command::CopperGolemPutDown` 的落地阶段。
fn simulate_put_down(slots: &[ItemStack], held: &ItemStack) -> ItemStack {
    if held.is_empty() {
        return ItemStack::empty();
    }
    let mut rest = held.clone();
    for stack in slots {
        if stack.is_empty() {
            return ItemStack::empty();
        }
        if container::same_item_same_components(stack, &rest)
            && stack.count < crate::container::item_max(stack)
        {
            let space = crate::container::item_max(stack) - stack.count;
            rest.count -= space;
            if rest.is_empty() {
                return ItemStack::empty();
            }
        }
    }
    rest
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;

    use super::*;
    use crate::{
        BlockState, level::Level, state::HORIZONTAL_FACING, testing::TestLevel, ticks::BlockTicks,
        world::World,
    };

    /// 没放过东西的箱子也是 27 个空格子；大箱子从哪一半读都是右半在前的 54 格。
    ///
    /// A chest that never held anything still has 27 empty slots. A double chest reads as 54,
    /// right half first, from either half.
    #[test]
    fn a_chest_without_an_entry_still_has_its_slots() {
        let single = BlockPos::new(8, 64, 8);
        let right = BlockPos::new(2, 64, 3);
        let left = right.west();
        let half = |side: ChestType| {
            BlockState(blocks::CHEST)
                .with(HORIZONTAL_FACING, Direction::North)
                .with(CHEST_TYPE, side)
        };
        let mut level = TestLevel::new();
        level.write_block(single, BlockState(blocks::CHEST), 0);
        level.write_block(right, half(ChestType::Right), 0);
        level.write_block(left, half(ChestType::Left), 0);
        let cobble = ItemStack::new(items::COBBLESTONE, 5);
        let mut filled = vec![ItemStack::empty(); SLOTS_PER_CHEST];
        filled[3] = cobble.clone();
        level.set_container(left, filled);
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);

        assert_eq!(chest_slots(&world, single), vec![ItemStack::empty(); 27]);
        for from in [right, left] {
            let slots = chest_slots(&world, from);
            assert_eq!(slots.len(), 54);
            let taken: Vec<_> = (0..54).filter(|&slot| !slots[slot].is_empty()).collect();
            assert_eq!(taken, [27 + 3], "从 {from:?} 读");
            assert_eq!(slots[27 + 3], cobble);
        }
    }
}
