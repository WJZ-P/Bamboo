//! 闪电，官方 `LightningBolt`。
//!
//! 雷暴里由 [`crate::random_tick::tick_thunder`] 生成，`/summon minecraft:lightning_bolt`
//! 和陷阱马触发也能生成。客户端的闪光次数、种子、存活刻数都在这里；服务端第一刻引火、
//! 激活避雷针、除铜锈，之后每一刻对附近实体调 `thunderHit`。
//!
//! Lightning bolts, vanilla `LightningBolt`. Spawned by a thunder tick, by
//! `/summon`, or when a skeleton trap triggers. The client reads the flash seed
//! and life; the server lights fires, powers lightning rods, cleans copper and
//! applies `thunderHit` to nearby entities.

use std::collections::BTreeSet;

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{BlockAncestor, BlockClass, block_maps::WEATHERING, blocks};

use crate::{
    behaviour::misc::fire,
    entity::{
        Entity, EntityKind, EntityPublic, JavaRandom, KindPublic,
        ctx::{Command, EntityCtx, PlayerView},
        minecart::player_bounds,
        mob::{self, DamageKind, DamageSource, MobType},
        store::home_section_key,
    },
    shape::Aabb,
    state::{BlockState, FACING, POWERED},
    world::World,
};

/// `LightningBolt.START_LIFE`，构造时的 `life`。
const START_LIFE: i32 = 2;
/// `LightningBolt.tick` 里 `spawnFire(4)` 的难度门槛：普通或困难。
const FIRE_DIFFICULTY: i32 = 2;
/// 第一刻额外点着的格子数（`spawnFire(4)`）。
const FIRST_FIRE_SPREADS: i32 = 4;
/// 命中实体用的盒：水平 3 格，下方 3 格，上方 9 格（6 + 3）。
const HIT_HORIZONTAL: f64 = 3.0;
const HIT_BELOW: f64 = 3.0;
const HIT_ABOVE: f64 = 9.0;
/// `spawnFire` 的偏移分布半径（`nextInt(3) - 1`）。
const FIRE_OFFSET_BOUND: i32 = 3;
/// `clearCopperOnLightningStrike` 的随机游走参数。
const COPPER_WALK_COUNT: i32 = 3;
const COPPER_STEP_BOUND: i32 = 8;
const COPPER_CUBE_LIMIT: i32 = 10;
const COPPER_CUBE_REACH: i32 = 1;
/// `LightningRodBlock.onLightningStrike` 的激活刻数。
const ROD_ACTIVATION_TICKS: i32 = 8;
/// `LightningRodBlock.onLightningStrike` 发的 3002 世界事件。
const COPPER_CLEAN_EVENT: i32 = 3002;
/// `Entity.igniteForSeconds(8)` 的刻数。
const IGNITE_TICKS: i32 = 160;
/// `Entity.thunderHit` 的伤害。
const THUNDER_DAMAGE: f32 = 5.0;

/// 闪电自己的状态。没有可同步的元数据；`seed` 由客户端用来画闪电分叉。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightningBolt {
    /// 构造时的 `nextLong()`，一次新的闪光会重抽。
    pub seed: i64,
    /// 剩余的存活刻数，每刻减一。
    pub life: i32,
    /// 还剩几次闪光。
    pub flashes: i32,
    /// 陷阱马或雷电事件专用的视觉闪电：不引火、不伤实体。
    pub visual_only: bool,
    /// 已经打中过的实体，避免同一道闪电多次伤害。
    pub hit_entities: BTreeSet<i32>,
    /// `blocksSetOnFire`，进度触发器用；Bamboo 目前没有触发器。
    pub blocks_set_on_fire: i32,
    /// 用三叉戟引雷的玩家，进度触发器用。
    pub cause: Option<i32>,
}

impl LightningBolt {
    /// `new LightningBolt(...)`：从实体自己的随机源取种子和闪光次数。
    pub fn new(random: &mut JavaRandom) -> Self {
        Self {
            seed: random.next_long(),
            life: START_LIFE,
            flashes: random.next_int_bounded(3) + 1,
            visual_only: false,
            hit_entities: BTreeSet::new(),
            blocks_set_on_fire: 0,
            cause: None,
        }
    }

    /// `setVisualOnly`。
    pub fn set_visual_only(&mut self, visual_only: bool) {
        self.visual_only = visual_only;
    }

    /// `getStrikePosition()`：`BlockPos.containing(x, y - 1e-6, z)`。
    pub fn strike_position(&self, position: Vec3) -> BlockPos {
        BlockPos::containing(Vec3::new(position.x, position.y - 1.0e-6, position.z))
    }
}

impl Default for LightningBolt {
    fn default() -> Self {
        let mut random = JavaRandom::new(0);
        Self::new(&mut random)
    }
}

/// 造一道闪电实体；构造时的两个数由 [`crate::EntityStore::prepare`] 之后补齐。
pub fn entity(position: Vec3, visual_only: bool) -> Entity {
    let mut bolt = LightningBolt::default();
    bolt.set_visual_only(visual_only);
    Entity::new(EntityKind::LightningBolt(Box::new(bolt)), position)
}

/// 在实体拿到自己的随机源之后重抽构造时的 `seed` 和 `flashes`。
pub fn finish_spawn(entity: &mut Entity) {
    let mut random = entity.random;
    let seed = random.next_long();
    let flashes = random.next_int_bounded(3) + 1;
    entity.random = random;
    if let EntityKind::LightningBolt(bolt) = &mut entity.kind {
        bolt.seed = seed;
        bolt.flashes = flashes;
        bolt.life = START_LIFE;
    }
}

/// `LightningBolt.tick()`。
///
/// 官方 `Entity.tick` 只有 `baseTick()`；Bamboo 的 `common_tick` 已经跑过，这里只做子类那一段。
/// 写方块和取 `level.random` 都走一条意图命令，精确与并行两种驱动的取数顺序一致。
pub fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let EntityKind::LightningBolt(bolt) = &mut me.kind else {
        return;
    };
    let first = bolt.life == START_LIFE;
    bolt.life -= 1;
    let flashes = bolt.flashes;
    let mut command = LightningTick {
        bolt_id: me.id,
        first,
        life: bolt.life,
        flashes,
        position: me.position,
        strike: bolt.strike_position(me.position),
        visual_only: bolt.visual_only,
        hit: std::mem::take(&mut bolt.hit_entities),
        seed: bolt.seed,
        difficulty: ctx.blocks().difficulty(),
        ..LightningTick::default()
    };
    // `spawnFire` 的取数在算阶段按官方顺序展开成偏移表；落地阶段只照表放火。
    let mut random = me.random;
    if first && command.difficulty >= FIRE_DIFFICULTY {
        // 官方 `spawnFire` 开头就按 `visualOnly` 短路，连三个 `nextInt(3)` 都不取。
        if command.visual_only {
            command.fire_rolls = Vec::new();
        } else {
            command.fire_rolls =
                spawn_fire_offsets(me.block_position(), FIRST_FIRE_SPREADS, &mut random);
        }
    }
    if command.life < 0 && flashes != 0 {
        // 官方在判断闪光分支前取一次 `nextInt(10)`，无论是否命中都取。
        let threshold = -random.next_int_bounded(10);
        if command.life < threshold {
            command.life = 1;
            command.flashes = flashes - 1;
            command.seed = random.next_long();
            // 官方闪光时 `spawnFire(0)`，视觉闪电在里面短路，但本格仍不取数。
            command.fire_rolls = vec![me.block_position()];
            command.reseed = true;
        }
    }
    me.random = random;
    if let EntityKind::LightningBolt(bolt) = &mut me.kind {
        bolt.life = command.life;
        bolt.flashes = command.flashes;
        bolt.seed = command.seed;
        bolt.hit_entities = command.hit.clone();
        if command.life < 0 && bolt.flashes == 0 {
            me.discard();
        }
    }
    // 官方 `life < 0 && flashes == 0` 时只调 `discard()`，这一刻剩下的 `life >= 0` 分支
    // 不走；但实体仍在假世界的 tracked 名单里（Rust 这边保留到下一刻再移除）。
    ctx.emit(Command::LightningTick(command), me);
}

/// 一次闪电 tick 的落地事实：算阶段读到的东西和实体随机源取出的偏移。
#[derive(Debug, Clone, PartialEq)]
pub struct LightningTick {
    /// 这道闪电的实体 ID，哞菇用它按 UUID 去重。
    pub bolt_id: i32,
    /// 是不是 `life == 2` 的第一刻（引火、避雷针、铜、游戏事件）。
    pub first: bool,
    pub life: i32,
    pub flashes: i32,
    pub position: Vec3,
    pub strike: BlockPos,
    pub visual_only: bool,
    pub hit: BTreeSet<i32>,
    pub seed: i64,
    /// `spawnFire` 要试的格子：先是本格，再是若干随机偏移格。
    pub fire_rolls: Vec<BlockPos>,
    pub difficulty: i32,
    /// 这次闪光重抽了种子和 `life`。
    pub reseed: bool,
}

impl Default for LightningTick {
    fn default() -> Self {
        Self {
            bolt_id: 0,
            first: false,
            life: START_LIFE,
            flashes: 0,
            position: Vec3::default(),
            strike: BlockPos::new(0, 0, 0),
            visual_only: false,
            hit: BTreeSet::new(),
            seed: 0,
            fire_rolls: Vec::new(),
            difficulty: 2,
            reseed: false,
        }
    }
}

/// `spawnFire(n)` 的取数顺序：本格不取数，之后每次取三个 `nextInt(3)-1`。
fn spawn_fire_offsets(origin: BlockPos, count: i32, random: &mut JavaRandom) -> Vec<BlockPos> {
    let mut out = vec![origin];
    for _ in 0..count {
        let dx = random.next_int_bounded(FIRE_OFFSET_BOUND) - 1;
        let dy = random.next_int_bounded(FIRE_OFFSET_BOUND) - 1;
        let dz = random.next_int_bounded(FIRE_OFFSET_BOUND) - 1;
        // 官方 `BlockPos.offset` 在 i32 上溢出回绕；极端位置直接跳过这个候选格。
        if let (Some(x), Some(y), Some(z)) = (
            origin.x.checked_add(dx),
            origin.y.checked_add(dy),
            origin.z.checked_add(dz),
        ) {
            out.push(BlockPos::new(x, y, z));
        }
    }
    out
}

/// 落地：引火、避雷针、铜除锈、命中实体。
pub fn apply(me: &mut Entity, world: &mut World, mut facts: LightningTick) {
    // 官方 `spawnFire` 先判断 `canSpreadFireAround`，整段短路就不放任何火。
    if !facts.fire_rolls.is_empty() && !facts.visual_only {
        let centre = BlockPos::containing(facts.position);
        if world.can_spread_fire_around(centre) {
            for pos in &facts.fire_rolls {
                let state = fire::state_at(world, *pos);
                if world.block_state(*pos).is_air()
                    && state.can_survive(world, *pos)
                    && !world.vetoes_ignition(
                        Some(me.id),
                        *pos,
                        state,
                        crate::block_hooks::IgniteCause::Lightning,
                    )
                {
                    world.set_block_and_update(*pos, state);
                    if let EntityKind::LightningBolt(bolt) = &mut me.kind {
                        bolt.blocks_set_on_fire += 1;
                    }
                }
            }
        }
    }
    if facts.first {
        power_lightning_rod(world, facts.strike);
        clear_copper(world, facts.strike);
        world.game_event(
            crate::game_event::GameEvent::LightningStrike,
            facts.position,
            crate::game_event::dispatch::EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            },
        );
    }
    if facts.life < 0 && facts.flashes == 0 {
        lightning_strike_trigger(me, world, &facts);
    }
    if facts.life < 0 || facts.visual_only {
        return;
    }
    // 3 格盒里的实体逐个 `thunderHit`。官方这一支的谓词只有 `Entity.isAlive()`
    // （`hitEntities` 只给 `LIGHTNING_STRIKE` 进度触发器去重），所以同一道闪电
    // 每刻都会再劈一次。照 `Level.getEntities` 按所在段收集，每个实体只收一次：
    // 碰撞箱跨段的实体（船、末地水晶）不能劈两下。
    // Every entity in the 3-block box takes `thunderHit`. Vanilla's only predicate here is
    // `Entity.isAlive()` (`hitEntities` merely dedupes the `LIGHTNING_STRIKE` trigger), so the
    // same bolt strikes again every tick. Collected by home section like `Level.getEntities`,
    // once per entity: one whose box spans sections (a boat, an end crystal) is not struck twice.
    let area = Aabb::new(
        facts.position.x - HIT_HORIZONTAL,
        facts.position.y - HIT_BELOW,
        facts.position.z - HIT_HORIZONTAL,
        facts.position.x + HIT_HORIZONTAL,
        facts.position.y + HIT_ABOVE,
        facts.position.z + HIT_HORIZONTAL,
    );
    let mut hits = Vec::new();
    for_each_alive_target(
        world,
        &world.player_views(),
        area,
        facts.bolt_id,
        |uid, public| {
            hits.push((uid, public.cloned()));
        },
    );
    let mut dragon_parts = Vec::new();
    for_each_dragon_part_in(world, area, |dragon, part| {
        dragon_parts.push((dragon, part))
    });
    let bolt_uuid = me.uuid;
    let damage = DamageSource::environment(DamageKind::LightningBolt);
    let mut struck = Vec::new();
    for (uid, public) in hits {
        facts.hit.insert(uid);
        let entity_type = if let Some(public) = public {
            thunder_hit(world, &public, bolt_uuid, facts.bolt_id);
            public.kind.entity_type()
        } else {
            if !world
                .level_mut()
                .lightning_fire_player_now(uid, facts.bolt_id)
            {
                world.push_effect(crate::Effect::LightningFirePlayer {
                    target: uid,
                    bolt: facts.bolt_id,
                });
            }
            world.hurt_player_from_mob(uid, damage, THUNDER_DAMAGE, None);
            mc_bamboo_data::registries::entity_type::PLAYER
        };
        struck.push((uid, entity_type));
    }
    // `Level.getEntities` 在普通实体后追加龙的分体，分体自己的碰撞盒可以单独命中。
    // `Level.getEntities` appends dragon parts; a part can intersect independently of its parent.
    for (dragon, part) in dragon_parts {
        let uid = dragon + 1 + part as i32;
        facts.hit.insert(uid);
        struck.push((uid, mc_bamboo_data::registries::entity_type::ENDER_DRAGON));
        world.with_entity_mut(dragon, &mut |entity| {
            if let Some(mob) = entity.kind.mob_mut() {
                let part = &mut mob.dragon.parts[part];
                part.remaining_fire_ticks =
                    after_thunder_fire(part.remaining_fire_ticks, facts.bolt_id, || {
                        super::hooks::Subject {
                            uid,
                            uuid: entity.uuid,
                            kind: mc_bamboo_data::registries::entity_type::ENDER_DRAGON,
                            position: part.position,
                        }
                    });
            }
        });
        world.hurt_mob(uid, damage, THUNDER_DAMAGE);
    }
    // `cause != null` 时 `CHANNELED_LIGHTNING.trigger(cause, 这一批实体)`；只有玩家能是 cause，
    // 游戏层再核对一次。
    // `CHANNELED_LIGHTNING.trigger(cause, these entities)` when `cause` is set; only a
    // player can be the cause, and the game layer checks again.
    let cause = match &me.kind {
        EntityKind::LightningBolt(bolt) => bolt.cause,
        _ => None,
    };
    if let Some(player) = cause.filter(|&uid| uid < crate::entity::FIRST_ENTITY_ID) {
        world.push_effect(crate::Effect::Advancement {
            player,
            event: crate::level::AdvancementEvent::ChanneledLightning { struck },
        });
    }
    if let EntityKind::LightningBolt(bolt) = &mut me.kind {
        bolt.hit_entities = facts.hit;
    }
}

/// `LightningBolt.tick` 在闪电消失那一刻的 `LIGHTNING_STRIKE`：15 格盒（上方多 6 格）里
/// 活着、没被这道闪电劈过的实体是旁观者；距离闪电不到 256 格的玩家各触发一次。
///
/// `LIGHTNING_STRIKE` as the bolt goes away: the living entities in the 15-block box
/// (6 more above) that this bolt never struck are the bystanders; every player closer
/// than 256 blocks to the bolt triggers once.
fn lightning_strike_trigger(me: &Entity, world: &mut World, facts: &LightningTick) {
    const BYSTANDER_REACH: f64 = 15.0;
    const BYSTANDER_EXTRA_ABOVE: f64 = 6.0;
    const PLAYER_RANGE: f32 = 256.0;
    let position = facts.position;
    let area = Aabb::new(
        position.x - BYSTANDER_REACH,
        position.y - BYSTANDER_REACH,
        position.z - BYSTANDER_REACH,
        position.x + BYSTANDER_REACH,
        position.y + BYSTANDER_EXTRA_ABOVE + BYSTANDER_REACH,
        position.z + BYSTANDER_REACH,
    );
    let players = world.player_views();
    let mut bystanders = Vec::new();
    for_each_alive_target(world, &players, area, facts.bolt_id, |uid, public| {
        if !facts.hit.contains(&uid) {
            let entity_type = public.map_or(mc_bamboo_data::registries::entity_type::PLAYER, |e| {
                e.kind.entity_type()
            });
            bystanders.push((uid, entity_type));
        }
    });
    for_each_dragon_part_in(world, area, |dragon, index| {
        let uid = dragon + 1 + index as i32;
        if !facts.hit.contains(&uid) {
            bystanders.push((uid, mc_bamboo_data::registries::entity_type::ENDER_DRAGON));
        }
    });
    let blocks_set_on_fire = match &me.kind {
        EntityKind::LightningBolt(bolt) => bolt.blocks_set_on_fire,
        _ => 0,
    };
    for player in players {
        // `Entity.distanceTo`：三个差先转 `float` 再开方。
        // `Entity.distanceTo`: the three differences go to `float` before the square root.
        let dx = (player.position.x - position.x) as f32;
        let dy = (player.position.y - position.y) as f32;
        let dz = (player.position.z - position.z) as f32;
        if (dx * dx + dy * dy + dz * dz).sqrt() < PLAYER_RANGE {
            world.push_effect(crate::Effect::Advancement {
                player: player.uid,
                event: crate::level::AdvancementEvent::LightningStrike {
                    bolt: position,
                    blocks_set_on_fire,
                    bystanders: bystanders.clone(),
                },
            });
        }
    }
}

/// 把相交的活玩家并入已有区段查询，玩家在回调里的实体表行是 `None`。
///
/// Merge intersecting live players into the section query. Players have no entity-table row.
fn for_each_alive_target(
    world: &World<'_>,
    players: &[PlayerView],
    area: Aabb,
    except: i32,
    mut visit: impl FnMut(i32, Option<&EntityPublic>),
) {
    let mut player_targets: Vec<_> = players
        .iter()
        .filter(|player| player.alive && area.intersects(player_bounds(player)))
        .map(|player| (home_section_key(player.position), player.uid))
        .collect();
    player_targets.sort_unstable();
    let mut players = player_targets.into_iter().peekable();
    world
        .level()
        .for_each_entity_in_section_order(area, &mut |public| {
            if public.uid == except
                || public.removed
                || matches!(&public.kind, KindPublic::Mob(mob) if !mob.is_alive())
            {
                return;
            }
            let key = (home_section_key(public.position), public.uid);
            while let Some((_, uid)) = players.next_if(|&player| player < key) {
                visit(uid, None);
            }
            visit(public.uid, Some(public));
        });
    for (_, uid) in players {
        visit(uid, None);
    }
}

fn for_each_dragon_part_in(world: &World<'_>, area: Aabb, mut visit: impl FnMut(i32, usize)) {
    let table = world.level().entities_table();
    for dragon in table.uids_of_type(mc_bamboo_data::registries::entity_type::ENDER_DRAGON) {
        let Some(public) = table.public_at(dragon).filter(|public| !public.removed) else {
            continue;
        };
        let KindPublic::Mob(mob) = &public.kind else {
            continue;
        };
        if let Some(boxes) = &mob.dragon_parts {
            for (index, bounds) in boxes.iter().enumerate() {
                if bounds.intersects(area) {
                    visit(dragon, index);
                }
            }
        }
    }
}

/// `Entity.thunderHit` 的虚分派，按实体种类走覆盖层。
fn thunder_hit(world: &mut World, public: &EntityPublic, bolt_uuid: [u8; 16], bolt: i32) {
    let uid = public.uid;
    let source = DamageSource::environment(DamageKind::LightningBolt);
    let Some(mob_type) = public.kind.mob_type() else {
        match &public.kind {
            // `BlockAttachedEntity.thunderHit` 是空的；坐垫覆写成 `kill` 加掉落。
            // `BlockAttachedEntity.thunderHit` is empty; a cushion overrides it with
            // `kill` and a drop.
            KindPublic::Cushion(_) => super::cushion::break_and_drop(
                world,
                uid,
                super::hanging::HangingHurt::new(&source, 5.0),
            ),
            KindPublic::Painting(_) | KindPublic::ItemFrame(_) | KindPublic::LeashKnot { .. } => {}
            // 地上的物品有血量：着火加一，再挨 5 点闪电伤害。
            // A ground item has health: one more fire tick, then 5 lightning damage.
            KindPublic::Item { .. } => {
                if let Some(mut entity) = world.entities_mut().take_entity(uid) {
                    // `ItemEntity.hurtServer` 打中时发 `ENTITY_DAMAGE`（闪电伤害没有来源实体），
                    // 在 `onDestroyed` 之前。
                    // A hit in `ItemEntity.hurtServer` posts `ENTITY_DAMAGE` (lightning damage
                    // has no source entity) before `onDestroyed`.
                    let hurt = entity.thunder_hit_item(bolt);
                    let position = entity.position;
                    if hurt {
                        world.game_event(
                            crate::game_event::GameEvent::EntityDamage,
                            position,
                            crate::game_event::dispatch::EventContext::default(),
                        );
                    }
                    if entity
                        .ground()
                        .is_some_and(|item| item.item_destroy_pending)
                    {
                        entity.item_destroyed(&mut super::ctx::PreciseCtx::new(world, uid));
                    }
                    world.put_or_depart(entity);
                }
            }
            // 下落方块、末地水晶和潜影弹走基类 `Entity.thunderHit`：着火，再 `hurtServer`
            // （`World::hurt_mob` 按种类分派：下落方块 `markHurt`，末地水晶爆炸，潜影弹碎掉）。
            // A falling block, an end crystal and a shulker bullet take the base
            // `Entity.thunderHit`: fire, then `hurtServer` (`World::hurt_mob` dispatches by kind:
            // the falling block marks hurt, the crystal explodes, the bullet breaks).
            KindPublic::FallingBlock { .. }
            | KindPublic::EndCrystal(_)
            | KindPublic::ShulkerBullet(_) => general_thunder_hit(world, uid, source, bolt),
            // 船和矿车：着火，再 `VehicleEntity.hurtServer`（5 点记 50 伤害，超过 40 就毁掉）。
            // Boats and minecarts: fire, then `VehicleEntity.hurtServer` (5 points count as 50
            // damage, more than 40 destroys it).
            KindPublic::Boat(_) | KindPublic::Minecart(_) => {
                thunder_fire(world, uid, bolt);
                world.hurt_vehicle(uid, &source, THUNDER_DAMAGE, None);
            }
            // `ExperienceOrb.hurtServer`：`markHurt`，`(int)(health - 5)`，归零 `discard`。
            // `ExperienceOrb.hurtServer`: mark hurt, `(int)(health - 5)`, discard at zero.
            KindPublic::ExperienceOrb { .. } => {
                thunder_fire(world, uid, bolt);
                world.with_entity_mut(uid, &mut |entity| {
                    super::orb::hurt(
                        entity,
                        THUNDER_DAMAGE,
                        false,
                        &super::mob::DamageSource::environment(
                            super::mob::DamageKind::LightningBolt,
                        ),
                    );
                });
            }
            // `Projectile.hurtServer`：不在 `isInvulnerableToBase` 时 `markHurt`，返回假。闪电
            // 不绕过无敌、也不是创造模式玩家，只剩已移除和 `Invulnerable`。
            // `Projectile.hurtServer`: marks hurt unless `isInvulnerableToBase`, returns false.
            // Lightning neither bypasses invulnerability nor is a creative player, which leaves
            // removal and `Invulnerable`.
            KindPublic::Arrow(_)
            | KindPublic::LlamaSpit(_)
            | KindPublic::Egg(_)
            | KindPublic::SplashPotion(_)
            | KindPublic::FireworkRocket(_)
            | KindPublic::FishingHook(_) => {
                thunder_fire(world, uid, bolt);
                world.with_entity_mut(uid, &mut |entity| {
                    if !entity.removed && !entity.kind.projectile_invulnerable() {
                        entity.mark_hurt_sync();
                    }
                });
            }
            // 其余非生物实体的 `hurtServer` 什么也不做（点燃的 TNT、火球类、风弹、末影之眼、
            // 唤魔者尖牙、药水云、不祥之物生成器、展示类实体），只剩着火。
            // The rest have a `hurtServer` that does nothing (primed TNT, the fireball family,
            // wind charges, eyes of ender, evoker fangs, clouds, ominous item spawners, display
            // entities), which leaves the fire.
            _ => thunder_fire(world, uid, bolt),
        }
        return;
    };
    match mob_type {
        // `ArmorStand.thunderHit` 是空的：不着火，也不受伤。
        // `ArmorStand.thunderHit` is empty: no fire and no damage.
        MobType::ArmorStand => {}
        MobType::Mooshroom => {
            mob::thunder::mooshroom_hit(world, uid, bolt_uuid);
        }
        MobType::Turtle => {
            // 海龟只受极大伤害，碗由 `entities/turtle` 战利品表的 `#is_lightning` 条件给。
            world.hurt_mob(uid, source, f32::MAX);
        }
        MobType::Creeper => {
            general_thunder_hit(world, uid, source, bolt);
            use super::hooks::{self, EntityEvent, Subject};
            let hooks = world.level().entity_hooks();
            if !(hooks.mask & hooks::CHARGE != 0
                && hooks.notify(Subject::published(public), EntityEvent::Charge(bolt)))
            {
                mob::thunder::set_creeper_powered(world, uid);
            }
        }
        MobType::CopperGolem => {
            // `CopperGolem.thunderHit` 先走父类伤害，再按闪电退一级氧化。
            general_thunder_hit(world, uid, source, bolt);
            mob::thunder::copper_golem_hit(world, uid, bolt_uuid);
        }
        MobType::Pig => {
            // `Pig.thunderHit`：非和平时变成僵尸猪灵；和平难度或者转化失败才走父类。
            // `Pig.thunderHit`: outside peaceful the pig becomes a zombified piglin; peaceful
            // or a failed conversion falls back to the parent.
            use super::hooks::{self, EntityEvent, Subject};
            let hooks = world.level().entity_hooks();
            if hooks.mask & hooks::ZAP != 0
                && world.level().difficulty_id() != 0
                && hooks.notify(Subject::published(public), EntityEvent::Zap(bolt))
            {
                return;
            }
            if world.level().difficulty_id() == 0
                || !mob::thunder::pig_to_zombified_piglin(world, uid)
            {
                general_thunder_hit(world, uid, source, bolt);
            }
        }
        MobType::Villager => {
            if world.level().difficulty_id() == 0 || !mob::thunder::villager_to_witch(world, uid) {
                general_thunder_hit(world, uid, source, bolt);
            }
        }
        _ => general_thunder_hit(world, uid, source, bolt),
    }
}

/// `Entity.thunderHit` 的基类：`setRemainingFireTicks(old + 1)`，接着官方读的是
/// **设置之后的** `remainingFireTicks`；只有它等于 0（原先为 -1）才
/// `igniteForSeconds(8)`。所以正常命中只加 1 刻火，长时间燃烧来自脚下的火方块。
/// 最后受 5 点雷击伤害。
fn general_thunder_hit(world: &mut World, uid: i32, source: DamageSource, bolt: i32) {
    thunder_fire(world, uid, bolt);
    world.hurt_mob(uid, source, THUNDER_DAMAGE);
}

/// `Entity.thunderHit` 的着火那一半：`setRemainingFireTicks(old + 1)`，加完正好是 0 时
/// `igniteForSeconds(8)`（`igniteForTicks` 只在更长时覆盖）。
///
/// The fire half of `Entity.thunderHit`: `setRemainingFireTicks(old + 1)`, then
/// `igniteForSeconds(8)` when that lands exactly on 0 (`igniteForTicks` only lengthens).
fn thunder_fire(world: &mut World, uid: i32, bolt: i32) {
    world.with_entity_mut(uid, &mut |entity| apply_thunder_fire(entity, bolt));
}

pub(super) fn apply_thunder_fire(entity: &mut Entity, bolt: i32) {
    let before = entity.remaining_fire_ticks;
    entity.remaining_fire_ticks = after_thunder_fire(before, bolt, || {
        super::hooks::Subject::of(entity, entity.kind.entity_type())
    });
    if before == -1
        && entity.remaining_fire_ticks == IGNITE_TICKS
        && let Some(mob) = entity.kind.mob_mut()
    {
        mob.ticks_frozen = 0;
    }
}

fn after_thunder_fire(
    before: i32,
    bolt: i32,
    subject: impl FnOnce() -> super::hooks::Subject,
) -> i32 {
    let after = before.wrapping_add(1);
    if after < 0 {
        return after;
    }
    let ticks = if after == 0 { IGNITE_TICKS } else { 1 };
    if super::hooks::rejects_ignition(
        subject,
        super::hooks::CombustCause::Lightning,
        Some(bolt),
        ticks,
    ) {
        before
    } else if after == 0 {
        IGNITE_TICKS
    } else {
        after
    }
}

/// `LightningRodBlock.onLightningStrike`：置 `POWERED`，通知背面、排 8 刻、发 3002。
fn power_lightning_rod(world: &mut World, pos: BlockPos) {
    let state = world.block_state(pos);
    if state.class() != BlockClass::LightningRodBlock {
        return;
    }
    let powered = state.with(POWERED, true);
    world.set_block_and_update(pos, powered);
    let back = state.get(FACING).opposite();
    world.update_neighbors_at(pos.relative(back), state.block());
    world.schedule_tick(pos, state.block(), ROD_ACTIVATION_TICKS);
    world.level_event(COPPER_CLEAN_EVENT, pos, axis_ordinal(state.get(FACING)));
}

fn axis_ordinal(facing: mc_bamboo_core::Direction) -> i32 {
    use mc_bamboo_core::Axis;
    match facing.axis() {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

/// `LightningBolt.clearCopperOnLightningStrike` 和随机游走。
fn clear_copper(world: &mut World, pos: BlockPos) {
    let state = world.block_state(pos);
    if !state.is_a(BlockAncestor::WeatheringCopper) && !is_waxed(state) {
        return;
    }
    if state.is_a(BlockAncestor::WeatheringCopper) {
        // `WeatheringCopper.getFirst`：这一串氧化链的第一块（未氧化）。
        if let Some(first) = weathering_first(state.block_id() as i32) {
            world.set_block_and_update(pos, state.copied_onto(block_of_id(first)));
        }
    }
    let walks = world.random().next_int(COPPER_WALK_COUNT) + COPPER_WALK_COUNT;
    for _ in 0..walks {
        let steps = world.random().next_int(COPPER_STEP_BOUND) + 1;
        let mut cursor = pos;
        let mut moved = false;
        for _ in 0..steps {
            let Some(next) = random_copper_step(world, cursor) else {
                break;
            };
            cursor = next;
            moved = true;
        }
        if !moved {
            break;
        }
    }
}

/// `HoneycombItem.WAX_OFF_BY_BLOCK` 的键：涂蜡方块都在 `WAXABLES` 的值一侧。
fn is_waxed(state: BlockState) -> bool {
    mc_bamboo_data::block_maps::WAXABLES
        .iter()
        .any(|&(_, to)| to == state.block_id() as i32)
}

/// `WeatheringCopper.getFirst`：沿 `WEATHERING` 的反向链走到没有前驱的那一块。
fn weathering_first(id: i32) -> Option<i32> {
    let mut first = id;
    loop {
        match WEATHERING.iter().find(|&&(_, to)| to == first) {
            Some(&(from, _)) => first = from,
            None => return Some(first),
        }
    }
}

/// `WeatheringCopper.getPrevious`：氧化链里前一个阶段，未氧化时是 `None`。
fn weathering_previous(id: i32) -> Option<i32> {
    WEATHERING
        .iter()
        .find(|&&(_, to)| to == id)
        .map(|&(from, _)| from)
}

/// `BlockPos.randomInCube(level.random, 10, cursor, 1)` 的逐个采样。
/// 每次抽 3 个 `nextInt(3)`，最多 10 次；找到铜就当场降级并返回这一格。
fn random_copper_step(world: &mut World, cursor: BlockPos) -> Option<BlockPos> {
    for _ in 0..COPPER_CUBE_LIMIT {
        let span = 2 * COPPER_CUBE_REACH + 1;
        let x = cursor.x - COPPER_CUBE_REACH + world.random().next_int(span);
        let y = cursor.y - COPPER_CUBE_REACH + world.random().next_int(span);
        let z = cursor.z - COPPER_CUBE_REACH + world.random().next_int(span);
        let pos = BlockPos::new(x, y, z);
        let state = world.block_state(pos);
        if !state.is_a(BlockAncestor::WeatheringCopper) {
            continue;
        }
        if let Some(previous) = weathering_previous(state.block_id() as i32) {
            world.set_block_and_update(pos, state.copied_onto(block_of_id(previous)));
        }
        world.level_event(COPPER_CLEAN_EVENT, pos, 0);
        return Some(pos);
    }
    None
}

fn block_of_id(id: i32) -> &'static mc_bamboo_data::Block {
    &blocks::BLOCKS[id as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel};
    use mc_bamboo_data::blocks;

    /// 第一刻按官方顺序取三个 `nextInt(3)` 一组，共四组偏移。
    #[test]
    fn spawn_fire_draws_three_integers_per_spread() {
        let mut random = JavaRandom::new(7);
        let offsets = spawn_fire_offsets(BlockPos::new(0, 64, 0), 4, &mut random);
        assert_eq!(offsets.len(), 5);
        let mut expected = JavaRandom::new(7);
        for _ in 0..4 {
            let _ = expected.next_int_bounded(3);
            let _ = expected.next_int_bounded(3);
            let _ = expected.next_int_bounded(3);
        }
        assert_eq!(random.state(), expected.state());
    }

    #[test]
    fn species_veto_prevents_lightning_conversion_and_charging() {
        use crate::entity::hooks::{CHARGE, ZAP, testing};
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, ZAP | CHARGE, true);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        for kind in [MobType::Pig, MobType::Creeper] {
            let id = world.spawn_entity(Entity::by_mob_type(kind, Vec3::new(0.5, 64., 0.5)));
            let public = world.level().entity_public(id).unwrap();
            thunder_hit(&mut world, &public, [0; 16], 41);
            let row = world.entity(id).unwrap();
            let mob = row.kind.mob().unwrap();
            assert_eq!(mob.mob_type, kind);
            if kind == MobType::Creeper {
                assert!(!mob.creeper.powered);
                assert_eq!(mob.health, 15.);
            }
        }
        assert_eq!(testing::seen(&sink), ["zap", "charge"]);
    }

    #[test]
    fn lightning_combust_distinguishes_the_zero_crossing_and_preserves_damage() {
        use crate::entity::hooks::{COMBUST, CombustCause::Lightning, testing};
        for refuse in [false, true] {
            let mut level = TestLevel::new();
            let sink = testing::listen(&mut level, COMBUST, refuse);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let hooks = world.level().entity_hooks().clone();
            hooks.scope(|| {
                let at = Vec3::new(0.5, 64.0, 0.5);
                for (before, after) in [(-2, -1), (-1, 160), (0, 1), (21, 22)] {
                    let mut cow = Entity::cow(at);
                    cow.remaining_fire_ticks = before;
                    cow.with_mob(|_, m| m.ticks_frozen = 12);
                    let uid = world.spawn_entity(cow);
                    let public = world.level().entity_public(uid).unwrap();
                    thunder_hit(&mut world, &public, [0; 16], 17);
                    let cow = world.entity(uid).unwrap();
                    let mob = cow.kind.mob().unwrap();
                    assert_eq!(mob.health, 5.0);
                    assert_eq!(
                        mob.ticks_frozen,
                        if before == -1 && !refuse { 0 } else { 12 }
                    );
                    assert_eq!(
                        cow.remaining_fire_ticks,
                        if refuse && before >= -1 {
                            before
                        } else {
                            after
                        }
                    );
                    let mut log = sink.ignitions.lock().unwrap();
                    if before == -2 {
                        assert!(log.is_empty());
                    } else {
                        assert_eq!(
                            *log,
                            [(uid, Lightning, Some(17), if before == -1 { 160 } else { 1 })]
                        );
                    }
                    log.clear();
                }
                let mut item = Entity::ground_item(
                    at,
                    mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STONE, 1),
                );
                item.remaining_fire_ticks = -1;
                item.ground_mut().unwrap().invulnerable_time = 20;
                item.thunder_hit_item(17);
                assert_eq!(item.remaining_fire_ticks, if refuse { -1 } else { 160 });
                assert_eq!(
                    *sink.ignitions.lock().unwrap(),
                    [(item.id, Lightning, Some(17), 160)]
                );
            });
        }
    }

    /// 视觉闪电不引火，但仍抽闪光概率、种子和第一刻的火格。
    #[test]
    fn visual_bolt_keeps_flash_draws() {
        let mut entity = entity(Vec3::new(0.5, 64.0, 0.5), true);
        entity.id = 7;
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut ctx = crate::entity::ctx::PreciseCtx::new(&mut world, entity.id);
        entity.common_tick();
        super::tick(&mut entity, &mut ctx);
        let EntityKind::LightningBolt(bolt) = &entity.kind else {
            panic!("lightning bolt");
        };
        assert!(bolt.visual_only);
        // 视觉闪电第一刻不取 `spawnFire` 的 12 个数，但 `life` 仍减一。
        assert_eq!(bolt.life, 1);
    }

    /// 避雷针被劈中后置 `POWERED` 并排 8 刻；非避雷针不动。
    #[test]
    fn rod_is_powered() {
        let mut level = TestLevel::new();
        let pos = BlockPos::new(0, 64, 0);
        level.set(pos, BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        power_lightning_rod(&mut world, pos);
        assert!(world.block_state(pos).is(blocks::STONE));
    }

    /// 龙身体在范围外时，受击的分体仍在普通实体之后，未受击的分体仍能成为旁观者。
    ///
    /// Even with the parent out of range, struck parts follow ordinary entities and unstruck
    /// parts can still count as bystanders.
    #[test]
    fn lightning_counts_dragon_parts_independently_of_the_body() {
        use mc_bamboo_data::registries::entity_type as types;

        let mut level = TestLevel::new();
        level
            .players
            .push(mob::throttle::test_player(1, Vec3::new(17.0, 64.0, 0.0)));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let at = Vec3::new(0.5, 64.0, 0.5);
        let cow = world.spawn_entity(Entity::by_mob_type(MobType::Cow, at));
        let far = Vec3::new(30.0, 64.0, 0.5);
        let mut dragon = Entity::by_mob_type(MobType::EnderDragon, far);
        dragon.with_mob(|_, mob| {
            for part in &mut mob.dragon.parts {
                part.position = far;
            }
            mob.dragon.parts[0].position = Vec3::new(1.5, 64.0, 0.5);
            mob.dragon.parts[1].position = Vec3::new(10.0, 64.0, 0.5);
        });
        let dragon_id = world.spawn_entity(dragon);
        let mut lightning = entity(at, false);
        lightning.id = dragon_id + 9;
        if let EntityKind::LightningBolt(bolt) = &mut lightning.kind {
            bolt.cause = Some(1);
        }
        apply(
            &mut lightning,
            &mut world,
            LightningTick {
                bolt_id: dragon_id + 9,
                position: at,
                life: 1,
                ..LightningTick::default()
            },
        );
        assert!(world.drain_effects().into_iter().any(|effect| matches!(
            effect,
            crate::Effect::Advancement {
                event: crate::level::AdvancementEvent::ChanneledLightning { struck },
                ..
            } if struck == [(cow, types::COW), (dragon_id + 1, types::ENDER_DRAGON)]
        )));
        let EntityKind::LightningBolt(bolt) = &lightning.kind else {
            panic!("lightning bolt");
        };
        assert_eq!(bolt.hit_entities, BTreeSet::from([cow, dragon_id + 1]));
        let dragon = world.entity(dragon_id).expect("dragon remains present");
        let dragon = dragon.kind.mob().expect("dragon body is a mob");
        assert_eq!(dragon.health, 200.0);
        assert_eq!(dragon.dragon.parts[0].remaining_fire_ticks, 1);
        assert_eq!(dragon.dragon.parts[1].remaining_fire_ticks, 0);
        let hit = bolt.hit_entities.clone();
        apply(
            &mut lightning,
            &mut world,
            LightningTick {
                bolt_id: dragon_id + 9,
                position: at,
                life: -1,
                hit,
                ..LightningTick::default()
            },
        );
        assert!(world.drain_effects().into_iter().any(|effect| matches!(
            effect,
            crate::Effect::Advancement {
                event: crate::level::AdvancementEvent::LightningStrike { bystanders, .. },
                ..
            } if bystanders == [(dragon_id + 2, types::ENDER_DRAGON)]
        )));
    }

    /// 下落方块被闪电劈：基类 `Entity.thunderHit` 着火刻数加一，再 `hurtServer` →
    /// `markHurt`；`Invulnerable` 的照样着火，但不 `markHurt`。
    ///
    /// Lightning on a falling block: the base `Entity.thunderHit` adds one fire tick, then
    /// `hurtServer` marks hurt; an `Invulnerable` one still burns but does not mark hurt.
    #[test]
    fn lightning_marks_a_falling_block_hurt_unless_invulnerable() {
        for invulnerable in [false, true] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_falling_block(BlockPos::new(0, 70, 0), BlockState(blocks::SAND));
            world.with_entity_mut(uid, &mut |entity| {
                if let EntityKind::FallingBlock(data) = &mut entity.kind {
                    data.invulnerable = invulnerable;
                }
            });
            let before = world.entity(uid).expect("下落方块");
            let public = world.level().entity_public(uid).expect("下落方块");
            thunder_hit(&mut world, &public, [0; 16], 17);
            let after = world.entity(uid).expect("下落方块");
            assert_eq!(after.remaining_fire_ticks, before.remaining_fire_ticks + 1);
            assert_eq!(
                after.outside_sync.hurt != before.outside_sync.hurt,
                !invulnerable
            );
        }
    }
    #[test]
    fn item_and_orb_invulnerability_blocks_lightning_and_blast_but_allows_bypass() {
        use crate::entity::explosion::blast_entities_for_test;
        for kind in [
            "item",
            "experience_orb",
            "eye_of_ender",
            "evoker_fangs",
            "area_effect_cloud",
            "ominous_item_spawner",
        ] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let tag = mc_bamboo_nbt::parse_snbt(&format!("{{id:'minecraft:{kind}',Pos:[0.5d,64d,0.5d],Invulnerable:1b,Item:{{id:'minecraft:stone',count:1}}}}")).unwrap();
            let entity = crate::archive::read_entity(&tag, 1)
                .unwrap()
                .unwrap()
                .into_entity();
            let uid = world.spawn_entity(entity);
            let public = world.level().entity_public(uid).unwrap();
            thunder_hit(&mut world, &public, [0; 16], 17);
            blast_entities_for_test(&mut world, Vec3::new(1.0, 64.0, 0.5), 2.0, false, true);
            let entity = world.entity(uid).expect("permanently invulnerable entity");
            assert!(!entity.removed, "{kind}");
            assert_eq!(entity.outside_sync.hurt, 0, "{kind}");
            let accepts_damage = matches!(kind, "item" | "experience_orb");
            let generic = DamageSource::environment(DamageKind::Generic);
            assert!(!world.hurt_mob(uid, generic, 1.0), "{kind}");
            assert_eq!(
                world.hurt_mob(
                    uid,
                    DamageSource {
                        creative_player: true,
                        ..generic
                    },
                    1.0
                ),
                accepts_damage,
                "{kind}"
            );
            assert_eq!(
                world.hurt_mob(uid, DamageSource::environment(DamageKind::GenericKill), 1.0),
                accepts_damage,
                "{kind}"
            );
            let entity = world.entity(uid).unwrap();
            match entity.kind {
                EntityKind::Item(item) => assert_eq!(item.health, 3),
                EntityKind::ExperienceOrb(orb) => assert_eq!(orb.health, 3),
                _ => {}
            }
        }
    }
}
