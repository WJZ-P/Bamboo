//! 方块实体在自己的刻内推动实体，后面的 ticker 读到更新后的空间索引。
//! Block entities push during their own tick so later tickers see the updated spatial index.

use mc_bamboo_core::{BlockPos, Direction, Vec3};

use crate::{
    Aabb, BlockState, PistonMoving, World,
    entity::{Entity, EntityKind, KindPublic, ctx::PreciseCtx, mob},
    shape::{self, CollisionContext},
};

/// 当前正在 tick 的方块实体已从表里取出，碰撞查询仍需看到它的静止部分。
/// The ticking block entity is out of the table, but its stationary shape still collides.
#[derive(Clone, Copy)]
pub enum PushSource {
    /// 活塞的实际移动方向和缩回时留在原位的底座。
    /// Actual travel direction and the base left in place during retraction.
    Piston {
        pos: BlockPos,
        travel: Direction,
        base: Option<BlockState>,
    },
    /// 潜影盒开盖推动。
    /// Movement from an opening shulker box.
    ShulkerBox,
}

impl PushSource {
    /// 推动期间查询任意一格的移动活塞形状。
    /// Resolve a moving piston's shape during this push.
    pub fn piston_shape(self, pos: BlockPos, entity: Option<&PistonMoving>) -> Option<Vec<Aabb>> {
        let Self::Piston {
            pos: source,
            travel,
            base,
        } = self
        else {
            return entity.map(PistonMoving::collision_shape);
        };
        if source == pos {
            return base.map(|state| {
                shape::collision_boxes(state, pos, CollisionContext::Empty).into_owned()
            });
        }
        entity.map(|piston| piston.collision_boxes_for(Some(travel)).into_owned())
    }
}

/// 玩家移动后要在正在执行的方块世界里同步结算的部分。
/// The part of a player contact that needs the active block world.
pub enum PlayerContact {
    /// 本格已经结算。 / This cell has been handled.
    Done,
    /// 压力板、绊线等方块写入。 / A pressure plate, tripwire or other block write.
    Block(crate::behaviour::entity_inside::InsideEntity),
    /// 折跃门接触，需要先检查当前方块实体。 / Check the gateway before starting its timer.
    Gateway,
    /// 方块伤害已经过判定，可能需要在结算前离床。 / An accepted block hit may need a bed exit.
    Hurt(mob::DamageKind, crate::level::PlayerHit),
    /// 玩家在气泡柱顶格，`sendBubbleColumnParticles` 要用世界随机数。
    /// The player is on a bubble column's top cell; the particles draw from the level random.
    BubbleParticles,
    /// 玩家被推着在细雪里水平移动，随机数已经取过，发这个雪花粒子。
    /// The player was pushed through powder snow; the draws are done, send this snowflake.
    Snowflake(crate::entity::powder_snow::Snowflake),
    /// 玩家贴着蜂蜜块侧面滑下来（带他的脚点），`maybeDoSlideEffects` 要用世界随机数。
    /// The player slid down the side of a honey block (with the feet position);
    /// `maybeDoSlideEffects` draws from the level random.
    HoneySlide(Vec3),
}

/// 活塞推完一名玩家后，`applyEffectsFromBlocks` 收集器里要写世界的动作，按官方的先后。
///
/// The world-writing actions the collector of `applyEffectsFromBlocks` leaves after a piston
/// pushed a player, in vanilla order.
pub enum PushFollowUp {
    /// `LayeredCauldronBlock.handleEntityOnFireInside`：着火的玩家让锅降一层，`state` 是访问时
    /// 读到的那一份；执行时再看 `mayInteract`。
    ///
    /// `LayeredCauldronBlock.handleEntityOnFireInside`: a burning player lowers the cauldron,
    /// `state` being the one read at the visit; `mayInteract` is checked when it runs.
    CauldronOnFire { pos: BlockPos, state: BlockState },
    /// `PowderSnowBlock.entityInside` 里着火的玩家烧掉细雪，执行时再看 `mayInteract`。
    ///
    /// A burning player melting powder snow; `mayInteract` is checked when it runs.
    MeltPowderSnow { pos: BlockPos },
    /// `playEntityOnFireExtinguishedSound`：`playSound(null, ...)`，声源 `PLAYERS`。
    ///
    /// `playEntityOnFireExtinguishedSound`: `playSound(null, ...)` in the `PLAYERS` source.
    Sound {
        position: Vec3,
        sound: u16,
        volume: f32,
        pitch: f32,
    },
}

/// 一次推动的结果：`Entity.move` 里 `applyMovementEmissionAndPlaySound` 发出的游戏事件（脚步声
/// 已经由实现方发给了别的玩家），和 `applyEffectsFromBlocks(old, new)` 要结算的访问。
///
/// One push: the game event `applyMovementEmissionAndPlaySound` emitted inside `Entity.move`
/// (the implementor already sent the step sounds to the other players), and the visits
/// `applyEffectsFromBlocks(old, new)` must dispatch.
#[derive(Default)]
pub struct PlayerPushed {
    /// 移动里发出的脚步 / 游泳事件、事件位置和上下文。
    ///
    /// The step / swim event emitted by the move, its position and context.
    pub step: Option<(
        crate::game_event::GameEvent,
        Vec3,
        crate::game_event::dispatch::EventContext,
    )>,
    /// 活塞沿途要结算的访问（方块和流体，带步号）。
    ///
    /// The visits the piston must dispatch (blocks and fluids, with their steps).
    pub visits: Vec<crate::entity::InsideVisit>,
}

/// 推动目标在轮到它时的姿势和位置。
/// A player's current pose and position when their turn comes.
pub struct PushBody {
    /// 脚点。 / Feet position.
    pub feet: Vec3,
    /// 当前姿势的实体盒。 / Current pose bounds.
    pub bounds: Aabb,
    /// 当前着地标志。 / Current ground flag.
    pub grounded: bool,
    /// 支撑方块查询的碰撞上下文。 / Collision context for the supporting block.
    pub collision: CollisionContext,
}

/// 只在活动方块的扫过范围内访问玩家。
/// Player access restricted to the active block's swept volume.
pub trait PushPlayers {
    /// 蜂蜜带动用自己的查询谓词，可以包含着地的旁观者。
    /// Honey uses its own query predicate, which can include grounded spectators.
    fn visit(&self, area: Aabb, include_spectators: bool, visit: &mut dyn FnMut(i32, Vec3, u64));
    /// 取当前位置，并在精筛之前赋粘液速度。 / Read the body and apply slime velocity before narrow-phase checks.
    fn body(&mut self, uid: i32, slime: Option<Direction>) -> Option<PushBody>;
    /// 当场移动并更新索引，返回移动里发出的游戏事件和活塞沿途要结算的访问。
    /// Move and reindex immediately, returning the game event the move emitted and the
    /// visits the piston must dispatch.
    fn move_player(&mut self, uid: i32, source: PushSource, now: i64, delta: Vec3) -> PlayerPushed;
    /// 在下一次移动之前处理这一次访问。 / Handle this visit before the next move.
    fn contact(&mut self, uid: i32, now: i64, visit: crate::entity::InsideVisit) -> PlayerContact;
    /// 这名玩家的访问都处理完了：跑收集器、雨和熄火的尾巴，交回要写世界的动作。
    /// Every visit of this player is handled: run the collector, the rain and the extinguish
    /// tail, and hand back the world-writing actions.
    fn finish_contacts(&mut self, uid: i32) -> Vec<PushFollowUp>;
    /// 在床已清空后继续方块接触伤害。 / Resume block contact damage after vacating the bed.
    fn finish_waking_contact(
        &mut self,
        uid: i32,
        kind: mob::DamageKind,
        accepted: crate::level::AcceptedHit,
        spot: Option<crate::respawn::RespawnSpot>,
    ) -> crate::PlayerHurtNow;
    /// 折跃门已允许进入。 / The gateway accepted entry.
    fn enter_gateway(&mut self, uid: i32, pos: BlockPos);
}

pub(crate) enum BlockPush<'a> {
    Sweep {
        parts: &'a [Aabb],
        offset: Vec3,
        step: f64,
        slime: bool,
        retracting_source: bool,
    },
    Carry {
        top: Aabb,
        support_box: Aabb,
        step: f64,
    },
    Lid(f64),
}

impl BlockPush<'_> {
    pub(crate) fn distance(
        &self,
        pos: BlockPos,
        dir: Direction,
        bounds: Aabb,
        feet: Vec3,
        grounded: bool,
        support: Option<BlockPos>,
    ) -> f64 {
        match *self {
            Self::Sweep {
                parts,
                offset,
                step,
                ..
            } => {
                let mut overlap = 0.0_f64;
                for part in parts {
                    let face = movement_area(part.moved(offset.x, offset.y, offset.z), dir, step);
                    if face.intersects(bounds) {
                        overlap = overlap.max(penetration(face, dir, bounds));
                        if overlap >= step {
                            break;
                        }
                    }
                }
                if overlap > 0.0 {
                    overlap.min(step) + 0.01
                } else {
                    0.0
                }
            }
            Self::Carry { top, step, .. }
                if grounded
                    && (support == Some(pos)
                        || (top.min_x..=top.max_x).contains(&feet.x)
                            && (top.min_z..=top.max_z).contains(&feet.z)) =>
            {
                step
            }
            Self::Carry { .. } => 0.0,
            Self::Lid(step) => step,
        }
    }

    fn correction(&self, pos: BlockPos, dir: Direction, bounds: Aabb) -> f64 {
        let Self::Sweep {
            step,
            retracting_source: true,
            ..
        } = *self
        else {
            return 0.0;
        };
        let base = Aabb::new(0., 0., 0., 1., 1., 1.).at(pos);
        if !base.intersects(bounds) {
            return 0.0;
        }
        let out = dir.opposite();
        let depth = penetration(base, out, bounds) + 0.01;
        let clipped = depth.min(base.size(out.axis()) + 0.01);
        if (depth - clipped).abs() < 0.01 {
            depth.min(step) + 0.01
        } else {
            0.0
        }
    }
}

fn movement_area(mut bounds: Aabb, dir: Direction, step: f64) -> Aabb {
    match dir {
        Direction::East => {
            bounds.min_x = bounds.max_x;
            bounds.max_x += step;
        }
        Direction::West => {
            bounds.max_x = bounds.min_x;
            bounds.min_x -= step;
        }
        Direction::Up => {
            bounds.min_y = bounds.max_y;
            bounds.max_y += step;
        }
        Direction::Down => {
            bounds.max_y = bounds.min_y;
            bounds.min_y -= step;
        }
        Direction::South => {
            bounds.min_z = bounds.max_z;
            bounds.max_z += step;
        }
        Direction::North => {
            bounds.max_z = bounds.min_z;
            bounds.min_z -= step;
        }
    }
    bounds
}

fn penetration(face: Aabb, dir: Direction, bounds: Aabb) -> f64 {
    let axis = dir.axis();
    if dir.is_positive() {
        face.max(axis) - bounds.min(axis)
    } else {
        bounds.max(axis) - face.min(axis)
    }
}

impl World<'_> {
    /// 对拍普通活塞查询的访问顺序。 / Visit order for an ordinary piston sweep.
    #[cfg(feature = "oracle-samples")]
    pub fn piston_query_order(&mut self, area: Aabb) -> Vec<i32> {
        self.block_push_targets(area, false)
            .map(|(uid, _)| uid)
            .collect()
    }

    pub(crate) fn block_push_targets(
        &mut self,
        area: Aabb,
        include_spectators: bool,
    ) -> impl ExactSizeIterator<Item = (i32, bool)> + use<> {
        let first = foot_section(Vec3::new(
            area.min_x - 2.0,
            area.min_y - 4.0,
            area.min_z - 2.0,
        ));
        let last = foot_section(Vec3::new(area.max_x + 2.0, area.max_y, area.max_z + 2.0));
        let mut targets = Vec::new();
        let mut collect = |feet, order, uid, player| {
            let (x, y, z) = foot_section(feet);
            if (first.0..=last.0).contains(&x)
                && (first.1..=last.1).contains(&y)
                && (first.2..=last.2).contains(&z)
            {
                targets.push((
                    crate::entity::store::section_key((x, y, z)),
                    order,
                    uid,
                    player,
                ));
            }
        };
        self.level.for_each_entity_in(area, &mut |row| {
            let ignores_push = match &row.kind {
                KindPublic::AreaEffectCloud(_)
                | KindPublic::OminousItemSpawner(_)
                | KindPublic::Decor(_) => true,
                KindPublic::Mob(mob) => {
                    mob.mob_type == mob::MobType::ArmorStand && mob.armor_stand.is_marker()
                }
                _ => false,
            };
            if !row.removed && !ignores_push {
                collect(
                    row.position,
                    self.level.entities_table().section_order(row.uid),
                    row.uid,
                    false,
                );
            }
        });
        if let Some(players) = self.level.push_players() {
            players.visit(area, include_spectators, &mut |uid, feet, joined| {
                collect(feet, joined, uid, true)
            });
        }
        // 推动前取一次名单，段内按最近一次进入的先后。
        // Snapshot the targets before pushing in order of last entry into each section.
        targets.sort_unstable();
        targets.into_iter().map(|(_, _, uid, player)| (uid, player))
    }

    pub(crate) fn push_from_block(
        &mut self,
        pos: BlockPos,
        dir: Direction,
        area: Aabb,
        source: PushSource,
        push: BlockPush<'_>,
    ) {
        let targets = self.block_push_targets(area, matches!(push, BlockPush::Carry { .. }));
        if targets.len() == 0 {
            return;
        }
        let previous = self.push_source.replace(source);
        let now = self.ticks.now();
        for (uid, player) in targets {
            if player {
                self.push_block_player(uid, pos, dir, source, &push);
                continue;
            }
            let Some(mut entity) = self.level.take_entity(uid) else {
                continue;
            };
            let mut ctx = PreciseCtx::new(self, uid);
            if matches!(push, BlockPush::Sweep { slime: true, .. }) && takes_slime_velocity(&entity)
            {
                let component = if dir.is_positive() { 1.0 } else { -1.0 };
                entity.delta = crate::entity::with_axis(entity.delta, dir.axis(), component);
            }
            let distance = push.distance(
                pos,
                dir,
                entity.bounding_box(),
                entity.position,
                entity.on_ground,
                entity.main_supporting_block,
            );
            if distance > 0.0 {
                move_by_block(&mut entity, &mut ctx, source, now, dir, distance);
                let correction = push.correction(pos, dir, entity.bounding_box());
                if correction > 0.0 {
                    move_by_block(
                        &mut entity,
                        &mut ctx,
                        source,
                        now,
                        dir.opposite(),
                        correction,
                    );
                }
            }
            let removed = entity.removed;
            self.level.put_entity(entity);
            if removed {
                self.remove_entity(uid);
            }
        }
        self.push_source = previous;
    }

    fn push_block_player(
        &mut self,
        uid: i32,
        pos: BlockPos,
        dir: Direction,
        source: PushSource,
        push: &BlockPush<'_>,
    ) {
        let slime = matches!(push, BlockPush::Sweep { slime: true, .. }).then_some(dir);
        let Some(body) = self.level.push_players().and_then(|p| p.body(uid, slime)) else {
            return;
        };
        let support = if let BlockPush::Carry { support_box, .. } = push
            && body.grounded
        {
            let below = crate::entity::landing::support_slice(body.bounds);
            let mut contacts = self.block_collisions(below, body.collision);
            if below.intersects(*support_box) {
                contacts.push((pos, Vec::new()));
            }
            super::nearest_supporting(body.feet, contacts)
        } else {
            None
        };
        let step = push.distance(pos, dir, body.bounds, body.feet, body.grounded, support);
        if step <= 0.0 {
            return;
        }
        self.move_player_from_block(uid, source, Vec3::default().relative(dir, step));
        if matches!(
            push,
            BlockPush::Sweep {
                retracting_source: true,
                ..
            }
        ) && let Some(body) = self.level.push_players().and_then(|p| p.body(uid, None))
        {
            let correction = push.correction(pos, dir, body.bounds);
            if correction > 0.0 {
                self.move_player_from_block(
                    uid,
                    source,
                    Vec3::default().relative(dir.opposite(), correction),
                );
            }
        }
    }

    fn move_player_from_block(&mut self, uid: i32, source: PushSource, delta: Vec3) {
        let now = self.game_time();
        let Some(players) = self.level.push_players() else {
            return;
        };
        let pushed = players.move_player(uid, source, now, delta);
        // `Entity.move` 在挪完之后、`moveEntityByPiston` 的 `applyEffectsFromBlocks` 之前发声。
        // `Entity.move` emits after the move and before `moveEntityByPiston`'s
        // `applyEffectsFromBlocks`.
        if let Some((event, position, context)) = pushed.step {
            self.game_event(event, position, context);
        }
        for visit in pushed.visits {
            let (pos, state) = (visit.pos, visit.state);
            let Some(players) = self.level.push_players() else {
                return;
            };
            match players.contact(uid, now, visit) {
                PlayerContact::Done => {}
                PlayerContact::BubbleParticles => {
                    crate::entity::bubble_column::send_particles(self, pos);
                }
                PlayerContact::Snowflake(flake) => {
                    self.push_effect(crate::Effect::Snowflake(flake));
                }
                // `HoneyBlock.maybeDoSlideEffects`：`Player.playSound` 不发给自己（`PLAYERS`），
                // 实体事件 53 发给跟踪他的人和他自己。
                // `HoneyBlock.maybeDoSlideEffects`: `Player.playSound` skips the player himself
                // (`PLAYERS`); entity event 53 goes to the trackers and the player.
                PlayerContact::HoneySlide(at) => {
                    if self.random().next_int(5) == 0 {
                        self.play_sound(
                            at,
                            mc_bamboo_data::sounds::sound_event(
                                "minecraft:block.honey_block.slide",
                            ),
                            mc_bamboo_data::sounds::PLAYERS,
                            1.0,
                            1.0,
                            true,
                        );
                    }
                    if self.random().next_int(5) == 0 {
                        self.push_effect(crate::Effect::EntityEvent {
                            entity: uid,
                            event: 53,
                        });
                    }
                }
                PlayerContact::Block(entity) => {
                    crate::behaviour::entity_inside::entity_inside(self, pos, state, &entity)
                }
                PlayerContact::Gateway => {
                    if crate::behaviour::misc::end_gateway::EndGatewayBlockEntity::enter(self, pos)
                        && let Some(players) = self.level.push_players()
                    {
                        players.enter_gateway(uid, pos);
                    }
                }
                PlayerContact::Hurt(kind, hit) => {
                    self.resolve_player_hit(uid, hit, |level, accepted, spot| {
                        level
                            .push_players()
                            .map_or_else(Default::default, |players| {
                                players.finish_waking_contact(uid, kind, accepted, spot)
                            })
                    });
                }
            }
        }
        // `moveEntityByPiston` 的 `applyEffectsFromBlocks(old, new)` 剩下的那一半：收集器里
        // 排着的动作、雨、熄火声和 `-getFireImmuneTicks()`。
        // The rest of `moveEntityByPiston`'s `applyEffectsFromBlocks(old, new)`: the queued
        // collector actions, rain, the extinguish sound and `-getFireImmuneTicks()`.
        let Some(players) = self.level.push_players() else {
            return;
        };
        for follow_up in players.finish_contacts(uid) {
            match follow_up {
                PushFollowUp::CauldronOnFire { pos, state } => {
                    if self.player_may_interact(uid, pos) {
                        crate::behaviour::misc::handle_entity_on_fire_inside(self, uid, pos, state);
                    }
                }
                PushFollowUp::MeltPowderSnow { pos } => {
                    if self.player_may_interact(uid, pos)
                        && !self.vetoes_entity_change(uid, pos, crate::BlockState::AIR)
                    {
                        let _ = self.destroy_block(pos, false, crate::world::UPDATE_LIMIT);
                    }
                }
                PushFollowUp::Sound {
                    position,
                    sound,
                    volume,
                    pitch,
                } => self.play_sound(
                    position,
                    sound,
                    mc_bamboo_data::sounds::PLAYERS,
                    volume,
                    pitch,
                    false,
                ),
            }
        }
    }
}

impl World<'_> {
    /// 潜影贝开壳时对一个目标的 `entity.move(MoverType.SHULKER, movement)`。官方遍历时才看
    /// `noPhysics`，这里也在挪之前看：开着的不动。依附实体走 `BlockAttachedEntity.move`（被推就
    /// `kill` 加掉落，固定展示框不理），箭在外力移动后看 `shouldFall`，其余照 `Entity.move` 带碰撞地挪。
    ///
    /// One `entity.move(MoverType.SHULKER, movement)` from an opening shulker lid. Vanilla reads
    /// `noPhysics` while iterating, so it is checked right before the move: such entities stay.
    /// Block-attached entities take `BlockAttachedEntity.move` (killed and dropped when pushed,
    /// fixed frames ignore it), arrows check `shouldFall` after an outside move, and the rest
    /// move with collisions like `Entity.move`.
    pub(crate) fn move_by_shulker_lid(&mut self, uid: i32, player: bool, movement: Vec3) {
        if player {
            self.move_player_from_block(uid, PushSource::ShulkerBox, movement);
            return;
        }
        let Some(mut entity) = self.level.take_entity(uid) else {
            return;
        };
        if !entity.removed && !no_physics_for_lid(&entity) {
            let mut ctx = PreciseCtx::new(self, uid);
            if !move_attached(&mut entity, &mut ctx) {
                if matches!(entity.kind, EntityKind::Mob(_)) {
                    entity
                        .with_mob(|me, mob| mob::motion::move_living(me, mob, &mut ctx, movement));
                } else {
                    entity.move_entity(&mut ctx, movement);
                }
                if matches!(entity.kind, EntityKind::Arrow(_)) {
                    crate::entity::arrow::fall_after_external_move(&mut entity, &ctx);
                }
            }
        }
        let removed = entity.removed;
        self.level.put_entity(entity);
        if removed {
            self.remove_entity(uid);
        }
    }
}

/// 潜影贝开壳那一刻目标的 `noPhysics`：潜影贝不推它们。生物看自己的标记（恼鬼只在自己那一刻里
/// 打开），掉落物看卡在方块里时的标记，箭看 `noPhysics`；潜影弹、药水云、不祥之物生成器和展示类
/// 实体（展示实体、交互实体、标记）恒为真。
///
/// A target's `noPhysics` when the lid opens; shulkers skip such entities. Mobs read their own
/// flag (a vex only sets it inside its own tick), items the stuck-in-a-block flag and arrows
/// `noPhysics`; shulker bullets, area effect clouds, ominous item spawners and the decor kinds
/// (displays, interactions, markers) always have it.
fn no_physics_for_lid(entity: &Entity) -> bool {
    match &entity.kind {
        EntityKind::Mob(mob) => mob.no_physics,
        EntityKind::Item(_) => entity.item_no_physics,
        EntityKind::Arrow(arrow) => arrow.no_physics,
        EntityKind::ShulkerBullet(_)
        | EntityKind::AreaEffectCloud(_)
        | EntityKind::OminousItemSpawner(_)
        | EntityKind::Decor(_) => true,
        _ => false,
    }
}

fn foot_section(feet: Vec3) -> (i32, i32, i32) {
    let axis = |v: f64| (v.floor() as i32).div_euclid(16);
    (axis(feet.x), axis(feet.y), axis(feet.z))
}

fn takes_slime_velocity(entity: &Entity) -> bool {
    match &entity.kind {
        EntityKind::Mob(m) => {
            m.mob_type != mob::MobType::Shulker
                && m.controlling_passenger(entity.passengers.first().copied())
                    .is_none_or(|uid| uid >= crate::entity::FIRST_ENTITY_ID)
        }
        EntityKind::Boat(_) => !crate::entity::boat::first_passenger_is_player(entity),
        _ => true,
    }
}

fn move_by_block(
    entity: &mut Entity,
    ctx: &mut PreciseCtx<'_, '_>,
    source: PushSource,
    now: i64,
    dir: Direction,
    distance: f64,
) {
    use crate::entity::ctx::EntityCtx;
    let piston = matches!(source, PushSource::Piston { .. });
    let from = entity.position;
    let mut delta = Vec3::default().relative(dir, distance);
    if move_attached(entity, ctx) {
        return;
    }
    // 降频（Bamboo 自己的机制）：被活塞推的生物下一刻必须醒着，落地、卡位和接下来的推挤
    // 照全速算。
    // Throttling (Bamboo's own mechanism): a mob pushed by a piston must be awake next tick
    // so landing, wedging and further pushes run at full rate.
    if piston && let EntityKind::Mob(mob) = &mut entity.kind {
        mob.throttle.keep_awake_after_push(now);
    }
    let no_physics = match &entity.kind {
        EntityKind::Mob(mob) => mob.no_physics,
        EntityKind::Item(_) => entity.item_no_physics,
        EntityKind::Arrow(arrow) => arrow.no_physics,
        EntityKind::ShulkerBullet(_) => true,
        _ => false,
    };
    if no_physics {
        entity.position = from.add(delta);
        entity.horizontal_collision = false;
        entity.vertical_collision = false;
        entity.vertical_collision_below = false;
        if piston {
            entity.movement_this_tick.pop();
        }
        return;
    }
    if piston {
        delta = entity
            .piston_deltas
            .get_or_insert_with(Default::default)
            .limit(now, delta);
        if delta != Vec3::default() && entity.stuck_speed_multiplier.length_sqr() > 1.0e-7 {
            entity.stuck_speed_multiplier = Vec3::default();
            entity.delta = Vec3::default();
        }
    }
    if delta != Vec3::default() {
        if matches!(entity.kind, EntityKind::Mob(_)) {
            entity.with_mob(|me, mob| {
                if mob.mob_type == mob::MobType::Shulker && !piston {
                    mob::shulker::teleport_somewhere(me, mob, ctx);
                } else {
                    mob::motion::move_living(me, mob, ctx, delta);
                    if mob.mob_type == mob::MobType::Shulker && me.vehicle.is_none() {
                        let to = me.position;
                        me.position = from;
                        mob::shulker::set_pos(me, mob, to);
                    }
                }
            });
        } else {
            entity.move_entity(ctx, delta);
        }
    }
    if matches!(entity.kind, EntityKind::Arrow(_)) {
        crate::entity::arrow::fall_after_external_move(entity, ctx);
    }
    if piston {
        if entity.removed {
            entity.movement_this_tick.pop();
            return;
        }
        if matches!(entity.kind, EntityKind::Mob(_)) {
            entity.with_mob(|me, mob| mob::motion::apply_effects_along(me, mob, ctx, from));
        } else {
            entity
                .apply_effects_along(ctx.blocks(), from)
                .emit(entity, ctx);
        }
        entity.movement_this_tick.pop();
    }
}

fn move_attached(entity: &mut Entity, ctx: &mut PreciseCtx<'_, '_>) -> bool {
    use crate::entity::{
        ctx::{Command, EntityCtx},
        hanging::{self, HangingDrop, HangingDropKind, HangingHurt},
        mob::{DamageKind, DamageSource},
    };
    let breaks = match &entity.kind {
        EntityKind::Cushion(_) | EntityKind::LeashKnot(_) | EntityKind::Painting(_) => true,
        EntityKind::ItemFrame(frame) => !frame.fixed,
        _ => return false,
    };
    // 插件的受伤事件和爆炸的推力一样按「被推」问；方块推的没有造成者。
    // The plugin hurt event asks as for an explosion's push; nobody causes a block's push.
    let by = DamageSource::environment(DamageKind::PUSH);
    if !breaks || hanging::vetoed(ctx.world(), entity, &HangingHurt::push(&by)) {
        return true;
    }
    let (kind, pos, direction, custom_name) = match &mut entity.kind {
        EntityKind::Cushion(_) => {
            crate::entity::cushion::break_from_tick(entity, ctx, None, true);
            return true;
        }
        EntityKind::LeashKnot(_) => {
            entity.discard();
            ctx.emit(
                Command::LeashKnotUntied {
                    position: entity.position,
                    killed: true,
                },
                entity,
            );
            return true;
        }
        EntityKind::Painting(p) => (
            HangingDropKind::Painting,
            p.pos,
            p.direction,
            p.custom_name.clone(),
        ),
        EntityKind::ItemFrame(frame) => (
            HangingDropKind::ItemFrame {
                glowing: frame.glowing,
                item: std::mem::replace(
                    &mut frame.item,
                    mc_bamboo_protocol::item::ItemStack::empty(),
                ),
                drop_chance: frame.drop_chance,
                fixed: false,
            },
            frame.pos,
            frame.direction,
            frame.custom_name.clone(),
        ),
        _ => return false,
    };
    entity.discard();
    ctx.emit(
        Command::DropHanging(HangingDrop {
            kind,
            position: entity.position,
            pos,
            direction,
            custom_name,
            killed: true,
        }),
        entity,
    );
    true
}
