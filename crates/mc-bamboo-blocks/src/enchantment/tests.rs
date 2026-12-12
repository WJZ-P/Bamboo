//! 核心附魔表的解析：覆盖全部原版写法，几处有代表性的效果和官方数据包逐字段相同。
//! Parsing the core enchantment table: every vanilla shape is covered, and a few representative
//! effects equal the official data pack field by field.

use mc_bamboo_data::enchantment::{
    Chance, Condition, DamageSourcePredicate, EntityEffect, HolderSet, ItemPredicate, LevelValue,
    SlotGroup, Target, ValueEffect,
};

use super::core;

fn linear(base: f32, per_level_above_first: f32) -> LevelValue {
    LevelValue::Linear {
        base,
        per_level_above_first,
    }
}

fn enchantment(key: &str) -> &'static mc_bamboo_data::enchantment::Enchantment {
    let table = core();
    table.get(table.id(key).unwrap()).unwrap()
}

/// 原版 43 个附魔都能解析，键和核心表顺序相同，没有一处没建模的写法。
///
/// All 43 vanilla enchantments parse, keys in core order, with no shape left unmodelled.
#[test]
fn every_vanilla_enchantment_parses_without_gaps() {
    let table = core();
    let keys = mc_bamboo_data::keyed::core_keys(mc_bamboo_data::keyed::ENCHANTMENT);
    assert_eq!(table.enchantments.len(), 43);
    assert_eq!(table.enchantments.len(), keys.len());
    for (enchantment, key) in table.enchantments.iter().zip(keys) {
        assert_eq!(enchantment.key, *key);
        assert!(
            enchantment.unsupported.is_empty(),
            "{key}: {:?}",
            enchantment.unsupported
        );
        assert!(enchantment.max_level >= 1, "{key}");
        assert!(!enchantment.slots.is_empty(), "{key}");
    }
    let sharpness = enchantment("minecraft:sharpness");
    assert_eq!(sharpness.max_level, 5);
    assert_eq!(sharpness.min_cost_at(2), 1 + 11);
    assert_eq!(sharpness.anvil_cost, 1);
    assert_eq!(
        sharpness.exclusive_set,
        HolderSet::Tag("minecraft:exclusive_set/damage".to_owned())
    );
    assert_eq!(
        enchantment("minecraft:mending")
            .effects
            .repair_with_xp
            .len(),
        1
    );
    assert!(
        enchantment("minecraft:binding_curse")
            .effects
            .prevent_armor_change
    );
}

/// `data/minecraft/enchantment/blast_protection.json`：盔甲槽，`add linear(2, 2)`，条件是
/// `#is_explosion` 且不是 `#bypasses_invulnerability`。
///
/// `data/minecraft/enchantment/blast_protection.json`: the armor slot, `add linear(2, 2)`, on
/// `#is_explosion` and not `#bypasses_invulnerability`.
#[test]
fn blast_protection_matches_the_official_file() {
    let blast = enchantment("minecraft:blast_protection");
    assert_eq!(blast.slots, [SlotGroup::Armor]);
    let [effect] = blast.effects.damage_protection.as_slice() else {
        panic!("one damage_protection effect");
    };
    assert_eq!(effect.effect, ValueEffect::Add(linear(2.0, 2.0)));
    let Some(Condition::DamageSourceProperties(Some(predicate))) = &effect.requirements else {
        panic!("damage_source_properties");
    };
    assert_eq!(
        **predicate,
        DamageSourcePredicate {
            tags: vec![
                ("minecraft:is_explosion".to_owned(), true),
                ("minecraft:bypasses_invulnerability".to_owned(), false),
            ],
            ..Default::default()
        }
    );
}

/// `unbreaking.json`：两条 `remove_binomial`，盔甲上是 `(2 + 2(l-1)) / (10 + 5(l-1))`，其他物品
/// 是 `(1 + (l-1)) / (2 + (l-1))`，靠 `match_tool` 的 `#enchantable/armor` 和它的反面分开。
///
/// `unbreaking.json`: two `remove_binomial` effects, `(2 + 2(l-1)) / (10 + 5(l-1))` on armour and
/// `(1 + (l-1)) / (2 + (l-1))` otherwise, split by `match_tool` on `#enchantable/armor` and its
/// inverse.
#[test]
fn unbreaking_matches_the_official_file() {
    let unbreaking = enchantment("minecraft:unbreaking");
    let [armor, other] = unbreaking.effects.item_damage.as_slice() else {
        panic!("two item_damage effects");
    };
    let fraction = |numerator, denominator| {
        ValueEffect::RemoveBinomial(LevelValue::Fraction {
            numerator: Box::new(numerator),
            denominator: Box::new(denominator),
        })
    };
    assert_eq!(armor.effect, fraction(linear(2.0, 2.0), linear(10.0, 5.0)));
    assert_eq!(other.effect, fraction(linear(1.0, 1.0), linear(2.0, 1.0)));
    let armor_tag = Some(HolderSet::Tag("minecraft:enchantable/armor".to_owned()));
    let Some(Condition::MatchTool(Some(predicate))) = &armor.requirements else {
        panic!("match_tool");
    };
    assert_eq!(predicate.items, armor_tag);
    let Some(Condition::Inverted(inner)) = &other.requirements else {
        panic!("inverted");
    };
    let Condition::MatchTool(Some(predicate)) = &**inner else {
        panic!("match_tool");
    };
    let ItemPredicate { items, .. } = &**predicate;
    assert_eq!(*items, armor_tag);
}

/// `thorns.json`：被打者一侧，`random_chance` 按 `enchantment_level linear(0.15, 0.15)`，命中后对
/// 攻击者 `damage_entity thorns 1..5` 再 `change_item_damage 2`。
///
/// `thorns.json`: the victim side, `random_chance` over `enchantment_level linear(0.15, 0.15)`,
/// then `damage_entity thorns 1..5` on the attacker and `change_item_damage 2`.
#[test]
fn thorns_matches_the_official_file() {
    let thorns = enchantment("minecraft:thorns");
    let [effect] = thorns.effects.post_attack.as_slice() else {
        panic!("one post_attack effect");
    };
    assert_eq!(effect.enchanted, Target::Victim);
    assert_eq!(effect.affected, Target::Attacker);
    assert_eq!(
        effect.requirements,
        Some(Condition::RandomChance(Chance::EnchantmentLevel(linear(
            0.15, 0.15
        ))))
    );
    assert_eq!(
        effect.effect,
        EntityEffect::AllOf(vec![
            EntityEffect::DamageEntity {
                min_damage: LevelValue::Constant(1.0),
                max_damage: LevelValue::Constant(5.0),
                damage_type: "minecraft:thorns".to_owned(),
            },
            EntityEffect::ChangeItemDamage(LevelValue::Constant(2.0)),
        ])
    );
}

fn enchanted(item: i32, levels: &[(&str, i32)]) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    let mut stack = mc_bamboo_protocol::item::ItemStack::new(item, 1);
    let mut patch = ComponentPatch::default();
    patch.put(
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(
            levels
                .iter()
                .map(|&(name, level)| (core().id(name).expect("vanilla enchantment"), level))
                .collect(),
        )),
    );
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    stack
}

/// 攻击一侧按定义求值：击退 `linear(1, 1)`、破甲 `linear(-0.15, -0.15)`、致密 `linear(0.5, 0.5)`，
/// 亡灵杀手只对 `#sensitive_to_smite` 的目标加 `linear(2.5, 2.5)`（官方数据包）。
///
/// The attack side evaluates definitions: knockback `linear(1, 1)`, breach
/// `linear(-0.15, -0.15)`, density `linear(0.5, 0.5)`, and smite adds `linear(2.5, 2.5)` only
/// against `#sensitive_to_smite` (official data pack).
#[test]
fn attack_effects_follow_the_definitions() {
    use super::attack::{
        Struck, armor_effectiveness_offset, damage_bonus, knockback, smash_damage_per_fallen_block,
    };
    use crate::entity::mob::DamageKind;
    use mc_bamboo_data::{items, registries::entity_type};

    let kind = DamageKind::PlayerAttack;
    let sword = enchanted(
        items::IRON_SWORD,
        &[("minecraft:knockback", 2), ("minecraft:smite", 3)],
    );
    assert_eq!(knockback(&sword, None, kind, 0.5, &mut no_draw), 2.5);
    let zombie = Struck::of_type(entity_type::ZOMBIE);
    let cow = Struck::of_type(entity_type::COW);
    assert_eq!(damage_bonus(&sword, &zombie, kind, &mut no_draw), 7.5);
    assert_eq!(damage_bonus(&sword, &cow, kind, &mut no_draw), 0.0);
    let mace = enchanted(
        items::MACE,
        &[("minecraft:breach", 3), ("minecraft:density", 2)],
    );
    assert!((armor_effectiveness_offset(&mace, None, kind, &mut no_draw) + 0.45).abs() < 1e-6);
    assert_eq!(
        smash_damage_per_fallen_block(&mace, None, DamageKind::Mace, &mut no_draw),
        1.0
    );
    let plain = mc_bamboo_protocol::item::ItemStack::new(items::IRON_SWORD, 1);
    assert_eq!(knockback(&plain, None, kind, 0.5, &mut no_draw), 0.5);
    assert_eq!(damage_bonus(&plain, &zombie, kind, &mut no_draw), 0.0);
}

/// 实体 / 物品上下文的值效果按定义求值，数值来自官方数据包：多重射击 `projectile_count`
/// `linear(2, 2)` 加在 1 上、`projectile_spread` `linear(10, 10)`；快速装填 `crossbow_charge_time`
/// `linear(-0.25, -0.25)`；激流 `trident_spin_attack_strength` `linear(1.5, 0.75)` 和按等级挑的
/// `trident_sound`；忠诚 `linear(1, 1)`；穿透 `linear(1, 1)`；无限只对 `minecraft:arrow` 弹药
/// `set 0`；饵钓 `linear(5, 5)` 秒；海之眷顾 `linear(1, 1)`；火矢 `ignite 100` 秒。
///
/// Value effects in entity and item context follow the definitions, numbers from the official
/// data pack.
#[test]
fn entity_and_item_context_effects_follow_the_definitions() {
    use super::attack::Struck;
    use super::entity::{
        modify_entity_value, modify_tool_value, modify_unfiltered, pick_highest_level,
        projectile_spawned_fire_ticks,
    };
    use mc_bamboo_data::{items, registries::entity_type, variant::SoundRef};
    use mc_bamboo_protocol::item::ItemStack;

    let player = Struck::of_type(entity_type::PLAYER);
    let crossbow = enchanted(
        items::CROSSBOW,
        &[
            ("minecraft:multishot", 1),
            ("minecraft:quick_charge", 2),
            ("minecraft:piercing", 4),
        ],
    );
    assert_eq!(
        modify_entity_value(
            &crossbow,
            |e| &e.projectile_count,
            &player,
            1.0,
            &mut no_draw
        ),
        3.0
    );
    assert_eq!(
        modify_entity_value(
            &crossbow,
            |e| &e.projectile_spread,
            &player,
            0.0,
            &mut no_draw
        ),
        10.0
    );
    assert_eq!(
        modify_unfiltered(&crossbow, |e| e.crossbow_charge_time.as_ref(), 1.25),
        0.75
    );
    let arrow = ItemStack::new(items::ARROW, 1);
    assert_eq!(
        modify_tool_value(
            &crossbow,
            &arrow,
            |e| &e.projectile_piercing,
            0.0,
            &mut no_draw
        ),
        4.0
    );

    let trident = enchanted(
        items::TRIDENT,
        &[("minecraft:riptide", 2), ("minecraft:loyalty", 3)],
    );
    assert_eq!(
        modify_unfiltered(&trident, |e| e.trident_spin_attack_strength.as_ref(), 0.0),
        2.25
    );
    assert_eq!(
        modify_entity_value(
            &trident,
            |e| &e.trident_return_acceleration,
            &Struck::of_type(entity_type::TRIDENT),
            0.0,
            &mut no_draw
        ),
        3.0
    );
    let sound = pick_highest_level(&trident, |e| &e.trident_sound, |sound| sound.cloned());
    assert_eq!(
        sound,
        Some(SoundRef::Registered("minecraft:item.trident.riptide_2"))
    );
    let plain = ItemStack::new(items::TRIDENT, 1);
    assert!(pick_highest_level(
        &plain,
        |e| &e.trident_sound,
        |sound| sound.is_none()
    ));

    let bow = enchanted(
        items::BOW,
        &[("minecraft:infinity", 1), ("minecraft:flame", 1)],
    );
    let spectral = ItemStack::new(items::SPECTRAL_ARROW, 1);
    assert_eq!(
        modify_tool_value(&bow, &arrow, |e| &e.ammo_use, 1.0, &mut no_draw),
        0.0
    );
    assert_eq!(
        modify_tool_value(&bow, &spectral, |e| &e.ammo_use, 1.0, &mut no_draw),
        1.0
    );
    assert_eq!(
        projectile_spawned_fire_ticks(&bow, &Struck::of_type(entity_type::ARROW), &mut no_draw),
        2000
    );

    let rod = enchanted(
        items::FISHING_ROD,
        &[("minecraft:lure", 3), ("minecraft:luck_of_the_sea", 2)],
    );
    assert_eq!(
        modify_entity_value(
            &rod,
            |e| &e.fishing_time_reduction,
            &player,
            0.0,
            &mut no_draw
        ),
        15.0
    );
    assert_eq!(
        modify_entity_value(&rod, |e| &e.fishing_luck_bonus, &player, 0.0, &mut no_draw),
        2.0
    );
}

/// 测试用的穿戴者：站在一格方块上，随机数按种子取，落地的效果按顺序记下来。
/// A test wearer standing on one block, drawing from seeded randoms and recording effects.
struct FakeSite {
    position: [f64; 3],
    on_ground: bool,
    movement: [f64; 3],
    tick_count: i32,
    below: crate::state::BlockState,
    level: crate::LegacyRandom,
    own: crate::entity::JavaRandom,
    log: Vec<String>,
}

impl FakeSite {
    fn new(below: u32) -> Self {
        Self {
            position: [0.5, 64.0, 0.5],
            on_ground: true,
            movement: [0.1, 0.0, 0.0],
            tick_count: 5,
            below: crate::state::BlockState(below),
            level: crate::LegacyRandom::new(1),
            own: crate::entity::JavaRandom::new(2),
            log: Vec::new(),
        }
    }
}

impl super::eval::EntityFacts for FakeSite {
    fn entity_type(&self) -> i32 {
        mc_bamboo_data::registries::entity_type::ZOMBIE
    }
    fn position(&self) -> [f64; 3] {
        self.position
    }
    fn on_ground(&self) -> bool {
        self.on_ground
    }
    fn movement(&self) -> [f64; 3] {
        self.movement
    }
    fn tick_count(&self) -> i32 {
        self.tick_count
    }
}

impl super::eval::WorldFacts for FakeSite {
    fn block(&self, pos: [i32; 3]) -> crate::state::BlockState {
        if pos[1] < 64 {
            self.below
        } else {
            crate::state::BlockState(mc_bamboo_data::blocks::AIR)
        }
    }
    fn can_see_sky(&self, _pos: [i32; 3]) -> bool {
        true
    }
}

impl super::location::LocationSite for FakeSite {
    fn wearer(&self) -> &dyn super::eval::EntityFacts {
        self
    }
    fn world(&self) -> Option<&dyn super::eval::WorldFacts> {
        Some(self)
    }
    fn level_random_float(&mut self) -> f32 {
        self.level.next_float()
    }
    fn next_float(&mut self) -> f32 {
        self.own.next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.own.next_double()
    }
    fn next_gaussian(&mut self) -> f64 {
        self.own.next_gaussian()
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        self.own.next_int_bounded(bound)
    }
    fn bounding_size(&self) -> (f32, f32) {
        (0.6, 1.95)
    }
    fn silent(&self) -> bool {
        false
    }
    fn add_modifier(
        &mut self,
        attribute: i32,
        id: String,
        amount: f64,
        _operation: mc_bamboo_data::enchantment::AttributeOperation,
    ) {
        self.log.push(format!("add {attribute} {id} {amount}"));
    }
    fn remove_modifier(&mut self, attribute: i32, id: String) {
        self.log.push(format!("remove {attribute} {id}"));
    }
    fn damage_item(&mut self, slot: mc_bamboo_protocol::packet::play::EquipmentSlot, amount: i32) {
        self.log.push(format!("damage {slot:?} {amount}"));
    }
    fn replace_disk(&mut self, disk: &super::location::Disk<'_>) {
        self.log.push(format!(
            "disk {:?} r{} h{} {}",
            disk.origin, disk.radius, disk.height, disk.state.0
        ));
    }
    fn replace_block(
        &mut self,
        _pos: mc_bamboo_core::BlockPos,
        _predicate: Option<&mc_bamboo_data::enchantment::BlockCheck>,
        _state: crate::state::BlockState,
        _game_event: Option<crate::game_event::GameEvent>,
    ) {
    }
    fn set_block_properties(
        &mut self,
        _pos: mc_bamboo_core::BlockPos,
        _properties: &[(String, String)],
        _game_event: Option<crate::game_event::GameEvent>,
    ) {
    }
    fn particles(
        &mut self,
        particle: &mc_bamboo_data::enchantment::Particle,
        position: mc_bamboo_core::Vec3,
        velocity: [f64; 3],
        speed: f32,
    ) {
        self.log.push(format!(
            "particle {} {:?} {:?} {speed}",
            particle.kind,
            [position.x, position.y, position.z],
            velocity
        ));
    }
    fn play_sound(
        &mut self,
        sound: &mc_bamboo_data::variant::SoundRef,
        _position: mc_bamboo_core::Vec3,
        volume: f32,
        pitch: f32,
    ) {
        self.log.push(format!("sound {sound:?} {volume} {pitch}"));
    }
}

/// 灵魂疾行的 `tick` 按定义：周期第 5 刻、在地上、在动、脚下是灵魂沙时，粒子的 x、z 各从穿戴者
/// 随机源取一个 `nextDouble`（`in_bounding_box`），y 是脚下加 0.1（`entity_position`），水平速度
/// 是移动的 −0.2 倍、竖直速度 0.1、速度 1；音效先过 `random_chance 0.35`（世界随机源），
/// 音高 `uniform(0.6, 1)` 从穿戴者随机源取。不在灵魂沙上什么也不发生、什么也不取。
///
/// Soul speed `tick` per its definition: on a period-5 tick, on the ground, moving, over soul sand,
/// the particle's x and z each draw one `nextDouble` from the wearer (`in_bounding_box`), y is the
/// feet plus 0.1 (`entity_position`), horizontal velocity is −0.2 × movement, vertical 0.1, speed
/// 1; the sound first passes `random_chance 0.35` (level random), its pitch `uniform(0.6, 1)` drawn
/// from the wearer. Off soul sand nothing happens and nothing is drawn.
#[test]
fn soul_speed_tick_effects_follow_the_definition() {
    use super::location::{equipped, tick_effects};
    use mc_bamboo_protocol::packet::play::EquipmentSlot;

    let boots = enchanted(
        mc_bamboo_data::items::DIAMOND_BOOTS,
        &[("minecraft:soul_speed", 2)],
    );
    let enchants = equipped([(EquipmentSlot::Feet, &boots)], |effects| &effects.tick);
    assert_eq!(enchants.len(), 1);

    let mut site = FakeSite::new(mc_bamboo_data::blocks::SOUL_SAND);
    tick_effects(&enchants, &mut site);
    let own = crate::entity::JavaRandom::new(2);
    let mut own = own;
    let x = 0.5 + (own.next_double() - 0.5) * f64::from(0.6_f32);
    let z = 0.5 + (own.next_double() - 0.5) * f64::from(0.6_f32);
    let particle = format!(
        "particle {} {:?} {:?} 1",
        mc_bamboo_data::registries::particle_type::SOUL,
        [x, 64.0 + f64::from(0.1_f32), z],
        [
            0.1 * f64::from(-0.2_f32) + 0.0,
            f64::from(0.1_f32),
            0.0 * f64::from(-0.2_f32) + 0.0
        ]
    );
    assert_eq!(site.log.first(), Some(&particle));
    let level = crate::LegacyRandom::new(1);
    let sounds = level.next_float() < 0.35;
    if sounds {
        let pitch = own.next_float() * (1.0 - 0.6) + 0.6;
        assert_eq!(site.log.len(), 2);
        assert!(
            site.log[1].ends_with(&format!(" 0.6 {pitch}")),
            "{}",
            site.log[1]
        );
    } else {
        assert_eq!(site.log.len(), 1);
    }

    let mut off = FakeSite::new(mc_bamboo_data::blocks::STONE);
    tick_effects(&enchants, &mut off);
    assert!(off.log.is_empty());
    assert_eq!(off.own.state(), crate::entity::JavaRandom::new(2).state());
}

/// 冰霜行者和灵魂疾行的 `location_changed` 按定义：冰霜行者在地上时换出 `frosted_ice` 圆盘，半径
/// `clamp(linear(3, 1), 0, 16)`，原点是脚下一格；灵魂疾行站上灵魂沙时挂两个修饰符（ID 带槽名），
/// 离开后由 `enchantment_active_check` 判定撤掉。
///
/// Frost walker and soul speed `location_changed` per their definitions: frost walker on the ground
/// replaces a `frosted_ice` disk of radius `clamp(linear(3, 1), 0, 16)` around the block below the
/// feet; soul speed adds two modifiers (ids carry the slot name) on soul sand, and
/// `enchantment_active_check` removes them after it leaves.
#[test]
fn location_changed_effects_follow_the_definitions() {
    use super::location::{ActiveLocationEffects, equipped, run_location_changed};
    use mc_bamboo_protocol::packet::play::EquipmentSlot;

    let frost = enchanted(
        mc_bamboo_data::items::DIAMOND_BOOTS,
        &[("minecraft:frost_walker", 2)],
    );
    let enchants = equipped([(EquipmentSlot::Feet, &frost)], |effects| {
        &effects.location_changed
    });
    let mut active = ActiveLocationEffects::default();
    let mut site = FakeSite::new(mc_bamboo_data::blocks::WATER);
    run_location_changed(&enchants, &mut active, &mut site);
    let frosted = crate::state::BlockState(mc_bamboo_data::blocks::FROSTED_ICE);
    assert_eq!(
        site.log,
        [format!(
            "disk {:?} r4 h1 {}",
            mc_bamboo_core::BlockPos::new(0, 63, 0),
            frosted.0
        )]
    );

    let soul = enchanted(
        mc_bamboo_data::items::DIAMOND_BOOTS,
        &[("minecraft:soul_speed", 1)],
    );
    let enchants = equipped([(EquipmentSlot::Feet, &soul)], |effects| {
        &effects.location_changed
    });
    let mut active = ActiveLocationEffects::default();
    let mut site = FakeSite::new(mc_bamboo_data::blocks::SOUL_SAND);
    run_location_changed(&enchants, &mut active, &mut site);
    let speed = mc_bamboo_data::registries::attribute::MOVEMENT_SPEED;
    let efficiency = mc_bamboo_data::registries::attribute::MOVEMENT_EFFICIENCY;
    assert_eq!(
        site.log,
        [
            format!(
                "add {speed} minecraft:enchantment.soul_speed/feet {}",
                f64::from(0.0405_f32)
            ),
            format!("add {efficiency} minecraft:enchantment.soul_speed/feet 1"),
        ]
    );
    assert!(!active.is_empty());
    // 还在灵魂沙上：已经生效，不重复加。 / Still on soul sand: already active, nothing added.
    site.log.clear();
    run_location_changed(&enchants, &mut active, &mut site);
    assert!(site.log.is_empty());
    // 走到石头上：撤掉两个。 / Onto stone: both go.
    site.below = crate::state::BlockState(mc_bamboo_data::blocks::STONE);
    run_location_changed(&enchants, &mut active, &mut site);
    assert_eq!(
        site.log,
        [
            format!("remove {speed} minecraft:enchantment.soul_speed/feet"),
            format!("remove {efficiency} minecraft:enchantment.soul_speed/feet"),
        ]
    );
    assert!(active.is_empty());
}

/// 抢夺的 `equipment_drops` 照官方 `equipmentDropsCodec`：`affected` 固定是 `victim`。按定义
/// 只在主手、造成者是玩家时生效，每级加 `linear(0.01, 0.01)`；`remove_binomial` 从给的随机源
/// 逐个抽。
///
/// Looting's `equipment_drops` follows the official `equipmentDropsCodec`: `affected` is always
/// `victim`. Per the definition it applies only in the main hand and with a player as the causing
/// entity, adding `linear(0.01, 0.01)` per level; `remove_binomial` draws one trial at a time.
#[test]
fn killer_programs_follow_the_definitions() {
    use super::attack::{Hit, Struck};
    use super::killer::{ValueProgram, equipment_drop_program, mob_experience_program};
    use mc_bamboo_data::enchantment::Target;
    use mc_bamboo_protocol::packet::play::EquipmentSlot;

    let looting = enchantment("minecraft:looting");
    assert_eq!(looting.effects.equipment_drops.len(), 1);
    assert_eq!(
        looting.effects.equipment_drops[0].enchanted,
        Target::Attacker
    );
    assert_eq!(looting.effects.equipment_drops[0].affected, Target::Victim);

    let sword = enchanted(
        mc_bamboo_data::items::DIAMOND_SWORD,
        &[("minecraft:looting", 3)],
    );
    let player = Struck::of_type(mc_bamboo_data::registries::entity_type::PLAYER);
    let by_player = Hit {
        struck: Some(player),
        kind: crate::entity::mob::DamageKind::PlayerAttack,
        direct: None,
        attacker: Some(player),
    };
    let mut no_draw = || -> f32 { panic!("looting draws nothing") };
    let program = equipment_drop_program(
        [(EquipmentSlot::MainHand, &sword)],
        &by_player,
        &mut no_draw,
    );
    let per_level = 0.01_f32 + 0.01_f32 * 2.0;
    assert_eq!(program.apply(0.085, &mut no_draw), 0.085_f32 + per_level);

    // 副手里的抢夺不算（`slots: [mainhand]`）；造成者是僵尸时条件不过。
    // Looting in the off hand does not count (`slots: [mainhand]`); a zombie cause fails the
    // condition.
    let off_hand =
        equipment_drop_program([(EquipmentSlot::OffHand, &sword)], &by_player, &mut no_draw);
    assert!(off_hand.is_empty());
    let zombie = Struck::of_type(mc_bamboo_data::registries::entity_type::ZOMBIE);
    let by_zombie = Hit {
        struck: Some(zombie),
        kind: crate::entity::mob::DamageKind::MobAttack,
        direct: None,
        attacker: Some(zombie),
    };
    assert!(
        equipment_drop_program(
            [(EquipmentSlot::MainHand, &sword)],
            &by_zombie,
            &mut no_draw
        )
        .is_empty()
    );

    // 原版没有附魔带 `mob_experience`：经验原样。
    // No vanilla enchantment has `mob_experience`: experience is unchanged.
    let cow = Struck::of_type(mc_bamboo_data::registries::entity_type::COW);
    let experience =
        mob_experience_program([(EquipmentSlot::MainHand, &sword)], &cow, &mut no_draw);
    assert_eq!(experience, ValueProgram::EMPTY);
    assert_eq!(experience.apply(7.0, &mut no_draw), 7.0);
}

/// 原版附魔在这些上下文里没有随机条件：一次也不该从世界随机源取数。
/// Vanilla enchantments have no random conditions in these contexts: never draw from the level.
fn no_draw() -> f32 {
    panic!("vanilla enchantments draw nothing here")
}

/// 风爆的爆炸参数照定义：原版是半径 3.5、无偏移、`GUST_EMITTER_SMALL` / `GUST_EMITTER_LARGE`、
/// 空方块粒子表和 `entity.wind_charge.wind_burst`，击退倍率按 `lookup` 取；条件要攻击者没在飞、
/// 下落至少 1.5 格。包里写的方块粒子（`scaling` / `speed` 缺省 1）和内联音效原样读出。
///
/// Wind Burst's explosion follows its definition: vanilla is radius 3.5 without offset,
/// `GUST_EMITTER_SMALL` / `GUST_EMITTER_LARGE`, no block particles and
/// `entity.wind_charge.wind_burst`, with the knockback multiplier from `lookup`; the attacker must
/// not be flying and must have fallen at least 1.5 blocks. A pack's block particles (`scaling` and
/// `speed` default to 1) and inline sound are read as written.
#[test]
fn explode_effects_carry_the_definition_particles_and_sound() {
    use mc_bamboo_data::{
        enchantment::{ExplosionParticle, Particle},
        items,
        registries::{entity_type, particle_type},
        variant::SoundRef,
    };

    use super::attack::{Attacker, Struck, attacker_explosion};
    use crate::entity::mob::DamageKind;

    let mace = enchanted(items::MACE, &[("minecraft:wind_burst", 2)]);
    let attacker = |flying: bool, fall_distance: f64| Attacker {
        entity_type: entity_type::PLAYER,
        position: [0.0, 64.0, 0.0],
        on_ground: false,
        flying,
        fall_distance,
    };
    let struck = Struck::of_type(entity_type::COW);
    let burst = attacker_explosion(
        &mace,
        Some(&struck),
        DamageKind::PlayerAttack,
        &attacker(false, 2.0),
        &mut no_draw,
    )
    .expect("a smash bursts");
    assert_eq!(burst.offset, [0.0; 3]);
    assert_eq!(burst.radius, 3.5);
    assert_eq!(burst.knockback_multiplier, 1.75);
    assert_eq!(burst.small_particle.kind, particle_type::GUST_EMITTER_SMALL);
    assert_eq!(burst.large_particle.kind, particle_type::GUST_EMITTER_LARGE);
    assert!(burst.block_particles.is_empty());
    assert_eq!(
        burst.sound,
        SoundRef::Registered("minecraft:entity.wind_charge.wind_burst")
    );
    for (flying, fall) in [(true, 2.0), (false, 1.0)] {
        assert!(
            attacker_explosion(
                &mace,
                Some(&struck),
                DamageKind::PlayerAttack,
                &attacker(flying, fall),
                &mut no_draw,
            )
            .is_none()
        );
    }

    let tag = mc_bamboo_nbt::Tag::Compound(vec![
        (
            "description".to_owned(),
            mc_bamboo_nbt::Tag::String("x".to_owned()),
        ),
        (
            "supported_items".to_owned(),
            mc_bamboo_nbt::Tag::String("minecraft:mace".to_owned()),
        ),
        ("weight".to_owned(), mc_bamboo_nbt::Tag::Int(1)),
        ("max_level".to_owned(), mc_bamboo_nbt::Tag::Int(1)),
        (
            "min_cost".to_owned(),
            mc_bamboo_nbt::Tag::Compound(vec![
                ("base".to_owned(), mc_bamboo_nbt::Tag::Int(1)),
                (
                    "per_level_above_first".to_owned(),
                    mc_bamboo_nbt::Tag::Int(1),
                ),
            ]),
        ),
        (
            "max_cost".to_owned(),
            mc_bamboo_nbt::Tag::Compound(vec![
                ("base".to_owned(), mc_bamboo_nbt::Tag::Int(1)),
                (
                    "per_level_above_first".to_owned(),
                    mc_bamboo_nbt::Tag::Int(1),
                ),
            ]),
        ),
        ("anvil_cost".to_owned(), mc_bamboo_nbt::Tag::Int(1)),
        (
            "slots".to_owned(),
            mc_bamboo_nbt::Tag::List(vec![mc_bamboo_nbt::Tag::String("mainhand".to_owned())]),
        ),
        (
            "effects".to_owned(),
            mc_bamboo_nbt::Tag::Compound(vec![(
                "minecraft:post_attack".to_owned(),
                mc_bamboo_nbt::Tag::List(vec![mc_bamboo_nbt::Tag::Compound(vec![
                    (
                        "enchanted".to_owned(),
                        mc_bamboo_nbt::Tag::String("attacker".to_owned()),
                    ),
                    (
                        "affected".to_owned(),
                        mc_bamboo_nbt::Tag::String("attacker".to_owned()),
                    ),
                    (
                        "effect".to_owned(),
                        mc_bamboo_nbt::Tag::Compound(vec![
                            (
                                "type".to_owned(),
                                mc_bamboo_nbt::Tag::String("minecraft:explode".to_owned()),
                            ),
                            ("radius".to_owned(), mc_bamboo_nbt::Tag::Float(1.5)),
                            (
                                "offset".to_owned(),
                                mc_bamboo_nbt::Tag::List(vec![
                                    mc_bamboo_nbt::Tag::Double(0.0),
                                    mc_bamboo_nbt::Tag::Double(1.0),
                                    mc_bamboo_nbt::Tag::Double(0.0),
                                ]),
                            ),
                            (
                                "block_interaction".to_owned(),
                                mc_bamboo_nbt::Tag::String("trigger".to_owned()),
                            ),
                            (
                                "small_particle".to_owned(),
                                mc_bamboo_nbt::Tag::Compound(vec![(
                                    "type".to_owned(),
                                    mc_bamboo_nbt::Tag::String("minecraft:flame".to_owned()),
                                )]),
                            ),
                            (
                                "large_particle".to_owned(),
                                mc_bamboo_nbt::Tag::Compound(vec![(
                                    "type".to_owned(),
                                    mc_bamboo_nbt::Tag::String("minecraft:explosion".to_owned()),
                                )]),
                            ),
                            (
                                "block_particles".to_owned(),
                                mc_bamboo_nbt::Tag::List(vec![mc_bamboo_nbt::Tag::Compound(vec![
                                    (
                                        "particle".to_owned(),
                                        mc_bamboo_nbt::Tag::Compound(vec![(
                                            "type".to_owned(),
                                            mc_bamboo_nbt::Tag::String(
                                                "minecraft:smoke".to_owned(),
                                            ),
                                        )]),
                                    ),
                                    ("speed".to_owned(), mc_bamboo_nbt::Tag::Float(0.25)),
                                    ("weight".to_owned(), mc_bamboo_nbt::Tag::Int(4)),
                                ])]),
                            ),
                            (
                                "sound".to_owned(),
                                mc_bamboo_nbt::Tag::Compound(vec![
                                    (
                                        "sound_id".to_owned(),
                                        mc_bamboo_nbt::Tag::String("probe:pop".to_owned()),
                                    ),
                                    ("range".to_owned(), mc_bamboo_nbt::Tag::Float(24.0)),
                                ]),
                            ),
                        ]),
                    ),
                ])]),
            )]),
        ),
    ]);
    let keys = vec!["probe:pop".to_owned()];
    let env = super::parse::ParseEnv {
        enchantment_keys: &keys,
        particle: &super::parse::simple_particle,
    };
    let parsed = super::parse::enchantment("probe:pop", &tag, &env);
    assert!(parsed.unsupported.is_empty(), "{:?}", parsed.unsupported);
    let EntityEffect::Explode(explode) = &parsed.effects.post_attack[0].effect else {
        panic!("an explode effect");
    };
    assert_eq!(explode.offset, [0.0, 1.0, 0.0]);
    assert_eq!(explode.small_particle.kind, particle_type::FLAME);
    assert_eq!(
        explode.block_particles,
        vec![ExplosionParticle {
            particle: Particle {
                kind: particle_type::SMOKE,
                options: Vec::new(),
            },
            scaling: 1.0,
            speed: 0.25,
            weight: 4,
        }]
    );
    assert_eq!(
        explode.sound,
        SoundRef::Inline {
            id: "probe:pop".to_owned(),
            range: Some(24.0),
        }
    );
}

#[test]
fn enchanted_trigger_ignites_above_the_floor_and_skips_the_source_player() {
    use super::attack::{Attacker, attacker_explosion};
    use crate::{
        BlockState, BlockTicks, World,
        entity::mob::{DamageKind, DamageSource, throttle::test_player},
        testing::TestLevel,
    };
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_data::{blocks, items, registries::entity_type};

    let mut level = TestLevel::new();
    let center = Vec3::new(0.5, 64.5, 0.5);
    for uid in [1, 2] {
        level.players.push(test_player(uid, center));
    }
    for x in -4..=4 {
        for z in -4..=4 {
            level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
        }
    }
    let attacker = Attacker {
        entity_type: entity_type::PLAYER,
        position: [center.x, center.y, center.z],
        on_ground: false,
        flying: false,
        fall_distance: 2.0,
    };
    let mut burst = attacker_explosion(
        &enchanted(items::MACE, &[("minecraft:wind_burst", 1)]),
        None,
        DamageKind::PlayerAttack,
        &attacker,
        &mut no_draw,
    )
    .unwrap();
    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    let player = DamageSource::player(1, center, false);
    let (_, players, small) = world.explode_enchantment(center, &burst, &player);
    assert!(!small);
    assert_eq!(players.len(), 2);
    burst.attribute_to_user = true;
    burst.create_fire = true;
    let (_, players, _) = world.explode_enchantment(center, &burst, &player);
    assert_eq!(players.len(), 1);
    assert_eq!(players[0].0, 2);
    assert!(
        (-4..=4)
            .any(|x| (-4..=4).any(|z| world.block_state(BlockPos::new(x, 64, z)).is(blocks::FIRE)))
    );
}
