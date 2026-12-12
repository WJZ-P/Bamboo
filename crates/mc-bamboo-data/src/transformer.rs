//! 当前世界物品使用时的方块转换规则。
//! Block transformations for item use in the current world.

use crate::{enchantment::HolderSet, variant::SoundRef};

/// 依次尝试的转换。 / One entry in the ordered list of transformations.
#[derive(Clone, Debug, PartialEq)]
pub struct Transform {
    pub provider: Provider,
    pub disallowed_faces: u8,
    pub sound: Option<SoundRef>,
    pub particle: i32,
    pub loot: Option<String>,
    pub clicked_face: bool,
    pub update_from_neighbors: bool,
    pub copper_chest: bool,
    pub consume_on_use: bool,
    pub item_damage_per_use: i32,
}

/// 开世界时解析方块 ID，标签到使用时才查。
/// Block ids resolve on open, tags at use time.
#[derive(Clone, Debug, PartialEq)]
pub enum Provider {
    Simple(u32),
    CopyProperties(Box<Provider>),
    RuleBased {
        rules: Vec<(Predicate, Provider)>,
        fallback: Option<Box<Provider>>,
    },
    Weighted {
        entries: Vec<(i32, u32)>,
        total: i32,
    },
    RandomBlock(HolderSet),
}

/// 按当前方块和相邻状态选择规则。 / Tests on the target block and its neighbors.
#[derive(Clone, Debug, PartialEq)]
pub enum Predicate {
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    At([i32; 3], StateTest),
}

/// 单个位置的检查。 / A test at one position.
#[derive(Clone, Debug, PartialEq)]
pub enum StateTest {
    Blocks(HolderSet),
    Fluids(HolderSet),
    Solid,
    Replaceable,
    Unobstructed,
    InsideWorldBounds,
}
