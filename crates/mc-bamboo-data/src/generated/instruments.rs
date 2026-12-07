// 这个文件由 mc-bamboo-vanilla 生成，不要手动修改。

/// 一种乐器：声音、吹奏时长（秒）、听得见的范围和每次吹奏的耐久消耗。
/// 下标是 `minecraft:instrument` 的注册表 ID。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InstrumentDef {
    pub name: &'static str,
    /// `sound_event` 的注册表 ID。
    pub sound: u16,
    pub use_duration: f32,
    pub range: f32,
    pub durability_damage: i32,
}

/// `Instruments.bootstrap`，按注册表 ID 排列，不是按注册函数的调用顺序。
pub static INSTRUMENTS: [InstrumentDef; 8] = [
    InstrumentDef { name: "minecraft:admire_goat_horn", sound: 849, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:call_goat_horn", sound: 850, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:dream_goat_horn", sound: 852, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:feel_goat_horn", sound: 848, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:ponder_goat_horn", sound: 845, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:seek_goat_horn", sound: 847, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:sing_goat_horn", sound: 846, use_duration: 7.0, range: 256.0, durability_damage: 0 },
    InstrumentDef { name: "minecraft:yearn_goat_horn", sound: 851, use_duration: 7.0, range: 256.0, durability_damage: 0 },
];

/// 按注册表 ID 取一种乐器。ID 不在表里时是 `None`。
pub fn get(id: i32) -> Option<&'static InstrumentDef> {
    usize::try_from(id).ok().and_then(|id| INSTRUMENTS.get(id))
}
