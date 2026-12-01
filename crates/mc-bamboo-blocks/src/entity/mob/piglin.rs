//! 猪灵和猪灵蛮兵的实体层：官方 `AbstractPiglin` / `Piglin` / `PiglinBrute` 的属性、
//! 尺寸、元数据、存档、`finalizeSpawn`、在主世界（`piglins_zombify`）里的僵尸化计时，
//! 以及猪灵的 8 格背包。大脑在 [`super::piglin_ai`]。
//!
//! The entity layer of piglins and piglin brutes: vanilla `AbstractPiglin` / `Piglin` /
//! `PiglinBrute` attributes, size, synced data, save keys, `finalizeSpawn`, the
//! zombification timer where `piglins_zombify` holds, and the piglin's eight-slot
//! inventory. The brain lives in [`super::piglin_ai`].

use mc_bamboo_data::{entity_types, items, registries::attribute};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::value::GlobalPos, item::ItemStack, packet::play::EquipmentSlot,
};

use super::{
    Mob, MobType,
    attributes::{Attributes, Modifier, Operation},
    brain::memory::{MemoryType, MemoryValue},
    living,
    spawn::SpawnReason,
    villager::VillagerInventory,
};
use crate::{
    World,
    entity::{
        Entity,
        ctx::{BlockView, Command, EntityCtx},
    },
};

/// `AbstractPiglin.CONVERSION_TIME`：在会僵尸化的维度里待满这么多刻就变僵尸猪灵。
///
/// `AbstractPiglin.CONVERSION_TIME`: ticks spent where piglins zombify before converting.
pub const CONVERSION_TIME: i32 = 300;

/// `Piglin.SPEED_MODIFIER_BABY`：`minecraft:baby`，`+0.2` 乘基础值。
///
/// `Piglin.SPEED_MODIFIER_BABY`: `minecraft:baby`, `+0.2` of the base value.
const BABY_SPEED_MODIFIER: &str = "minecraft:baby";
const BABY_SPEED_BONUS: f64 = 0.200_000_002_980_232_24;

/// `Piglin.PROBABILITY_OF_SPAWNING_AS_BABY`。
const BABY_CHANCE: f32 = 0.2;

/// `Piglin.CHANCE_OF_WEARING_EACH_ARMOUR_ITEM`。
const ARMOR_CHANCE: f32 = 0.1;

/// 猪灵一系的运行时状态；蛮兵只用前两项。
///
/// The runtime state of the piglin family; brutes only use the first two fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PiglinState {
    /// `AbstractPiglin.DATA_IMMUNE_TO_ZOMBIFICATION`。
    pub immune_to_zombification: bool,
    /// `AbstractPiglin.timeInOverworld`。
    pub time_in_overworld: i32,
    /// 上一次算 `isConverting()` 的结果（这一刻的维度事实表、免疫、`NoAI`）。环境音和
    /// 活动音效在没有上下文的地方读它。
    ///
    /// The last `isConverting()` result (this tick's dimension facts, immunity, `NoAI`).
    /// Ambient and activity sounds read it where no context is at hand.
    pub converting: bool,
    /// `Piglin.cannotHunt`。
    pub cannot_hunt: bool,
    /// `Piglin.DATA_IS_DANCING`。
    pub dancing: bool,
    /// `Piglin.inventory`：8 格 `SimpleContainer`。
    pub inventory: VillagerInventory,
}

/// 别的实体读得到的那几项。
///
/// The fields other entities can read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PiglinPublic {
    pub immune_to_zombification: bool,
    pub dancing: bool,
    /// `HUNTED_RECENTLY` 有值（`StartHuntingHoglin.hasHuntedRecently` 读别的猪灵）。
    ///
    /// `HUNTED_RECENTLY` holds a value (`StartHuntingHoglin.hasHuntedRecently` reads
    /// other piglins).
    pub hunted_recently: bool,
    /// 大脑里有 `HURT_BY`（`PiglinAi.wasHurtRecently`）：骑着的猪灵读载具（疣猪兽或猪灵）的。
    ///
    /// The brain holds `HURT_BY` (`PiglinAi.wasHurtRecently`): a riding piglin reads its
    /// vehicle's (a hoglin or a piglin).
    pub hurt_recently: bool,
}

impl PiglinPublic {
    pub(super) fn of(mob: &Mob) -> Self {
        Self {
            immune_to_zombification: mob.piglin.immune_to_zombification,
            dancing: mob.piglin.dancing,
            hunted_recently: mob
                .brain
                .as_ref()
                .is_some_and(|brain| brain.memories.has(MemoryType::HuntedRecently)),
            hurt_recently: mob
                .brain
                .as_ref()
                .is_some_and(|brain| brain.memories.has(MemoryType::HurtBy)),
        }
    }
}

/// 猪灵一系：`AbstractPiglin` 的子类。
///
/// The piglin family: the `AbstractPiglin` subclasses.
pub const fn is_piglin(kind: MobType) -> bool {
    matches!(kind, MobType::Piglin | MobType::PiglinBrute)
}

/// 成年 `EntityTypes.PIGLIN` / `PIGLIN_BRUTE`（0.6×1.95，眼高 1.79）；幼年猪灵是
/// `Piglin.BABY_DIMENSIONS = scalable(0.49, 0.98).withEyeHeight(0.78)`。
///
/// Adult `EntityTypes.PIGLIN` / `PIGLIN_BRUTE` (0.6 by 1.95, eyes at 1.79); a baby piglin
/// is `Piglin.BABY_DIMENSIONS = scalable(0.49, 0.98).withEyeHeight(0.78)`.
pub fn dimensions(baby: bool) -> (f32, f32, f32) {
    if baby {
        (0.49, 0.98, 0.78)
    } else {
        let facts = &entity_types::FACTS[mc_bamboo_data::registries::entity_type::PIGLIN as usize];
        (facts.width, facts.height, facts.eye_height)
    }
}

/// `Piglin.createAttributes()` / `PiglinBrute.createAttributes()`。
pub(super) fn attributes(kind: MobType) -> Attributes {
    let mut table = Attributes::monster();
    let brute = kind == MobType::PiglinBrute;
    table.set_base(attribute::MAX_HEALTH, if brute { 50.0 } else { 16.0 });
    table.set_base(attribute::MOVEMENT_SPEED, f64::from(0.35_f32));
    table.set_base(attribute::ATTACK_DAMAGE, if brute { 7.0 } else { 5.0 });
    if brute {
        table.set_base(attribute::FOLLOW_RANGE, 12.0);
    }
    table
}

/// `AbstractPiglin` 构造函数：捡东西、开门、`FIRE_IN_NEIGHBOR` 惩罚 16、`FIRE` 不走。
///
/// The `AbstractPiglin` constructor: picks up loot, opens doors, `FIRE_IN_NEIGHBOR`
/// costs 16 and `FIRE` is impassable.
pub(super) fn configure(mob: &mut Mob) {
    mob.can_pick_up_loot = true;
    mob.navigation.flags.can_open_doors = true;
    mob.malus
        .set(mc_bamboo_data::PathType::FireInNeighbor, 16.0);
    mob.malus.set(mc_bamboo_data::PathType::Fire, -1.0);
}

/// `Piglin.setBaby`：元数据、尺寸和 `minecraft:baby` 速度修饰符。
///
/// `Piglin.setBaby`: the synced flag, the size and the `minecraft:baby` speed modifier.
pub fn set_baby(me: &mut Entity, mob: &mut Mob, baby: bool) {
    mob.zombie_baby = baby;
    let (width, height, eye) = dimensions(baby);
    mob.eye_height = eye;
    me.dimensions = (width, height);
    if let Some(speed) = mob.attributes.instance(attribute::MOVEMENT_SPEED) {
        speed.remove_modifier(BABY_SPEED_MODIFIER);
        if baby {
            speed.modifiers.push(Modifier {
                id: BABY_SPEED_MODIFIER.to_owned(),
                amount: BABY_SPEED_BONUS,
                operation: Operation::AddMultipliedBase,
                permanent: false,
            });
        }
    }
}

/// `AbstractPiglin.isConverting`：不免疫、有 AI、所在维度 `piglins_zombify`。
///
/// `AbstractPiglin.isConverting`: not immune, has AI and the dimension has
/// `piglins_zombify`.
pub(super) fn is_converting(mob: &Mob, view: &dyn BlockView) -> bool {
    !mob.piglin.immune_to_zombification && !mob.no_ai && view.dimension().attributes.piglins_zombify
}

/// `AbstractPiglin.customServerAiStep` 的计时那一段（大脑之后）：在会僵尸化的地方每刻加一，
/// 否则清零；超过 300 刻非和平播转化音，然后 `finishConversion`。
///
/// The timer part of `AbstractPiglin.customServerAiStep` (after the brain): one more tick
/// where piglins zombify, otherwise reset; past 300 ticks play the conversion sound
/// outside peaceful, then `finishConversion`.
pub(super) fn tick_conversion(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let converting = is_converting(mob, ctx.blocks());
    mob.piglin.converting = converting;
    if converting {
        mob.piglin.time_in_overworld += 1;
    } else {
        mob.piglin.time_in_overworld = 0;
    }
    if mob.piglin.time_in_overworld <= CONVERSION_TIME {
        return;
    }
    let peaceful = ctx.blocks().difficulty() == 0;
    if !peaceful {
        let sound = if mob.mob_type == MobType::PiglinBrute {
            "minecraft:entity.piglin_brute.converted_to_zombified"
        } else {
            "minecraft:entity.piglin.converted_to_zombified"
        };
        living::make_sound(me, mob, sound);
    }
    finish_conversion(me, mob, ctx, peaceful);
}

/// `Piglin.finishConversion` → `AbstractPiglin.finishConversion`：猪灵先放下副手（在看的话）、
/// 把背包全扔出来，再 `convertTo(ZOMBIFIED_PIGLIN, single(this, true, true))`，新的那只带
/// 200 刻反胃。和平难度下 `EntityType.create` 返回空，转化不发生。
///
/// `Piglin.finishConversion` → `AbstractPiglin.finishConversion`: a piglin first drops an
/// admired off-hand item and its whole inventory, then `convertTo(ZOMBIFIED_PIGLIN,
/// single(this, true, true))`; the new mob gets 200 ticks of nausea. On peaceful
/// `EntityType.create` returns null and nothing converts.
fn finish_conversion(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, peaceful: bool) {
    if mob.mob_type == MobType::Piglin {
        super::piglin_ai::cancel_admiring(me, mob, ctx);
        for stack in remove_all_items(mob) {
            spawn_at_location(me, ctx, stack);
        }
    }
    if peaceful || me.removed {
        return;
    }
    ctx.emit(
        Command::ConvertMob {
            from: Box::new(mob.clone()),
            to: MobType::ZombifiedPiglin,
            level_event: super::conversion::NO_LEVEL_EVENT,
            zombie_attributes: false,
        },
        me,
    );
    me.discard();
}

/// `SimpleContainer.removeAllItems`：按槽位顺序取出全部非空物品。
///
/// `SimpleContainer.removeAllItems`: every non-empty stack in slot order.
pub(super) fn remove_all_items(mob: &mut Mob) -> Vec<ItemStack> {
    let mut out = Vec::new();
    for index in 0..VillagerInventory::SIZE {
        let stack = mob.piglin.inventory.get(index);
        if !stack.is_empty() {
            mob.piglin.inventory.set(index, ItemStack::empty());
            out.push(stack);
        }
    }
    out
}

/// `Entity.spawnAtLocation(level, stack)`：在脚下（`y + 0`）丢一个掉落物。
///
/// `Entity.spawnAtLocation(level, stack)`: drop an item at the feet (`y + 0`).
pub(super) fn spawn_at_location(me: &mut Entity, ctx: &mut dyn EntityCtx, stack: ItemStack) {
    if stack.is_empty() {
        return;
    }
    let pos = me.position;
    ctx.emit(Command::DropAtLocation { pos, stack }, me);
}

/// `Piglin.checkPiglinSpawnRules`：脚下（`pos.below()`）不是下界疣块。
///
/// `Piglin.checkPiglinSpawnRules`: the block below (`pos.below()`) is not a nether wart
/// block.
pub fn check_spawn_rules(below: crate::state::BlockState) -> bool {
    !below.is(mc_bamboo_data::blocks::NETHER_WART_BLOCK)
}

/// `Piglin.createSpawnWeapon`：生物自己的随机源，`nextFloat() < 0.5` 弩，否则
/// `nextInt(10) == 0` 金矛、其余金剑。
///
/// `Piglin.createSpawnWeapon`: on the mob's own random, `nextFloat() < 0.5` gives a
/// crossbow, otherwise `nextInt(10) == 0` a golden spear and the rest a golden sword.
fn create_spawn_weapon(random: &mut crate::entity::JavaRandom) -> ItemStack {
    if f64::from(random.next_float()) < 0.5 {
        return ItemStack::new(items::CROSSBOW, 1);
    }
    let item = if random.next_int_bounded(10) == 0 {
        items::GOLDEN_SPEAR
    } else {
        items::GOLDEN_SWORD
    };
    ItemStack::new(item, 1)
}

/// `Piglin.finalizeSpawn` / `PiglinBrute.finalizeSpawn`。
///
/// 猪灵：非结构生成时世界随机源 `nextFloat() < 0.2` 变幼年，否则成年的拿武器；然后
/// `initMemories`（`HUNTED_RECENTLY` 600–2400 刻）、成年四件金甲各 10%、装备附魔、
/// `Mob.finalizeSpawn`。蛮兵：`HOME` 记成当前维度的这一格、金斧、`Mob.finalizeSpawn`。
///
/// Piglins: outside structure spawns a level-random `nextFloat() < 0.2` makes a baby,
/// otherwise an adult gets a weapon; then `initMemories` (`HUNTED_RECENTLY` for 600–2400
/// ticks), 10% per golden armour piece on adults, equipment enchantments and
/// `Mob.finalizeSpawn`. Brutes: `HOME` at this block of the current dimension, a golden
/// axe and `Mob.finalizeSpawn`.
pub(super) fn finalize_spawn(
    world: &mut World<'_>,
    kind: MobType,
    entity: &mut Entity,
    reason: SpawnReason,
) {
    let random = world.random();
    if kind == MobType::PiglinBrute {
        let home = GlobalPos {
            dimension: world.dimension().key.to_owned(),
            pos: entity.block_position(),
        };
        entity.with_mob(|_, mob| {
            if let Some(brain) = mob.brain.as_mut() {
                brain
                    .memories
                    .set(MemoryType::Home, MemoryValue::GlobalPos(home.clone()));
            }
            mob.equipment.set(
                EquipmentSlot::MainHand,
                ItemStack::new(items::GOLDEN_AXE, 1),
            );
            super::spawn::finalize_mob(random, mob);
        });
        return;
    }
    let special = ((BlockView::effective_difficulty(world, entity.block_position()) - 2.0) / 2.0)
        .clamp(0.0, 1.0);
    entity.with_mob(|me, mob| {
        if reason != SpawnReason::Structure {
            if random.next_float() < BABY_CHANCE {
                set_baby(me, mob, true);
            } else if !mob.is_baby() {
                let weapon = create_spawn_weapon(&mut me.random);
                mob.equipment.set(EquipmentSlot::MainHand, weapon);
            }
        }
        super::piglin_ai::init_memories(mob, random);
        if !mob.is_baby() {
            for (slot, item) in [
                (EquipmentSlot::Head, items::GOLDEN_HELMET),
                (EquipmentSlot::Chest, items::GOLDEN_CHESTPLATE),
                (EquipmentSlot::Legs, items::GOLDEN_LEGGINGS),
                (EquipmentSlot::Feet, items::GOLDEN_BOOTS),
            ] {
                if random.next_float() < ARMOR_CHANCE {
                    mob.equipment.set(slot, ItemStack::new(item, 1));
                }
            }
        }
        super::skeleton::enchant_spawn_equipment(world, mob, random, special);
        super::spawn::finalize_mob(random, mob);
    });
}

/// `AbstractPiglin.addAdditionalSaveData` 加 `Piglin.addAdditionalSaveData`：
/// `IsImmuneToZombification`、`TimeInOverworld`，猪灵再写 `IsBaby`、`CannotHunt`、`Inventory`。
///
/// `AbstractPiglin.addAdditionalSaveData` plus `Piglin.addAdditionalSaveData`:
/// `IsImmuneToZombification` and `TimeInOverworld`, then `IsBaby`, `CannotHunt` and
/// `Inventory` for piglins.
pub(super) fn write_nbt(mob: &Mob, out: &mut Vec<(String, Tag)>) {
    out.push((
        "IsImmuneToZombification".to_owned(),
        Tag::Byte(i8::from(mob.piglin.immune_to_zombification)),
    ));
    out.push((
        "TimeInOverworld".to_owned(),
        Tag::Int(mob.piglin.time_in_overworld),
    ));
    if mob.mob_type == MobType::Piglin {
        out.push(("IsBaby".to_owned(), Tag::Byte(i8::from(mob.zombie_baby))));
        out.push((
            "CannotHunt".to_owned(),
            Tag::Byte(i8::from(mob.piglin.cannot_hunt)),
        ));
        out.push(("Inventory".to_owned(), mob.piglin.inventory.to_nbt()));
    }
}

/// `readAdditionalSaveData`：`CanPickUpLoot` 缺省真（覆盖 `Mob` 的），两个转化键，
/// 猪灵再读幼年、不打猎和背包。
///
/// `readAdditionalSaveData`: `CanPickUpLoot` defaults to true (overriding `Mob`), the two
/// conversion keys, then age, `CannotHunt` and the inventory for piglins.
pub(super) fn read_nbt(me: &mut Entity, mob: &mut Mob, tag: &Tag) {
    use crate::archive::tag;
    mob.can_pick_up_loot = tag::bool_or(tag, "CanPickUpLoot", true);
    mob.piglin.immune_to_zombification = tag::bool_or(tag, "IsImmuneToZombification", false);
    mob.piglin.time_in_overworld = tag::int_or(tag, "TimeInOverworld", 0);
    if mob.mob_type == MobType::Piglin {
        set_baby(me, mob, tag::bool_or(tag, "IsBaby", false));
        mob.piglin.cannot_hunt = tag::bool_or(tag, "CannotHunt", false);
        mob.piglin.inventory.read_nbt(tag::field(tag, "Inventory"));
    }
}

/// `Piglin.dropCustomDeathLoot`：盔甲等装备之后，背包里的东西逐件 `spawnAtLocation`。
///
/// `Piglin.dropCustomDeathLoot`: after the equipment, each inventory stack is dropped
/// with `spawnAtLocation`.
pub(super) fn drop_inventory_on_death(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    for stack in remove_all_items(mob) {
        spawn_at_location(me, ctx, stack);
    }
}

/// `Piglin.getAmbientSound()`：按当前非核心活动选（`PiglinAi.getSoundForCurrentActivity`）。
/// 只有在 `IDLE` 时才会真的播（`AbstractPiglin.playAmbientSound`）。
///
/// `Piglin.getAmbientSound()`: by the current non-core activity
/// (`PiglinAi.getSoundForCurrentActivity`). It only plays while `IDLE`
/// (`AbstractPiglin.playAmbientSound`).
pub(super) fn ambient_sound(mob: &Mob) -> Option<&'static str> {
    if mob.mob_type == MobType::PiglinBrute {
        return Some("minecraft:entity.piglin_brute.ambient");
    }
    super::piglin_ai::sound_for_current_activity(mob)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::BlockState;
    use mc_bamboo_core::Vec3;

    /// `checkPiglinSpawnRules` 只看脚下那一格。
    #[test]
    fn spawn_rules_reject_only_nether_wart_blocks() {
        assert!(!check_spawn_rules(BlockState(
            mc_bamboo_data::blocks::NETHER_WART_BLOCK
        )));
        for block in [
            mc_bamboo_data::blocks::NETHERRACK,
            mc_bamboo_data::blocks::CRIMSON_NYLIUM,
            mc_bamboo_data::blocks::WARPED_WART_BLOCK,
            mc_bamboo_data::blocks::AIR,
        ] {
            assert!(check_spawn_rules(BlockState(block)));
        }
    }

    /// 属性、尺寸照 `createAttributes` / `EntityTypes`。
    #[test]
    fn attributes_and_dimensions_match_vanilla() {
        let piglin = Entity::by_mob_type(MobType::Piglin, Vec3::default());
        let mob = piglin.kind.mob().expect("a piglin is a mob");
        assert_eq!(mob.attributes.base(attribute::MAX_HEALTH), 16.0);
        assert_eq!(mob.attributes.base(attribute::ATTACK_DAMAGE), 5.0);
        assert_eq!(
            mob.attributes.base(attribute::MOVEMENT_SPEED),
            f64::from(0.35_f32)
        );
        assert!(mob.can_pick_up_loot);
        assert_eq!(piglin.dimensions, (0.6, 1.95));
        assert_eq!(dimensions(true), (0.49, 0.98, 0.78));
        let brute = Entity::by_mob_type(MobType::PiglinBrute, Vec3::default());
        let mob = brute.kind.mob().expect("a brute is a mob");
        assert_eq!(mob.attributes.base(attribute::MAX_HEALTH), 50.0);
        assert_eq!(mob.attributes.base(attribute::ATTACK_DAMAGE), 7.0);
        assert_eq!(mob.attributes.base(attribute::FOLLOW_RANGE), 12.0);
        assert_eq!(MobType::PiglinBrute.xp_reward(), 20);
        assert_eq!(MobType::Piglin.xp_reward(), 5);
    }

    /// 幼年：尺寸、眼高和 `+0.2` 速度修饰符。
    #[test]
    fn baby_piglins_are_small_and_fast() {
        let mut entity = Entity::by_mob_type(MobType::Piglin, Vec3::default());
        entity.with_mob(|me, mob| {
            set_baby(me, mob, true);
            assert!(mob.is_baby());
            assert_eq!(mob.eye_height, 0.78);
            assert_eq!(me.dimensions, (0.49, 0.98));
            let speed = mob.attributes.value(attribute::MOVEMENT_SPEED);
            assert!((speed - f64::from(0.35_f32) * 1.2).abs() < 1e-6);
            set_baby(me, mob, false);
            assert!(!mob.is_baby());
            assert_eq!(
                mob.attributes.value(attribute::MOVEMENT_SPEED),
                f64::from(0.35_f32)
            );
        });
    }

    /// 存档往返：转化键、幼年、不打猎和背包。
    #[test]
    fn save_keys_round_trip() {
        let mut entity = Entity::by_mob_type(MobType::Piglin, Vec3::default());
        entity.with_mob(|me, mob| {
            set_baby(me, mob, true);
            mob.piglin.immune_to_zombification = true;
            mob.piglin.time_in_overworld = 42;
            mob.piglin.cannot_hunt = true;
            let _ = mob
                .piglin
                .inventory
                .add_item(ItemStack::new(items::GOLD_NUGGET, 7));
        });
        let mob = entity.kind.mob().expect("mob").clone();
        let mut out = Vec::new();
        write_nbt(&mob, &mut out);
        let keys: Vec<&str> = out.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "IsImmuneToZombification",
                "TimeInOverworld",
                "IsBaby",
                "CannotHunt",
                "Inventory"
            ]
        );
        let tag = Tag::Compound(out);
        let mut copy = Entity::by_mob_type(MobType::Piglin, Vec3::default());
        copy.with_mob(|me, mob| {
            mob.can_pick_up_loot = false;
            read_nbt(me, mob, &tag);
            assert!(mob.can_pick_up_loot, "CanPickUpLoot defaults to true");
            assert!(mob.is_baby());
            assert!(mob.piglin.immune_to_zombification);
            assert_eq!(mob.piglin.time_in_overworld, 42);
            assert!(mob.piglin.cannot_hunt);
            assert_eq!(mob.piglin.inventory.count_item(items::GOLD_NUGGET), 7);
        });
    }
}
