//! 战斗效果对拍：穿专项保护甲的僵尸挨四类伤害、狐狸吃紫颂果、四个试炼效果、
//! 带盘旋的 TNT 硫磺方块怪引信归零。
//!
//! 官方一侧在假世界里直接 `hurtServer` 和逐刻 `tick`；这里按同样的方块、种子和伤害表重放，
//! 逐刻比每只场景生物的位置、速度、朝向、随机源、血量、受伤 / 死亡计时，新生成的实体、
//! 蜘蛛网、等级事件和世界随机源；有爆炸的场景再比场景外旁观玩家收到的爆炸包字节。
//!
//! Combat-effect parity: zombies in specialised protection armour taking four kinds of
//! damage, a fox eating chorus fruit, the four trial effects, and a wind-charged TNT sulfur
//! cube running out its fuse. The official side calls `hurtServer` and ticks in the fake
//! level; this replays the same blocks, seeds and hurt table and compares, per tick, each
//! scene mob's motion, random, health and hurt / death timers, spawned entities, cobwebs,
//! level events and the level random, plus, in scenes with explosions, the explode packet
//! bytes a watcher outside the scene receives.

use mc_bamboo_blocks::entity::{
    EntityPublic,
    mob::{DamageKind, DamageSource, MobType, effects::EffectInstance, fox, sulfur_cube},
};
use mc_bamboo_data::{
    blocks, items,
    registries::{data_component_type as kinds, mob_effect},
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    packet::play::EquipmentSlot,
};

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CombatCase {
    name: String,
    first_id: i32,
    seed: i64,
    countdown: i32,
    blocks: Vec<[i32; 4]>,
    hurts: Vec<CombatHurt>,
    frames: Vec<CombatFrame>,
}

#[derive(Debug, Deserialize)]
struct CombatHurt {
    tick: usize,
    kind: String,
    /// 伤害量的 float 原始位。 / The raw float bits of the amount.
    amount: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CombatFrame {
    mobs: Vec<MobFrame>,
    /// 这一刻新生成的实体：类型、位置三项、速度三项、朝向、随机源。
    ///
    /// Entities spawned this tick: type, position, velocity, facing, random.
    spawned: Vec<[i64; 9]>,
    webs: Vec<[i32; 3]>,
    level_seed: i64,
    level_events: Vec<[i32; 5]>,
    /// 旁观玩家这一刻收到的爆炸包（base64），只有爆炸场景有。
    /// The watcher's explode packets this tick (base64); explosion scenes only.
    #[serde(default)]
    explodes: Option<Vec<String>>,
}

/// 场景外 30 格的旁观玩家。 / The watcher 30 blocks outside the scene.
const WATCHER: i32 = 900;

#[derive(Debug, Deserialize)]
struct MobFrame {
    gone: bool,
    #[serde(flatten)]
    state: Option<MobState>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct MobState {
    motion: [i64; 8],
    seed: i64,
    /// 血量位、`hurtTime`、`deathTime`。 / Health bits, `hurtTime`, `deathTime`.
    state: [i32; 3],
}

impl CombatCase {
    fn sulfur(&self) -> bool {
        self.name == "combat_sulfur_cube"
    }

    /// 有爆炸、带旁观玩家的场景。 / Scenes with explosions and a watcher.
    fn watched(&self) -> bool {
        self.sulfur() || self.name == "combat_wind_charged"
    }

    fn level(&self) -> MobLevel {
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        rules.mob_drops = false;
        rules.block_drops = !self.sulfur();
        MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules,
            facts: ZombieFacts {
                difficulty: 2,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id + 16),
            players: Vec::new(),
            game: self.watched().then(|| {
                mc_bamboo_game::ReplayPlayers::new(
                    2,
                    &[mc_bamboo_game::ReplayPlayerSetup {
                        id: WATCHER,
                        uuid: (1 << 64) | 99,
                        name: "ExplodeWatcher".to_owned(),
                        position: Vec3::new(0.5, 61.0, 30.5),
                        health: 20.0,
                        seed: mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED,
                        creative: false,
                    }],
                )
            }),
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
        }
    }

    fn zombie_enchantment(&self) -> Option<&str> {
        self.name.strip_prefix("combat_zombie_")
    }

    /// 试炼场景挂在第一只牛身上的效果。 / The effect the trial scenes give the first cow.
    fn effect(&self) -> Option<i32> {
        match self.name.as_str() {
            "combat_weaving" => Some(mob_effect::WEAVING),
            "combat_wind_charged" => Some(mob_effect::WIND_CHARGED),
            "combat_oozing" => Some(mob_effect::OOZING),
            "combat_infested" => Some(mob_effect::INFESTED),
            "combat_sulfur_cube" => Some(mob_effect::WIND_CHARGED),
            _ => None,
        }
    }

    /// 和官方一侧同样的场景生物：随机源、朝向、UUID 直接设成场景给的值。
    ///
    /// The same scene mobs as the official side, with the scene's random, facing and UUID.
    fn spawn(&self, level: &mut MobLevel, break_test: Option<&str>) -> Vec<i32> {
        let fox_scene = self.name == "combat_chorus_fox";
        let mut kinds = vec![if self.zombie_enchantment().is_some() {
            MobType::Zombie
        } else if fox_scene {
            MobType::Fox
        } else if self.sulfur() {
            MobType::SulfurCube
        } else {
            MobType::Cow
        }];
        let mut starts = vec![Vec3::new(0.5, 61.0, 0.5)];
        if self.name == "combat_wind_charged" {
            kinds.push(MobType::Cow);
            starts.push(Vec3::new(2.5, 61.0, 0.5));
        }
        let mut ids = Vec::new();
        for (index, (&kind, &start)) in kinds.iter().zip(&starts).enumerate() {
            let mut entity = Entity::by_mob_type(kind, start);
            entity.id = self.first_id + index as i32;
            entity.random = JavaRandom::new(self.seed + index as i64);
            entity.y_rot = 0.0;
            let mut uuid = [0_u8; 16];
            uuid[..8].copy_from_slice(&1_u64.to_be_bytes());
            uuid[8..].copy_from_slice(&(2 + index as u64).to_be_bytes());
            entity.set_uuid(uuid);
            entity.with_mob(|_, mob| {
                mob.y_head_rot = 0.0;
                mob.y_body_rot = 0.0;
                mob.no_ai = kind != MobType::Fox;
            });
            if index == 0 {
                self.dress(&mut entity, break_test);
            }
            ids.push(entity.id);
            assert!(level.entities.admit_row(entity.split()));
        }
        let _ = level.entities.take_spawn_snapshots();
        ids
    }

    /// 第一只生物的装备、嘴里的东西和效果。 / The first mob's gear, mouth item and effect.
    fn dress(&self, entity: &mut Entity, break_test: Option<&str>) {
        if let Some(name) = self.zombie_enchantment() {
            // 改坏确认：只剩保护，专项附魔不算。 / Break check: only protection counts.
            let special = (break_test != Some("combat_protection"))
                .then(|| enchantment_id(&format!("minecraft:{name}")));
            let protection = enchantment_id("minecraft:protection");
            let pieces = [
                (EquipmentSlot::Feet, items::IRON_BOOTS, 4),
                (EquipmentSlot::Legs, items::IRON_LEGGINGS, 0),
                (EquipmentSlot::Chest, items::IRON_CHESTPLATE, 2),
                (EquipmentSlot::Head, items::IRON_HELMET, 1),
            ];
            entity.with_mob(|_, mob| {
                for (slot, item, level) in pieces {
                    let mut levels = Vec::new();
                    if level > 0
                        && let Some(special) = special
                    {
                        levels.push((special, level));
                    }
                    if slot == EquipmentSlot::Legs {
                        levels.push((protection, 3));
                    }
                    mob.equipment.set(slot, enchanted(item, levels));
                }
            });
        }
        if self.name == "combat_chorus_fox" {
            let countdown = self.countdown;
            // 改坏确认：嘴里换成甜浆果，吃了也不传送。
            // Break check: sweet berries in the mouth, eaten without a teleport.
            let food = if break_test == Some("combat_chorus") {
                items::SWEET_BERRIES
            } else {
                items::CHORUS_FRUIT
            };
            entity.with_mob(|_, mob| {
                mob.equipment
                    .set(EquipmentSlot::MainHand, ItemStack::new(food, 1));
                mob.fox.ticks_since_eaten = 600;
                fox::set_sleep_countdown(mob, countdown);
            });
        }
        if self.sulfur() {
            // 和 `sulfur_cube` 对拍同样的夹具：大小 2、移动朝向钉 0、重力 0.08（假世界里没有
            // 原型的属性修饰），再装 TNT、引信 10。
            // The `sulfur_cube` oracle's fixture: size 2, move yaw pinned to 0, gravity 0.08
            // (no archetype modifiers in the fake level), then TNT and a 10-tick fuse.
            entity.with_mob(|me, mob| {
                mob.cube.move_y_rot = 0.0;
                mob.attributes
                    .set_base_for_oracle(mc_bamboo_data::registries::attribute::GRAVITY, 0.08);
                sulfur_cube::set_size(me, mob, 2, true);
                // 官方夹具是 `setItemSlot`，不是 `equipItem`。 / Vanilla's fixture uses `setItemSlot`.
                sulfur_cube::collect_equipment_changes(mob, ItemStack::new(items::TNT, 1));
                mob.sulfur_cube.fuse = 10;
            });
        }
        // 改坏确认：不挂试炼效果。 / Break check: no trial effect.
        if let Some(effect) = self.effect()
            && break_test != Some("combat_effects")
        {
            entity.with_mob(|_, mob| {
                let _ = mob.effects.add(EffectInstance::new(effect, 100_000));
            });
        }
    }
}

/// `minecraft:enchantment` 注册表里这个附魔的 ID。
fn enchantment_id(name: &str) -> i32 {
    mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .and_then(|registry| registry.entries.iter().position(|entry| *entry == name))
        .expect("scene enchantment exists") as i32
}

/// 带 `enchantments` 补丁的物品，顺序照官方 `enchant` 的先后。
fn enchanted(item: i32, levels: Vec<(i32, i32)>) -> ItemStack {
    let mut stack = ItemStack::new(item, 1);
    if !levels.is_empty() {
        let mut patch = ComponentPatch::from_opaque(&stack).unwrap_or_default();
        patch.put(
            kinds::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(levels)),
        );
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
    }
    stack
}

fn mob_state(entity: &Entity) -> MobState {
    let mob = entity.kind.mob().expect("a scene mob");
    let (p, v) = (entity.position, entity.delta);
    MobState {
        motion: [
            p.x.to_bits() as i64,
            p.y.to_bits() as i64,
            p.z.to_bits() as i64,
            v.x.to_bits() as i64,
            v.y.to_bits() as i64,
            v.z.to_bits() as i64,
            i64::from(entity.y_rot.to_bits() as i32),
            i64::from(mob.x_rot.to_bits() as i32),
        ],
        seed: entity.random.state(),
        state: [mob.health.to_bits() as i32, mob.hurt_time, mob.death_time],
    }
}

fn spawned_row(level: &MobLevel, public: &EntityPublic) -> [i64; 9] {
    let seed = level
        .entities
        .get(public.uid)
        .map_or(0, |entity| entity.random.state());
    let (p, v) = (public.position, public.delta);
    [
        i64::from(public.kind.entity_type()),
        p.x.to_bits() as i64,
        p.y.to_bits() as i64,
        p.z.to_bits() as i64,
        v.x.to_bits() as i64,
        v.y.to_bits() as i64,
        v.z.to_bits() as i64,
        i64::from(public.yaw.to_bits() as i32),
        seed,
    ]
}

impl Report {
    pub(super) fn replay_combat(&mut self, case: &CombatCase) {
        let before = self.mismatches.len();
        self.replay_combat_inner(case);
        // 改坏确认时报错行冠上改坏名，自检按它认。
        // Under a break check, prefix the mismatch lines with its name for the self-test.
        if let Some(name) = self.break_test.clone()
            && self.mismatches.len() > before
        {
            for message in &mut self.mismatches[before..] {
                *message = format!("{name}: {message}");
            }
        }
    }

    fn replay_combat_inner(&mut self, case: &CombatCase) {
        self.cases += 1;
        let break_test = self.break_test.clone();
        let mut level = case.level();
        // 改坏确认：硫磺方块怪的掉落按衰减算（旧的 `MOB` 爆炸那样），合并后的掉落堆数变了，
        // `popResource` 取世界随机源的次数跟着变。
        // Break check: decay the sulfur cube's drops as the old `MOB` blast did; the merged
        // stack count, and so the `popResource` level-random draws, change.
        if break_test.as_deref() == Some("sulfur_cube_decay") {
            level.rules.tnt_explosion_drop_decay = true;
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let ids = case.spawn(&mut level, break_test.as_deref());
        let mut spawned_total = 0;
        let mut explodes = 0;
        for (tick, expected) in case.frames.iter().enumerate() {
            let mut level_events = Vec::new();
            let mut blasts = Vec::new();
            if tick != 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                // 伤害在实体循环之后，和官方一侧一样。 / Hurts after the entity loop, as officially.
                for hurt in case.hurts.iter().filter(|hurt| hurt.tick == tick) {
                    if world.entity(ids[0]).is_none() {
                        continue;
                    }
                    let kind = hurt
                        .kind
                        .strip_prefix("minecraft:")
                        .and_then(DamageKind::by_name)
                        .expect("a known damage type");
                    world.hurt_mob(
                        ids[0],
                        DamageSource::environment(kind),
                        f32::from_bits(hurt.amount as u32),
                    );
                }
                for effect in world.drain_effects() {
                    match effect {
                        mc_bamboo_blocks::Effect::LevelEvent {
                            event, pos, data, ..
                        } => level_events.push([event, pos.x, pos.y, pos.z, data]),
                        mc_bamboo_blocks::Effect::Explode { .. } => blasts.push(effect),
                        _ => {}
                    }
                }
            }
            if let Some(game) = level.game.as_mut() {
                for blast in &blasts {
                    send_explode_effect(game, blast, break_test.as_deref());
                }
                if let Some(expected) = &expected.explodes {
                    let ours = take_explode_packets(game, WATCHER);
                    explodes += expected.len();
                    compare_packet_list(
                        &mut self.mismatches,
                        &self.show,
                        &case.name,
                        tick,
                        &ours,
                        expected,
                    );
                }
            }
            let _ = level.entities.take_mob_events();
            let spawned: Vec<[i64; 9]> = level
                .entities
                .take_spawn_snapshots()
                .iter()
                .map(|public| spawned_row(&level, public))
                .collect();
            spawned_total += spawned.len();
            let mut webs = Vec::new();
            {
                let world = World::new(&mut level, &mut ticks);
                for x in -2..=2 {
                    for y in 59..=63 {
                        for z in -2..=2 {
                            if world.block_state(BlockPos::new(x, y, z)).0 == blocks::COBWEB {
                                webs.push([x, y, z]);
                            }
                        }
                    }
                }
            }
            let label = format!("{} tick {tick}", case.name);
            for (index, (&id, frame)) in ids.iter().zip(&expected.mobs).enumerate() {
                let ours = level.entities.get(id).map(|entity| mob_state(&entity));
                if ours.is_none() != frame.gone || ours != frame.state {
                    self.mismatch(format!(
                        "{label} mob {index}: official {:?}, bamboo {ours:?}",
                        frame.state
                    ));
                }
            }
            if spawned != expected.spawned {
                self.mismatch(format!(
                    "{label} spawned: official {:?}, bamboo {spawned:?}",
                    expected.spawned
                ));
            }
            if webs != expected.webs {
                self.mismatch(format!(
                    "{label} cobwebs: official {:?}, bamboo {webs:?}",
                    expected.webs
                ));
            }
            if level_events != expected.level_events {
                self.mismatch(format!(
                    "{label} level events: official {:?}, bamboo {level_events:?}",
                    expected.level_events
                ));
            }
            let level_seed = level.random.source().seed();
            if level_seed != expected.level_seed {
                self.mismatch(format!(
                    "{label} level random: official {}, bamboo {level_seed}",
                    expected.level_seed
                ));
            }
            self.steps += 1;
            if self.mismatches.len() >= self.show {
                return;
            }
        }
        // 有旁观玩家的场景，官方一侧必须真的炸过。 / Watched scenes must really explode.
        if case.watched() && explodes == 0 {
            self.mismatch(format!(
                "{}: the official side sent no explode packet",
                case.name
            ));
        }
        println!(
            "{}: {} ticks, {spawned_total} spawned, {explodes} explode packets",
            case.name,
            case.frames.len()
        );
    }
}
