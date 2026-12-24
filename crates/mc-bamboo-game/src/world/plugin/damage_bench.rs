//! 按组比较实体裁决的固定工作量。 / Fixed workloads for ordered entity decisions.
use super::super::{
    PlayRequest, WorldConfig,
    entity_phase_bench::{process_counters, quantile_ms},
    tests::{Client, Harness},
};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{
    Entity,
    mob::{DamageKind, MobType},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    merchant::{ItemCost, MerchantOffer},
    packet::play::{EquipmentSlot, GameMode},
};
use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};

static GROUP: AtomicU64 = AtomicU64::new(2);
static EVENTS: [AtomicU64; KINDS.len()] = [const { AtomicU64::new(0) }; KINDS.len()];
const KINDS: [u16; 32] = [
    abi::ENTITY_POTION_EFFECT,
    abi::ENTITY_KNOCKBACK,
    abi::ENTITY_DROP_ITEM,
    abi::ENTITY_RESURRECT,
    abi::PROJECTILE_HIT,
    abi::EXPLOSION_PRIME,
    abi::ENTITY_COMBUST,
    abi::ENTITY_SPAWN,
    abi::ENTITY_REMOVE,
    abi::EXP_BOTTLE,
    abi::FIREWORK_EXPLODE,
    abi::SLIME_SPLIT,
    abi::ENTITY_BREED,
    abi::ENTITY_UNLEASH,
    abi::ENTITY_TOGGLE_SWIM,
    abi::ENTITY_TAME,
    abi::ENTITY_TOGGLE_GLIDE,
    abi::PIGLIN_BARTER,
    abi::VILLAGER_CAREER_CHANGE,
    abi::VILLAGER_ACQUIRE_TRADE,
    abi::VILLAGER_REPLENISH_TRADE,
    abi::ENTITY_PICKUP_ITEM,
    abi::ITEM_DESPAWN,
    abi::ITEM_MERGE,
    abi::PLAYER_FISH,
    abi::POTION_SPLASH,
    abi::LINGERING_POTION_SPLASH,
    abi::AREA_EFFECT_CLOUD_APPLY,
    abi::TARGET_CHANGE,
    abi::ENTITY_TELEPORT,
    abi::ENTITY_DROPS,
    abi::ENTITY_DAMAGED,
];
static STATS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
struct Listen;
impl Plugin for Listen {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        let group = match GROUP.load(Relaxed) {
            4 => 0..4,
            5 => 4..7,
            6 => 7..9,
            7 => 9..12,
            8 => 12..17,
            9 => 17..21,
            10 => 21..24,
            11 => 24..28,
            12 => 28..30,
            13 => 30..32,
            _ => 0..0,
        };
        if !group.is_empty() {
            for index in group {
                reg.event(KINDS[index], abi::NORMAL, false, index as u64 + 1)?;
            }
            return Ok(Self);
        }
        for k in [abi::ENTITY_HURT, abi::ENTITY_DEATH] {
            reg.event(k, abi::NORMAL, false, 0)?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, e: &mut Event<'_>, index: u64) -> Result<(), Status> {
        if index != 0 {
            EVENTS[index as usize - 1].fetch_add(1, Relaxed);
            return Ok(());
        }
        let (which, id) = match e.data {
            EventData::EntityHurt(s) => (0, s.damage_type),
            EventData::EntityDeath(s) => (1, s.damage_type),
            _ => unreachable!(),
        };
        STATS[which].fetch_add(1, Relaxed);
        if which == 0 {
            let src = [
                DamageKind::Fall,
                DamageKind::Arrow,
                DamageKind::PlayerAttack,
                DamageKind::Explosion,
                DamageKind::PlayerExplosion,
            ];
            let i = src
                .iter()
                .position(|s| mc_bamboo_data::damage_type_id(&s.name()) == Some(id))
                .unwrap_or(5);
            STATS[2 + i].fetch_add(1, Relaxed);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listen, static_when = test);

fn still(kind: MobType, at: Vec3) -> Entity {
    let mut e = Entity::by_mob_type(kind, at);
    e.with_mob(|_, m| {
        m.no_ai = true;
        m.persistence_required = true;
    });
    e
}

fn setup(h: &mut Harness, client: &Client) {
    let p = h.player(client).position();
    for dx in 3..=21 {
        for dz in -22..=-6 {
            h.set_block(
                BlockPos::containing(p.add(Vec3::new(f64::from(dx), -1., f64::from(dz)))),
                blocks::OBSIDIAN,
            );
        }
    }
    let r = h.player_region(client);
    for i in 0..8 {
        let at = p.add(Vec3::new(12., 0., f64::from(2 * i) - 4.));
        let mut target = still(MobType::IronGolem, at.add(Vec3::new(6., 0., 0.)));
        target.with_mob(|_, m| m.health = 1000.);
        let target = r.entities.spawn(target);
        let mut e = Entity::by_mob_type(MobType::Skeleton, at);
        e.on_ground = true;
        e.with_mob(|_, m| {
            m.target = Some(target);
            m.persistence_required = true;
            m.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(items::BOW, 1));
        });
        r.entities.spawn(e);
    }
}

pub(super) fn harvest(at: Vec3) -> [Entity; 3] {
    use mc_bamboo_blocks::entity::{
        EntityKind,
        firework_rocket::FireworkShot,
        thrown_egg::{EggShot, ThrowableKind},
    };
    let down = Vec3::new(0., -1., 0.);
    let mut bottle = Entity::thrown_egg(&EggShot {
        position: at.add(Vec3::new(0., 0.25, 0.)),
        direction: down,
        power: 1.,
        uncertainty: 0.,
        projectile: ThrowableKind::ExperienceBottle,
        source_movement: None,
        owner: None,
        owner_uuid: None,
        item: ItemStack::new(items::EXPERIENCE_BOTTLE, 1),
    });
    bottle.delta = down;
    let mut rocket = Entity::firework_rocket(&FireworkShot {
        position: at.add(Vec3::new(3., 5., 0.)),
        owner: None,
        owner_uuid: None,
        item: ItemStack::new(items::FIREWORK_ROCKET, 1),
        shot_at_angle: false,
        attached_to_target: None,
        shoot: None,
    });
    if let EntityKind::FireworkRocket(f) = &mut rocket.kind {
        f.life = f.lifetime;
    }
    let mut slime = still(MobType::Slime, at.add(Vec3::new(6., 0., 0.)));
    slime.with_mob(|_, m| {
        m.cube.size = 4;
        m.health = 0.;
        m.dead = true;
        m.death_time = 19;
    });
    [bottle, rocket, slime]
}

// 静止在地上的一堆物品。 / A ground stack at rest.
pub(super) fn litter(at: Vec3, item: i32, count: i32, age: i32, tick: i32) -> Entity {
    let mut e = Entity::ground_item_with_delta(at, ItemStack::new(item, count), Vec3::default());
    e.tick_count = tick;
    let ground = e.ground_mut().unwrap();
    ground.age = age;
    ground.pickup_delay = 0;
    e
}

// 会捡东西、站着不动的僵尸。 / A stationary zombie that picks up loot.
pub(super) fn scavenger(at: Vec3, held: Option<i32>) -> Entity {
    let mut e = still(MobType::Zombie, at);
    e.with_mob(|_, m| {
        m.can_pick_up_loot = true;
        if let Some(item) = held {
            m.equipment
                .set(EquipmentSlot::MainHand, ItemStack::new(item, 1));
        }
    });
    e
}

// 一片挨得很近、彼此不能合并的单件物品，再加四只守着木剑的持剑僵尸。
// A dense field of single items that cannot merge, plus four armed zombies standing on wooden swords.
fn litter_field(h: &mut Harness, client: &Client) {
    let p = h.player(client).position();
    let r = h.player_region(client);
    let at = p.add(Vec3::new(6., 0., 26.));
    for j in 0..256 {
        let item = if (j % 16 + j / 16) % 2 == 0 {
            items::COBBLESTONE
        } else {
            items::GRAVEL
        };
        let spot = at.add(Vec3::new(
            0.5 * f64::from(j % 16),
            0.,
            20. + 0.5 * f64::from(j / 16),
        ));
        r.entities.spawn(litter(spot, item, 1, 0, j % 40));
    }
    for i in 0..4 {
        let spot = at.add(Vec3::new(12. + 3. * f64::from(i), 0., 20.));
        r.entities
            .spawn(litter(spot, items::WOODEN_SWORD, 1, -32768, 1));
        r.entities.spawn(scavenger(spot, Some(items::IRON_SWORD)));
    }
}

// 浮在一格水里的浮漂，三个计时决定这一刻走到哪一步。
// A bobber floating in one water block; the three timers pick this tick's step.
pub(super) fn bobber(
    owner: (i32, [u8; 16]),
    water: BlockPos,
    lured: i32,
    hooked: i32,
    nibble: i32,
) -> Entity {
    use mc_bamboo_blocks::entity::{
        EntityKind,
        fishing_hook::{FishHookState, FishingHookCast},
    };
    let at = Vec3::new(
        f64::from(water.x) + 0.5,
        f64::from(water.y) + 0.5,
        f64::from(water.z) + 0.5,
    );
    let mut e = Entity::fishing_hook(&FishingHookCast {
        owner: owner.0,
        owner_uuid: owner.1,
        owner_position: at,
        owner_eye_y: at.y,
        owner_yaw: 0.,
        owner_pitch: 0.,
        luck: 0,
        lure_speed: 0,
    });
    e.position = at;
    let EntityKind::FishingHook(hook) = &mut e.kind else {
        unreachable!()
    };
    hook.state = FishHookState::Bobbing;
    hook.time_until_lured = lured;
    hook.time_until_hooked = hooked;
    hook.nibble = nibble;
    hook.biting = nibble > 0;
    e
}

// `PotionContents.createItemStack`。
pub(super) fn potion(item: i32, id: i32) -> ItemStack {
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    let mut patch = ComponentPatch::new();
    patch.put(
        mc_bamboo_data::registries::data_component_type::POTION_CONTENTS,
        PatchEntry::Set(ComponentValue::PotionContents {
            potion: Some(id),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        }),
    );
    let mut stack = ItemStack::new(item, 1);
    (stack.added, stack.removed) = patch.to_opaque();
    stack
}

// 即将落地的药水瓶。 / A thrown potion about to land.
pub(super) fn thrown(at: Vec3, item: ItemStack) -> Entity {
    let down = Vec3::new(0., -1., 0.);
    let mut e =
        Entity::thrown_splash_potion(&mc_bamboo_blocks::entity::splash_potion::SplashShot {
            position: at,
            direction: down,
            power: 1.,
            uncertainty: 0.,
            source_movement: None,
            owner: None,
            owner_uuid: None,
            item,
        });
    e.delta = down;
    e
}

// 一池浮漂和一群站着不动的牛，主人拿着钓竿。
// A pool of bobbers and a herd of still cows; the owner holds a rod.
fn brew_field(h: &mut Harness, client: &Client) {
    let p = h.player(client).position();
    let owner = {
        let player = h.player(client);
        (player.id.0, *player.uuid.as_bytes())
    };
    let ground = BlockPos::containing(p).below();
    for i in 0..48 {
        h.set_block(ground.offset(-14 + i % 8, 0, 14 + i / 8), blocks::WATER);
    }
    let r = h.player_region(client);
    let player = r.players.get_mut(&client.id).unwrap();
    let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
    player.inventory.slots[slot] = ItemStack::new(items::FISHING_ROD, 1);
    for i in 0..48 {
        let water = ground.offset(-14 + i % 8, 0, 14 + i / 8);
        r.entities.spawn(bobber(owner, water, 1 + i * 7 % 60, 0, 0));
    }
    for j in 0..8 {
        let at = p.add(Vec3::new(
            -14. + 2. * f64::from(j % 4),
            0.,
            24. + 2. * f64::from(j / 4),
        ));
        r.entities.spawn(still(MobType::Cow, at));
    }
}

// 主人不在身边的驯服狼。 / A tamed wolf away from its owner.
pub(super) fn stray(owner: [u8; 16], at: Vec3) -> Entity {
    let mut e = Entity::by_mob_type(MobType::Wolf, at);
    e.with_mob(|_, m| {
        mc_bamboo_blocks::entity::mob::tame::tame(m, owner);
        m.persistence_required = true;
    });
    e
}

pub(super) fn barterer(at: Vec3) -> Entity {
    let mut e = Entity::by_mob_type(MobType::Piglin, at);
    e.with_mob(|_, m| {
        m.persistence_required = true;
        m.piglin.immune_to_zombification = true;
        m.equipment
            .set(EquipmentSlot::OffHand, ItemStack::new(items::GOLD_INGOT, 1));
    });
    e
}

fn librarian(at: Vec3) -> Entity {
    let mut e = Entity::by_mob_type(MobType::Villager, at);
    e.with_mob(|_, m| {
        m.persistence_required = true;
        m.villager.set_profession(
            mc_bamboo_data::villager::profession_id("minecraft:librarian").unwrap(),
        );
    });
    e
}

// 没有工作站的一级图书管理员，下一刻就会失业。
// A novice librarian without a workstation loses the job on its next tick.
pub(super) fn apprentice(at: Vec3) -> Entity {
    librarian(at)
}

pub(super) fn offer(uses: i32) -> MerchantOffer {
    MerchantOffer {
        base_cost_a: ItemCost::new(items::EMERALD, 1),
        cost_b: None,
        result: ItemStack::new(items::APPLE, 1),
        uses,
        max_uses: 12,
        reward_exp: true,
        special_price_diff: 0,
        demand: 0,
        price_multiplier: 0.0,
        xp: 1,
    }
}

// 四面围住的隔间，南侧脚边是一座已被占用的讲台。
// A walled cell whose south side holds a claimed lectern.
pub(super) fn stall(r: &mut crate::region::Region, cell: BlockPos) {
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for dy in 0..2 {
            r.chunks.set_block(cell.offset(dx, dy, dz), blocks::STONE);
        }
    }
    let site = cell.offset(0, 0, 1);
    r.chunks.set_block(site, blocks::LECTERN);
    r.poi
        .add(site, mc_bamboo_data::poi::poi_type_id("librarian").unwrap());
    assert!(r.poi.take(|_| true, |_, p| p == site, site, 1).is_some());
}

pub(super) fn clerk(cell: BlockPos, offers: Option<Vec<MerchantOffer>>) -> Entity {
    use mc_bamboo_blocks::entity::mob::brain::memory::{MemoryType, MemoryValue};
    let mut e = librarian(Vec3::new(
        f64::from(cell.x) + 0.5,
        f64::from(cell.y),
        f64::from(cell.z) + 0.5,
    ));
    e.with_mob(|_, m| {
        m.villager.xp = 1;
        m.villager.offers = offers;
        m.brain.as_mut().unwrap().memories.set(
            MemoryType::JobSite,
            MemoryValue::GlobalPos(mc_bamboo_protocol::components::value::GlobalPos {
                dimension: mc_bamboo_core::DimId::Overworld.key().into(),
                pos: cell.offset(0, 0, 1),
            }),
        );
    });
    e
}

// 村民的工作时段。 / Villager work hours.
pub(super) fn work_hours(h: &mut Harness) {
    h.world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .unwrap()
        .set_total_ticks(3000);
    h.world.publish_global();
}

fn wave(h: &mut Harness, client: &Client, t: usize, scene: &str) {
    let r = h.player_region(client);
    let p = r.players[&client.id].position();
    if scene == "harvest" && t.is_multiple_of(5) {
        for e in harvest(p.add(Vec3::new(15., 0., -8.))) {
            r.entities.spawn(e);
        }
    }
    if scene == "pets" && t.is_multiple_of(5) {
        use mc_bamboo_blocks::entity::mob::leash::{self, LeashDelayed};
        // 牵引者不在表里的牛、仍标着游泳的溺尸和一对即将生育的牛。
        // A cow tied to a missing holder, a drowned still flagged as swimming and a pair about to breed.
        let at = p.add(Vec3::new(15., 0., -8.));
        let mut tied = Entity::cow(at);
        tied.with_mob(|_, m| {
            m.persistence_required = true;
            leash::set_leashed_to(m, i32::MAX, LeashDelayed::Entity([7; 16]));
        });
        r.entities.spawn(tied);
        let mut swimmer = still(MobType::Drowned, at.add(Vec3::new(2., 0., 0.)));
        swimmer.with_mob(|_, m| m.swimming = true);
        r.entities.spawn(swimmer);
        let father = r.entities.spawn(Entity::cow(at.add(Vec3::new(4., 0., 0.))));
        let mother = r.entities.spawn(Entity::cow(at.add(Vec3::new(4., 0., 1.))));
        r.entities.with_mut(father, |e: &mut Entity| {
            e.kind.mob_mut().unwrap().pending_breed = Some(mother)
        });
    }
    if scene == "trade" && t.is_multiple_of(5) {
        // 一只拿着金锭的猪灵、一名没有工作站的图书管理员，再轮流换掉一间隔间里的村民。
        // A piglin holding gold, a librarian without a workstation and one stall clerk replaced in turn.
        let at = p.add(Vec3::new(6., 0., 18.));
        r.entities.spawn(barterer(at));
        r.entities.spawn(apprentice(at.add(Vec3::new(2., 0., 0.))));
        let slot = (t / 5 % 8) as i32;
        let cell = BlockPos::containing(at).offset(3 * (slot % 4), 0, 4 + 4 * (slot / 4));
        if t < 40 {
            stall(r, cell);
        }
        let old = r
            .entities
            .iter()
            .find(|e| e.kind.mob().is_some() && BlockPos::containing(e.position) == cell)
            .map(|e| e.id);
        if let Some(uid) = old {
            r.entities.remove(uid);
        }
        let offers = (slot < 4).then(|| vec![offer(3), offer(0)]);
        r.entities.spawn(clerk(cell, offers));
    }
    if scene == "brew" && t.is_multiple_of(5) {
        // 每 5 刻两瓶喷溅药水和一瓶滞留药水落在牛群中间。
        // Two splash potions and one lingering potion land among the cows every fifth tick.
        use mc_bamboo_data::registries::potion as kind;
        let at = p.add(Vec3::new(-13., 0.25, 25.));
        for (dx, item, id) in [
            (0., items::SPLASH_POTION, kind::SWIFTNESS),
            (4., items::SPLASH_POTION, kind::SWIFTNESS),
            (2., items::LINGERING_POTION, kind::SLOWNESS),
        ] {
            r.entities
                .spawn(thrown(at.add(Vec3::new(dx, 0., 0.)), potion(item, id)));
        }
    }
    if scene == "roam" && t.is_multiple_of(5) {
        // 每 5 刻一只离不动村民 4 格的僵尸和一只远离主人的狼。
        // Every fifth tick: a zombie four blocks from a still villager and a stray wolf.
        let slot = (t / 5 % 16) as i32;
        let at = p.add(Vec3::new(
            6. + 3. * f64::from(slot % 8),
            0.,
            26. + 8. * f64::from(slot / 8),
        ));
        r.entities.spawn(still(MobType::Villager, at));
        let mut zombie = Entity::by_mob_type(MobType::Zombie, at.add(Vec3::new(0., 0., 4.)));
        zombie.with_mob(|_, m| m.persistence_required = true);
        r.entities.spawn(zombie);
        let owner = *r.players[&client.id].uuid.as_bytes();
        let far = p.add(Vec3::new(
            -14. + 2. * f64::from(slot % 8),
            0.,
            20. + 2. * f64::from(slot / 8),
        ));
        r.entities.spawn(stray(owner, far));
    }
    if scene == "litter" {
        // 每刻 8 堆到期、4 对合并，每 5 刻一只空手僵尸和脚边的铁剑。
        // Eight expiring stacks and four merging pairs a tick, an unarmed zombie over an iron sword every fifth.
        let at = p.add(Vec3::new(6., 0., 26.));
        for i in 0..8 {
            let spot = at.add(Vec3::new(2. * f64::from(i), 0., 0.));
            r.entities.spawn(litter(spot, items::STONE, 64, 5999, 1));
        }
        for i in 0..4 {
            let pile = at.add(Vec3::new(3. * f64::from(i), 0., 3.));
            r.entities.spawn(litter(pile, items::DIRT, 2, 5900, 39));
            r.entities.spawn(litter(pile, items::DIRT, 5, 5900, 39));
        }
        if t.is_multiple_of(5) {
            let slot = (t / 5 % 32) as i32;
            let spot = at.add(Vec3::new(
                3. * f64::from(slot % 8),
                0.,
                7. + 3. * f64::from(slot / 8),
            ));
            r.entities.spawn(litter(spot, items::IRON_SWORD, 1, 0, 1));
            r.entities.spawn(scavenger(spot, None));
        }
    }
    // 仅补入刷怪塔落地前的最后一段。 / Start tower victims on the final drop.
    for j in 0..4 {
        let mut e = Entity::by_mob_type(
            MobType::Husk,
            p.add(Vec3::new(7. + (j % 2) as f64, 0.15, 12. + (j / 2) as f64)),
        );
        e.fall_distance = 40.;
        e.delta.y = -1.;
        e.on_ground = false;
        r.entities.spawn(e);
    }
    if scene == "drops" {
        use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
        use mc_bamboo_data::registries::mob_effect;
        for i in 0..8 {
            let at = p.add(Vec3::new(
                4. + (i % 4) as f64 * 2.,
                0.,
                5. + (i / 4) as f64 * 2.,
            ));
            let mut e = still(MobType::Cow, at);
            e.remaining_fire_ticks = 20;
            e.with_mob(|_, m| {
                m.health = 1.;
                if i == 0 && t.is_multiple_of(10) {
                    m.equipment.set(
                        EquipmentSlot::OffHand,
                        ItemStack::new(items::TOTEM_OF_UNDYING, 1),
                    );
                }
            });
            r.entities.spawn(e);
        }
        let mut e = still(MobType::Cow, p.add(Vec3::new(5., 0., 1.)));
        e.with_mob(|_, m| {
            m.effects.add(EffectInstance::new(mob_effect::SPEED, 1));
        });
        e.remaining_fire_ticks = 21;
        e.with_mob(|_, m| m.health = 1.);
        r.entities.spawn(e);
    }
    if scene == "blast" && t.is_multiple_of(5) {
        let pos = p.add(Vec3::new(5., 0., 4.));
        r.entities
            .spawn(still(MobType::Cow, pos.add(Vec3::new(3., 0., 0.))));
        let mut shot = Entity::arrow(pos.add(Vec3::new(0., 1., 0.)));
        shot.delta.x = 4.;
        shot.remaining_fire_ticks = 100;
        r.entities.spawn(shot);
    }
    if t.is_multiple_of(if scene == "blast" { 5 } else { 20 }) {
        let at = p.add(Vec3::new(12., 0., -14.));
        for j in 0..6 {
            let dx = 2. * (j % 3) as f64 - 2.;
            r.entities.spawn(still(
                MobType::Cow,
                at.add(Vec3::new(dx, 0., if j < 3 { 1.5 } else { -1.5 })),
            ));
        }
        let mut e = still(MobType::Creeper, at);
        e.with_mob(|_, m| {
            m.creeper.ignited = true;
            m.creeper.swell = m.creeper.max_swell - 1;
        });
        r.entities.spawn(e);
    }
    if t.is_multiple_of(20) && r.players[&client.id].game_mode == GameMode::Survival {
        let mut enemy = Entity::by_mob_type(MobType::Husk, p.add(Vec3::new(0.5, 0., 0.)));
        enemy.on_ground = true;
        enemy.remaining_fire_ticks = 100;
        enemy.with_mob(|_, m| m.target = Some(client.id.0));
        r.entities.spawn(enemy);
        let player = r.players.get_mut(&client.id).unwrap();
        player.health.health = 20.;
        player.health.invulnerable_time = 0;
    }
    if t.is_multiple_of(4) {
        let mut e = still(MobType::Husk, p.add(Vec3::new(0., 0., 2.)));
        e.with_mob(|_, m| m.health = 0.1);
        let entity_id = r.entities.spawn(e);
        r.players
            .get_mut(&client.id)
            .unwrap()
            .attack_strength_ticker = 100;
        h.request(client, PlayRequest::Attack { entity_id });
    }
}

fn sample(scene: &str, mode: u8, warm: usize, ticks: usize, export: bool) -> Snapshot {
    let mut snapshot = Snapshot::default();
    let islands = if scene == "four" { 4 } else { 1 };
    let mix = matches!(
        scene,
        "combat"
            | "survival"
            | "blast"
            | "drops"
            | "harvest"
            | "pets"
            | "trade"
            | "litter"
            | "brew"
            | "roam"
    );
    assert!((1..=13).contains(&mode));
    let island_threads = crate::island::recommended_island_threads();
    let entity_threads = crate::world::recommended_entity_threads();
    assert!(island_threads > 0 && entity_threads > 1);
    let config = WorldConfig {
        view_distance: 4,
        islands: true,
        island_threads,
        entity_threads,
        enforce_secure_profile: false,
        max_entity_collisions: 8,
        mob_throttle_distance: 32,
        mob_sleep_distance: 64,
        mob_pathfinding_phase: true,
        mob_pathfinding_fail_cooldown: true,
        ..Default::default()
    };
    let mut h = Harness::from_config(config, true);
    assert!(
        h.world.plugins.is_none(),
        "run without an externally installed plugin"
    );

    if mode == 3 {
        h.world
            .install_plugins(mc_bamboo_plugin::parallel_noop(), false);
    } else if mode >= 2 {
        GROUP.store(u64::from(mode), Relaxed);
        super::install_fixture(&mut h, bamboo_plugin_v1);
    }
    if scene == "trade" {
        work_hours(&mut h);
    } else {
        h.world
            .master
            .global
            .clock_named_mut("minecraft:overworld")
            .unwrap()
            .set_total_ticks(18000);
        h.world.publish_global();
    }
    let clients: Vec<_> = (0..islands)
        .map(|i| {
            let c = h.join_and_settle(&format!("Bench{i}"));
            if i != 0 {
                h.move_to(&c, 8.5 + 512. * i as f64, 8.5);
                h.receive_all_chunks(&c);
            }
            c
        })
        .collect();
    // 讲台的工作冷却从零刻算起，交易场景先空转过这一段。
    // The workstation cooldown counts from tick zero, so the trade scene idles past it first.
    for _ in 0..if scene == "trade" { 320 } else { 20 } {
        h.tick();
    }
    let ids: std::collections::BTreeSet<_> = clients
        .iter()
        .map(|c| h.world.islands.island_of_player(c.id).unwrap())
        .collect();
    assert_eq!(ids.len(), islands);

    for (i, c) in clients.iter().enumerate() {
        let r = h.player_region(c);
        r.entities.set_entity_seeds(1234 + i as i64);
        let player = r.players.get_mut(&c.id).unwrap();
        player.game_mode = if scene == "survival" {
            GameMode::Survival
        } else {
            GameMode::Creative
        };
        let p = player.position();
        let width = if islands == 4 { 16 } else { 32 };
        let spacing = if islands == 4 { 2. } else { 1. };
        for j in 0..if mix { 480 } else { 1024 / islands } {
            let (x, z) = if mix {
                (-28. + (j % 24) as f64, -10. + (j / 24) as f64)
            } else {
                (
                    ((j % width) as f64 - (width - 1) as f64 / 2.) * spacing,
                    ((j / width) as f64 - (width - 1) as f64 / 2.) * spacing,
                )
            };
            r.entities.spawn(Entity::cow(p.add(Vec3::new(x, 0., z))));
        }
    }
    if mix {
        setup(&mut h, &clients[0]);
    }
    if scene == "litter" {
        litter_field(&mut h, &clients[0]);
    }
    if scene == "brew" {
        brew_field(&mut h, &clients[0]);
    }
    for tick in 0..warm {
        if mix {
            wave(&mut h, &clients[0], tick, scene);
        }
        h.tick_without_waiting_for_io();
        for c in &clients {
            c.discard_frames();
        }
    }
    let count = std::env::var_os("COUNT_ALL").is_some();
    let mut allocations = 0;
    for s in STATS.iter().chain(&EVENTS) {
        s.store(0, Relaxed);
    }
    let mut whole = Vec::new();
    let mut phase = Vec::new();
    let mut precise_ticks = 0;
    let (mut guarded, mut candidates, mut replays) = (0, 0, 0);
    let mut instructions = 0_u64;
    for tick in 0..ticks {
        if mix {
            wave(&mut h, &clients[0], tick + warm, scene);
        }
        let prior = process_counters();
        let start = Instant::now();
        if count {
            allocations += crate::alloc_count::all_threads(|| h.tick_without_waiting_for_io());
        } else {
            h.tick_without_waiting_for_io();
        }
        let end = Instant::now();
        if let Some(((a, _), (b, _))) = prior.zip(process_counters()) {
            instructions += b - a;
        }
        whole.push((end - start).as_nanos() as u64);
        // 多个岛的实体阶段会重叠，按区间并集计算墙钟。
        // Take the union of island windows so overlapping work counts once.
        let mut windows = ids
            .iter()
            .map(|&id| {
                let island = h.world.islands.get(id).unwrap();
                if export {
                    snapshot.random.push(island.region.random.source().seed());
                }
                assert_eq!(island.entity_threads, entity_threads);
                let (a, b, precise) = island.region.profiler.entity_window.unwrap();
                assert!(a >= start && b <= end);
                precise_ticks += usize::from(precise);
                let (n, m) = island.region.profiler.melee_preflight;
                guarded += usize::from(n != 0);
                candidates += n;
                replays += m;
                (a, b)
            })
            .collect::<Vec<_>>();
        windows.sort_unstable();
        let mut last = start;
        let mut nanos = 0;
        for (a, b) in windows {
            nanos += b.saturating_duration_since(last.max(a)).as_nanos() as u64;
            last = last.max(b);
        }
        phase.push(nanos);
        for c in &clients {
            c.discard_frames();
        }
    }

    whole.sort_unstable();
    phase.sort_unstable();
    let stats = STATS.each_ref().map(|s| s.load(Relaxed));
    let [hurt, death, fall, arrow, player, explosion, pex, other] = stats;

    println!(
        "scene={scene} mode={} islands={islands} workers={entity_threads} warm={warm} ticks={ticks} hurt={hurt} death={death} precise={precise_ticks} guarded={guarded} candidates={candidates} replays={replays} fall={fall} arrow={arrow} player={player} explosion={} other={other} allocs={allocations} tick50={:.4} tick99={:.4} entity50={:.4} entity99={:.4} ins={}",
        char::from_digit(mode.into(), 36).unwrap(),
        explosion + pex,
        quantile_ms(&whole, 0.5),
        quantile_ms(&whole, 0.99),
        quantile_ms(&phase, 0.5),
        quantile_ms(&phase, 0.99),
        instructions / ticks as u64
    );
    if scene == "combat" && mode == 2 && (warm, ticks) == (80, 300) {
        assert_eq!(
            (hurt, death, fall, arrow, player, explosion + pex, other),
            (1557, 1365, 1200, 36, 75, 246, 0)
        );
    }
    if mix && mode == 2 {
        assert!(fall >= (4 * ticks) as u64 && player > 0 && explosion + pex > 0);
        if ticks >= 100 {
            assert!(arrow > 0);
        }
        assert!(death > 0);
    } else {
        assert_eq!((hurt, death), (0, 0));
    }
    if mode >= 4 {
        if mix && ticks >= 300 {
            let required = match mode {
                4 if scene == "drops" => 0..4,
                5 if scene == "blast" => 4..7,
                6 => 7..9,
                7 if scene == "harvest" => 9..12,
                8 if scene == "pets" => 12..15,
                9 if scene == "trade" => 17..21,
                10 if scene == "litter" => 21..24,
                11 if scene == "brew" => 24..28,
                12 if scene == "roam" => 28..30,
                13 => 30..32,
                _ => 0..0,
            };
            for i in required {
                assert!(EVENTS[i].load(Relaxed) > 0, "missing event {}", KINDS[i]);
            }
        }
        println!("events={:?}", EVENTS.each_ref().map(|n| n.load(Relaxed)));
    }
    assert_eq!(precise_ticks, 0);
    if export {
        let _bound = h.world.bind_data();
        for id in ids {
            let region = &h.world.islands.get(id).unwrap().region;
            snapshot.entities.extend(region.entities.iter());
            for pos in region.chunks.loaded_positions() {
                let column = region.encode_loaded_column(pos).unwrap().unwrap();
                snapshot.columns.push((pos, column.pack()));
            }
        }
        snapshot.entities.sort_unstable_by_key(|e| e.id);
        snapshot.columns.sort_unstable_by_key(|(pos, _)| *pos);
    }
    h.shut_down();
    snapshot
}

#[test]
#[ignore = "单独测量有序裁决 / Isolated ordered dispatch measurement"]
fn ordered_damage_benchmark() {
    // 1 无插件，2 只监听伤害和死亡，3 其余并行事件，4 起为各组，10 以上写成 a、b、c。
    // No plugins, damage only, other parallel listeners, then one group each. Ten and above are a, b, c.
    let short = std::env::var_os("QUICK").is_some();
    let (warm, ticks) = if short { (10, 40) } else { (80, 300) };
    let jobs = std::env::var("RUNS").unwrap_or_else(|_| {
        "single1 single2 single3 combat1 combat2 combat3 four1 four2 four3".to_owned()
    });
    for job in jobs.split_ascii_whitespace() {
        let (scene, mode) = job.split_at(job.len() - 1);
        let mode = u8::from_str_radix(mode, 36).unwrap();
        sample(scene, mode, warm, ticks, false);
    }
}
#[derive(Default)]
struct Snapshot {
    random: Vec<i64>,
    entities: Vec<Entity>,
    columns: Vec<(mc_bamboo_core::ChunkPos, Vec<u8>)>,
}

impl Snapshot {
    fn compare(&self, other: &Self) {
        assert_eq!(self.random, other.random);
        assert_eq!(self.entities.len(), other.entities.len());
        for (a, b) in self.entities.iter().zip(&other.entities) {
            assert_eq!(a, b, "entity {}", a.id);
        }
        assert_eq!(self.columns.len(), other.columns.len());
        assert!(!self.columns.is_empty());
        for ((pos, a), (q, b)) in self.columns.iter().zip(&other.columns) {
            assert_eq!(pos, q);
            assert!(
                a == b,
                "column {pos:?}, offset {:?}, lengths {} {}",
                a.iter().zip(b).position(|(x, y)| x != y),
                a.len(),
                b.len()
            );
        }
    }
}

#[test]
#[ignore = "独立比较完整世界导出 / Isolated full world export comparison"]
fn ordered_damage_world_exports() {
    let group = std::env::var("ORDERED_GROUP").map_or(2, |s| s.parse::<u8>().unwrap());
    let mut scenes = vec!["single", "combat", "four", "survival"];
    if group >= 4 {
        scenes.extend(["blast", "drops"]);
    }
    match group {
        7 => scenes.push("harvest"),
        8 => scenes.push("pets"),
        9 => scenes.push("trade"),
        10 => scenes.push("litter"),
        11 => scenes.push("brew"),
        12 => scenes.push("roam"),
        _ => {}
    }
    for scene in scenes {
        let baseline = sample(scene, 1, 80, 300, true);
        let passive = sample(scene, group, 80, 300, true);
        baseline.compare(&passive);
    }
}
