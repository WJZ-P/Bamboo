//! 牛、猪、鸡的花色和叫声：各自注册表（`cow_variant`、`pig_sound_variant` 等）里当前世界的
//! 数字 ID，以及按 ID 取名字和音效。表由 [`mc_bamboo_data::variant`] 按世界给出，包加的条目
//! 和原版条目一样处理。
//!
//! Coats and voices of cows, pigs and chickens: numeric ids of the bound world in each registry
//! (`cow_variant`, `pig_sound_variant` and so on), with names and sounds by id. The tables come per
//! world from [`mc_bamboo_data::variant`], so entries added by packs work like vanilla ones.

use std::borrow::Cow;

use mc_bamboo_data::variant;

use super::{Mob, MobType};

/// 花色表的缺省键（`CowVariants.DEFAULT` 等）。
/// The default key of the coat tables (`CowVariants.DEFAULT` and the like).
const DEFAULT_COAT: &str = "minecraft:temperate";

/// 叫声表的缺省键（`CowSoundVariants.CLASSIC` 等）。
/// The default key of the sound tables (`CowSoundVariants.CLASSIC` and the like).
const DEFAULT_SOUND: &str = "minecraft:classic";

/// 一种动物的花色表；不是牛、猪、鸡时是 `None`。
///
/// The coat table of an animal; `None` for anything but cows, pigs and chickens.
pub const fn coat_registry(kind: MobType) -> Option<&'static str> {
    match kind {
        MobType::Cow => Some("minecraft:cow_variant"),
        MobType::Pig => Some("minecraft:pig_variant"),
        MobType::Chicken => Some("minecraft:chicken_variant"),
        _ => None,
    }
}

/// 一种动物的叫声表。牛的那张也给哞菇用（它的叫声字段留在缺省的经典叫声上）。
///
/// The sound table of an animal. The cow table also serves mooshrooms, whose voice field stays at
/// the default classic voice.
pub const fn sound_registry(kind: MobType) -> Option<&'static str> {
    match kind {
        MobType::Cow | MobType::Mooshroom => Some("minecraft:cow_sound_variant"),
        MobType::Pig => Some("minecraft:pig_sound_variant"),
        MobType::Chicken => Some("minecraft:chicken_sound_variant"),
        _ => None,
    }
}

/// 存档里的变种名（官方 `ResourceKey.codec`）：没有命名空间时是 `minecraft`。
/// A variant name from a save (official `ResourceKey.codec`): `minecraft` without a namespace.
fn qualified(name: &str) -> Cow<'_, str> {
    match name.split_once(':') {
        Some(("", path)) => Cow::Owned(format!("minecraft:{path}")),
        Some(_) => Cow::Borrowed(name),
        None => Cow::Owned(format!("minecraft:{name}")),
    }
}

/// 花色在当前世界的缺省 ID（`VariantUtils.getDefaultOrAny`）。
/// The default coat id in the bound world (`VariantUtils.getDefaultOrAny`).
pub fn default_coat(kind: MobType) -> i32 {
    coat_registry(kind).map_or(0, |registry| {
        variant::default_or_any(registry, DEFAULT_COAT)
    })
}

/// 叫声在当前世界的缺省 ID。
/// The default sound id in the bound world.
pub fn default_sound(kind: MobType) -> i32 {
    sound_registry(kind).map_or(0, |registry| {
        variant::default_or_any(registry, DEFAULT_SOUND)
    })
}

/// 花色名对应的 ID；名字可以不带命名空间。
/// The id of a coat name, which may omit the namespace.
pub fn coat_id(kind: MobType, name: &str) -> Option<i32> {
    variant::id_of(coat_registry(kind)?, &qualified(name))
}

/// 叫声名对应的 ID；名字可以不带命名空间。
/// The id of a sound name, which may omit the namespace.
pub fn sound_id(kind: MobType, name: &str) -> Option<i32> {
    variant::id_of(sound_registry(kind)?, &qualified(name))
}

/// 花色 ID 的注册名；越界时退回缺省键。
/// The registered name of a coat id, falling back to the default key when out of range.
pub fn coat_name(kind: MobType, id: i32) -> Cow<'static, str> {
    coat_registry(kind)
        .and_then(|registry| variant::key(registry, id))
        .unwrap_or(Cow::Borrowed(DEFAULT_COAT))
}

/// 叫声 ID 的注册名；越界时退回缺省键。
/// The registered name of a sound id, falling back to the default key when out of range.
pub fn sound_name(kind: MobType, id: i32) -> Cow<'static, str> {
    sound_registry(kind)
        .and_then(|registry| variant::key(registry, id))
        .unwrap_or(Cow::Borrowed(DEFAULT_SOUND))
}

/// 花色表里有没有这个 ID。
/// Whether the coat table has this id.
pub fn coat_name_exists(kind: MobType, id: i32) -> bool {
    coat_registry(kind).is_some_and(|registry| variant::key(registry, id).is_some())
}

/// 叫声表里有没有这个 ID。
/// Whether the sound table has this id.
pub fn sound_name_exists(kind: MobType, id: i32) -> bool {
    sound_registry(kind).is_some_and(|registry| variant::key(registry, id).is_some())
}

/// 这只动物的叫声字段（牛和哞菇是 `sound_variant`，猪、鸡各有一个）。
/// This animal's sound field (`sound_variant` for cows and mooshrooms; pigs and chickens have
/// their own).
pub fn sound_of(mob: &Mob) -> i32 {
    match mob.mob_type {
        MobType::Pig => mob.pig_sound_variant,
        MobType::Chicken => mob.chicken_sound_variant,
        _ => mob.sound_variant,
    }
}

/// 设这只动物的叫声字段。
/// Set this animal's sound field.
pub fn set_sound(mob: &mut Mob, id: i32) {
    match mob.mob_type {
        MobType::Pig => mob.pig_sound_variant = id,
        MobType::Chicken => mob.chicken_sound_variant = id,
        _ => mob.sound_variant = id,
    }
}

/// 叫声表一组里的槽（官方各 `SoundSet` 记录的字段）。猪多一个 `eat`，牛没有幼年组。
///
/// A slot of one set of a sound table (the fields of each official `SoundSet` record). Pigs have an
/// extra `eat`; cows have no baby set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Ambient,
    Hurt,
    Death,
    Step,
    /// 只有猪有。
    /// Pigs only.
    Eat,
}

/// 这只动物此刻某个槽的音效：按它的种类、叫声 ID 和年龄从当前世界的叫声表取。包里的内联音效
/// 和查不到的槽退回经典叫声的同一槽。
///
/// The sound of a slot for this animal right now, from the bound world's sound table by kind,
/// sound id and age. Inline sounds of packs and missing slots fall back to the same slot of the
/// classic voice.
pub fn sound(mob: &Mob, slot: Slot) -> &'static str {
    let kind = match mob.mob_type {
        MobType::Pig | MobType::Chicken => mob.mob_type,
        _ => MobType::Cow,
    };
    let Some(registry) = sound_registry(kind) else {
        return "minecraft:intentionally_empty";
    };
    let index = match slot {
        Slot::Ambient => 0,
        Slot::Hurt => 1,
        Slot::Death => 2,
        Slot::Step => 3,
        Slot::Eat => 4,
    };
    variant::sound_or(registry, sound_of(mob), index, mob.is_baby(), DEFAULT_SOUND)
}

/// 叫声表的条目数（`Registry.getRandom` 的上界）。
/// The number of entries of a sound table (the bound of `Registry.getRandom`).
pub fn sound_count(kind: MobType) -> i32 {
    sound_registry(kind)
        .map_or(1, |registry| {
            i32::try_from(variant::count(registry)).unwrap_or(i32::MAX)
        })
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 原版表：三种花色按键排序，温带是缺省；各叫声的成年和幼年组。
    ///
    /// The vanilla tables: three coats sorted by key with temperate as the default; the adult and
    /// baby sets of each voice.
    #[test]
    fn vanilla_tables_give_names_and_sounds() {
        for kind in [MobType::Cow, MobType::Pig, MobType::Chicken] {
            assert_eq!(coat_id(kind, "cold"), Some(0));
            assert_eq!(
                coat_id(kind, "minecraft:temperate"),
                Some(default_coat(kind))
            );
            assert_eq!(coat_name(kind, 2), "minecraft:warm");
            assert_eq!(coat_name(kind, 7), "minecraft:temperate");
        }
        assert_eq!(coat_id(MobType::Cow, "probe:none"), None);
        let mut pig = Mob::new(MobType::Pig);
        pig.pig_sound_variant = sound_id(MobType::Pig, "big").unwrap();
        assert_eq!(sound(&pig, Slot::Eat), "minecraft:entity.pig_big.eat");
        assert_eq!(sound(&pig, Slot::Step), "minecraft:entity.pig.step");
        let mut cow = Mob::new(MobType::Cow);
        assert_eq!(sound(&cow, Slot::Hurt), "minecraft:entity.cow.hurt");
        cow.sound_variant = sound_id(MobType::Cow, "moody").unwrap();
        assert_eq!(sound(&cow, Slot::Step), "minecraft:entity.cow_moody.step");
        assert_eq!(sound_count(MobType::Chicken), 2);
        assert_eq!(sound_name(MobType::Chicken, 1), "minecraft:picky");
    }
}
