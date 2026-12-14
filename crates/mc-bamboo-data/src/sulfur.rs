//! 硫磺方块怪吞下物品时使用的原型。
//! Archetypes applied when a sulfur cube swallows an item.

use crate::{
    enchantment::{AttributeOperation, FloatProvider, HolderSet},
    variant::SoundRef,
};

/// 一条临时属性修饰。 / A transient attribute modifier.
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub attribute: i32,
    pub id: String,
    pub amount: f64,
    pub operation: AttributeOperation,
}

/// 吞下可爆炸物品后的引信和爆炸参数。 / Fuse and explosion settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Explosion {
    pub power: i32,
    pub causes_fire: bool,
    pub fuse: i32,
}

/// 接触时用立方怪的随机源取伤害值。 / Contact damage sampled with the cube's random.
#[derive(Debug, Clone, PartialEq)]
pub struct Contact {
    pub damage_type: String,
    pub amount: FloatProvider,
    pub attribute_to_source: bool,
}

/// 硫磺立方体受击和推动时的音效。 / Sulfur cube hit and push sounds.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundSettings {
    pub hit_sound: SoundRef,
    pub push_sound: SoundRef,
    pub push_sound_impulse_threshold: f32,
    pub push_sound_cooldown: f32,
}

/// 同一物品可以同时匹配多条原型。 / An item can match several archetypes.
#[derive(Debug, Clone, PartialEq)]
pub struct Archetype {
    pub items: HolderSet,
    pub modifiers: Vec<Modifier>,
    pub buoyant: bool,
    pub explosion: Option<Explosion>,
    pub contact: Option<Contact>,
    pub horizontal_power: f32,
    pub vertical_power: f32,
    pub sounds: SoundSettings,
}
