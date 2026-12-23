//! 世界自己发起的方块变化：爆炸、活塞、流体、火、生长、蔓延、树叶消失、形成和消退。
//!
//! 持岛的游戏层经 [`crate::entity::hooks::BlockHooks::block_change`] 裁定，拒绝时变化不落地。
//! 监听位在 `World::new` 时从 [`crate::entity::hooks::EntityHooks`] 抄进 `World`，
//! 事件点只测这一位；没人听时不构造事件、不改取数顺序。
//!
//! World-driven block changes, vetoed by the island owner through
//! [`crate::entity::hooks::BlockHooks::block_change`]. `World::new` copies the subscription
//! bits once; an event point only tests its bit and builds nothing when nobody listens.

use mc_bamboo_core::{BlockPos, Direction, Vec3};

use crate::{entity::EntityUid, state::BlockState};

/// 岛内方块监听位，与插件事件编号无关。常量掩码只读所选的 64 位字。
/// Island-local bits independent of plugin event IDs. A constant bit selects one 64-bit word.
pub type Mask = u128;

/// 爆炸毁方块。 / Explosion destroying blocks.
pub const EXPLODE: Mask = 1;
/// 活塞推拉。 / Piston moving blocks.
pub const PISTON: Mask = 2;
/// 流体流动。 / Fluid flowing into a cell.
pub const FLOW: Mask = 4;
/// 火烧毁方块。 / Fire burning a block.
pub const BURN: Mask = 8;
/// 火蔓延。 / Fire spreading.
pub const IGNITE: Mask = 16;
/// 原地生长。 / Growth in place or onto the plant's own column.
pub const GROW: Mask = 32;
/// 蔓延到别的格。 / Spread to another cell.
pub const SPREAD: Mask = 64;
/// 树叶消失。 / Leaves decaying.
pub const DECAY: Mask = 128;
/// 形成。 / A block forming.
pub const FORM: Mask = 256;
/// 消退。 / A block fading.
pub const FADE: Mask = 512;
/// 生物或玩家改方块。 / A mob or player changing a block.
pub const ENTITY_CHANGE: Mask = 1 << 10;
/// 骨粉催熟。 / Bone meal growth.
pub const FERTILIZE: Mask = 1 << 11;
/// 耕地湿度。 / Farmland moisture.
pub const MOISTURE: Mask = 1 << 12;
/// 海绵吸水。 / Sponge absorbing water.
pub const SPONGE: Mask = 1 << 13;
/// 炼药锅变化。 / Cauldron changes.
pub const CAULDRON: Mask = 1 << 14;
/// 方块传送（龙蛋）。 / A block teleporting (dragon egg).
pub const TELEPORT: Mask = 1 << 15;
/// 蔓延以外的点火。 / Ignition from sources other than spreading fire.
pub const IGNITE_SOURCE: Mask = 1 << 16;
/// TNT 被点燃。 / TNT priming.
pub const PRIME: Mask = 1 << 17;
/// 树和大型蘑菇长成。 / Trees and huge mushrooms growing.
pub const STRUCTURE: Mask = 1 << 18;
/// 流体原地变高变低或干涸。 / Fluid changing level in place or drying up.
pub const LEVEL: Mask = 1 << 19;
/// 发射器和投掷器发出物品。 / Dispensers and droppers dispensing.
pub const DISPENSE: Mask = 1 << 20;
/// 熔炉消耗燃料。 / Furnaces consuming fuel.
pub const FUEL: Mask = 1 << 21;
/// 熔炉和营火烧好一件。 / Furnaces and campfires finishing a cook.
pub const COOK: Mask = 1 << 22;
/// 酿造台酿好。 / Brewing stands finishing.
pub const BREW: Mask = 1 << 23;
/// 漏斗和投掷器在容器间搬物品。 / Hoppers and droppers moving items between containers.
pub const MOVE: Mask = 1 << 24;
/// 音符盒奏响。 / Note blocks playing.
pub const NOTE: Mask = 1 << 25;
/// 钟被敲响。 / Bells ringing.
pub const BELL: Mask = 1 << 26;
/// 幽匿方块收到游戏事件。 / Sculk blocks accepting game events.
pub const RECEIVE: Mask = 1 << 27;
/// 方块掉经验。 / Blocks dropping experience.
pub const EXP: Mask = 1 << 28;
/// 传送门和末地平台生成。 / Portals and end platforms being built.
pub const PORTAL: Mask = 1 << 29;
/// 破坏方块的掉落物。 / Drops of broken blocks.
pub const DROP: Mask = 1 << 30;
/// 熔炉、营火、酿造台开始烧一件。 / Cooking stations starting an item.
pub const COOK_START: Mask = 1 << 31;
/// 玩家从熔炉拿经验。 / Players taking furnace experience.
pub const EXTRACT: Mask = 1 << 32;
/// 酿造台吃燃料。 / Brewing stands eating fuel.
pub const BREW_FUEL: Mask = 1 << 33;
/// 漏斗和漏斗矿车吸地上的物品。 / Hoppers picking up item entities.
pub const PICKUP: Mask = 1 << 34;
/// 发射器给实体穿装备。 / Dispensers equipping entities.
pub const EQUIP: Mask = 1 << 35;
/// 发射器剪实体。 / Dispensers shearing entities.
pub const SHEAR: Mask = 1 << 36;
/// 合成器合成。 / Crafters crafting.
pub const CRAFT: Mask = 1 << 37;
/// 堆肥桶收物品。 / Composters taking items.
pub const COMPOST: Mask = 1 << 38;
/// 刷怪笼刷怪。 / Spawners spawning.
pub const SPAWNER: Mask = 1 << 39;
/// 信标加效果。 / Beacon effects.
pub const BEACON: Mask = 1 << 40;
/// 宝库和试炼刷怪笼弹奖励。 / Vault and trial spawner loot.
pub const LOOT: Mask = 1 << 41;
/// 宝库换状态。 / Vault state changes.
pub const VAULT: Mask = 1 << 42;
/// 实体监听者收振动。 / Entity listeners accepting vibrations.
pub const ENTITY_RECEIVE: Mask = 1 << 43;
/// 玩家开始挖方块。 / Players starting to dig.
pub const DAMAGE: Mask = 1 << 44;
/// 玩家放弃挖方块。 / Players aborting a dig.
pub const DAMAGE_ABORT: Mask = 1 << 45;
/// 放方块前的能否放置判断。 / Placeability checks.
pub const CAN_BUILD: Mask = 1 << 46;
/// 玩家右键收获方块。 / Players harvesting blocks.
pub const HARVEST: Mask = 1 << 47;
/// 玩家剪实体。 / Players shearing entities.
pub const PLAYER_SHEAR: Mask = 1 << 48;
/// 玩家钓鱼。 / Players fishing.
pub const FISH: Mask = 1 << 49;
/// 只由玩家动作或游戏层串行换维度分发的位：计划刻、方块事件和方块实体刻里不会碰到它们的事件点，
/// 只登记这些时红石缓存照常可用。
///
/// Bits dispatched only from player actions or the game layer's serial dimension change.
/// Scheduled ticks, block events and block entity ticks never reach their event points, so
/// the redstone cache stays usable when only these are registered.
pub const PLAYER_ONLY: Mask = DAMAGE
    | DAMAGE_ABORT
    | HARVEST
    | PLAYER_SHEAR
    | FISH
    | BED_ENTER
    | BED_LEAVE
    | ENTITY_PORTAL
    | ITEM_DAMAGE
    | ITEM_BREAK
    | EXPLOSION_PRIME
    | FLOWER_POT;
/// 玩家上床。 / Players getting into bed.
pub const BED_ENTER: Mask = 1 << 50;
/// 玩家下床。 / Players leaving bed.
pub const BED_LEAVE: Mask = 1 << 51;
/// 实体爆炸开始。 / Entity explosions starting.
pub const EXPLOSION_PRIME: Mask = 1 << 52;
/// 非玩家实体穿传送门。 / Non-player entities using portals.
pub const ENTITY_PORTAL: Mask = 1 << 53;
/// 玩家手上的物品掉耐久。 / Players' held items losing durability.
pub const ITEM_DAMAGE: Mask = 1 << 54;
/// 玩家手上的物品用坏。 / Players' held items breaking.
pub const ITEM_BREAK: Mask = 1 << 55;
/// 漏斗或投掷器查找容器 / Hopper or dropper container search.
pub const SEARCH: Mask = 1 << 56;
/// 打开告示牌编辑器 / Open a sign editor.
pub const OPEN_SIGN: Mask = 1 << 57;
/// 玩家系绳 / Player attaches a lead.
pub const LEASH: Mask = 1 << 58;
/// 玩家解绳 / Player removes a lead.
pub const UNLEASH: Mask = 1 << 59;
/// 压力板与绊线 / Plates and wires.
pub const TRIGGER: Mask = 1 << 60;
/// 玩家更改展示框 / Player edits a frame.
pub const FRAME: Mask = 1 << 61;
/// 命名牌 / Name tag.
pub const NAME: Mask = 1 << 62;
/// 玩家放下实体 / Entity placement.
pub const PLACE_ENTITY: Mask = 1 << 63;
/// 玩家取出或种入盆栽 / Player emptying or planting a pot.
pub const FLOWER_POT: Mask = 1 << 64;

/// 方块是因为什么变的，给插件的变化记录用。
/// Why blocks change, for the record of changes given to plugins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cause {
    /// 方块自己那一套：计划刻、方块事件、方块实体。原因从新旧状态看出来，所以红石缓存重放和真跑
    /// 一遍记得一样；只有不进缓存的地方才能用别的。
    /// The blocks' own workings: scheduled ticks, block events and block entities. The cause is told
    /// from the states, so a redstone cache replay records the same as a real run. The others are
    /// only for places the cache never covers.
    #[default]
    Blocks,
    Player,
    /// 没了依托掉下来。[`Self::Blocks`] 里不用说，看得出来。
    /// Lost its support. Needs no saying within [`Self::Blocks`], where it can be told.
    Drop,
    Fluid,
    Fire,
    Explosion,
    Entity,
    /// 随机刻。 / Random ticks.
    Growth,
    Plugin,
    Command,
    /// 监听器不许，写回原样：记过的一笔勾销。
    /// A listener refused and the old state is written back, which cancels the record.
    Undo,
}

/// 是谁改的。 / Who changes blocks.
#[derive(Clone, Copy, Debug, Default)]
pub enum Who {
    /// 还是现在这一个 / The current one stays.
    Same,
    /// 没有人 / Nobody.
    #[default]
    Nobody,
    /// 这个实体或玩家 / This entity or player.
    Is(crate::entity::hooks::Subject),
}

/// 原因和是谁。 / The cause and who did it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Blame {
    /// 原因 / Cause.
    pub cause: Cause,
    /// 是谁 / Who.
    pub actor: Who,
}

/// 展示框动作 / Item frame action.
#[derive(Clone, Copy)]
pub enum FrameAction {
    /// 放入 / Insert.
    Insert,
    /// 旋转 / Rotate.
    Rotate,
    /// 打落 / Remove.
    Remove,
}

/// 炼药锅变化的原因，编号和 ABI 的 `CAULDRON_*` 一致。
/// Why a cauldron changes; values match the ABI's `CAULDRON_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CauldronReason {
    /// 用桶舀走 / Scooped with a bucket.
    BucketFill = 0,
    /// 倒桶 / Emptied a bucket into it.
    BucketEmpty = 1,
    /// 装水瓶 / Filled a bottle.
    BottleFill = 2,
    /// 倒水瓶 / Poured a water bottle.
    BottleEmpty = 3,
    /// 洗旗帜 / Washed a banner.
    BannerWash = 4,
    /// 洗染色物品 / Washed a dyed item.
    ArmorWash = 5,
    /// 洗潜影盒 / Washed a shulker box.
    ShulkerWash = 6,
    /// 着火的实体灭火 / A burning entity was extinguished.
    Extinguish = 7,
    /// 雨、雪或滴水石锥 / Rain, snow or dripstone.
    NaturalFill = 8,
}

/// 蔓延以外的点火原因，编号和 ABI 的 `IGNITE_*` 一致。
/// Why a block is ignited other than by spreading fire; values match the ABI's `IGNITE_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum IgniteCause {
    /// 闪电 / Lightning.
    Lightning = 0,
    /// 爆炸放火 / An explosion's fire.
    Explosion = 1,
    /// 小火球 / A small fireball.
    Fireball = 2,
    /// 末影水晶 / An end crystal.
    EnderCrystal = 3,
    /// 玩家用打火石 / A player's flint and steel.
    FlintAndSteel = 4,
    /// 玩家用火焰弹 / A player's fire charge.
    FireCharge = 5,
    /// 发射器里的打火石 / Flint and steel in a dispenser.
    Dispenser = 6,
    /// 着火的弹射物 / A burning projectile.
    Arrow = 7,
}

/// TNT 被点燃的原因，编号和 ABI 的 `PRIME_*` 一致。
/// Why TNT is primed; values match the ABI's `PRIME_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PrimeCause {
    /// 火烧到 / Fire.
    Fire = 0,
    /// 红石信号 / Redstone.
    Redstone = 1,
    /// 玩家用打火石或火焰弹 / A player's flint and steel or fire charge.
    Player = 2,
    /// 爆炸 / An explosion.
    Explosion = 3,
    /// 着火的弹射物 / A burning projectile.
    Projectile = 4,
    /// 发射器里的打火石 / Flint and steel in a dispenser.
    Dispenser = 5,
}

/// 方块掉落的原因，编号和 ABI 的 `DROP_*` 一致。
/// Why a block drops items; values match the ABI's `DROP_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DropCause {
    /// 玩家挖掉 / Mined by a player.
    Player = 0,
    /// 爆炸 / An explosion.
    Explosion = 1,
    /// 实体破坏 / Destroyed by an entity.
    Entity = 2,
    /// 方块逻辑 / Block logic.
    Block = 3,
}

/// 钓鱼事件的状态，编号和 ABI 的 `FISH_*` 一致。
/// Fishing event states, numbered like the ABI's `FISH_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FishState {
    /// 抛竿 / Casting.
    Cast = 0,
    /// 钓到东西 / Caught items.
    CaughtFish = 1,
    /// 钩住实体 / Hooked an entity.
    CaughtEntity = 2,
    /// 浮漂落在地上 / Bobber on the ground.
    InGround = 3,
    /// 空收 / Reeled in empty.
    ReelIn = 4,
    /// 即将咬钩 / About to bite.
    Bite = 5,
    /// 鱼跑掉 / Missed bite.
    FailedAttempt = 6,
    /// 鱼开始接近浮漂 / Fish approaching the bobber.
    Lured = 7,
}

/// 传送门生成的原因，编号和 ABI 的 `PORTAL_*` 一致。
/// Why a portal is built; values match the ABI's `PORTAL_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PortalReason {
    /// 火点着框架 / Fire lit a frame.
    Fire = 0,
    /// 对面建门 / Paired portal for a traveller.
    NetherPair = 1,
    /// 末地平台 / End platform.
    EndPlatform = 2,
}

/// 烧东西的方块种类，编号和 ABI 的 `COOK_*` 一致。
/// Which cooking block; values match the ABI's `COOK_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CookStation {
    /// 熔炉 / Furnace.
    Furnace = 0,
    /// 高炉 / Blast furnace.
    BlastFurnace = 1,
    /// 烟熏炉 / Smoker.
    Smoker = 2,
    /// 营火 / Campfire.
    Campfire = 3,
    /// 酿造台，只用于开始一轮的事件 / Brewing stand, only for the start event.
    BrewingStand = 4,
}

/// 容器间搬一件物品的两端（Paper 的 `InventoryMoveItemEvent`）。
/// Both ends of moving one item between containers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemMove {
    /// 来源容器所在格 / Source container cell.
    pub from: BlockPos,
    /// 目标容器所在格 / Destination container cell.
    pub to: BlockPos,
    /// 来源是实体容器时的实体 / Source entity container.
    pub from_entity: Option<EntityUid>,
    /// 目标是实体容器时的实体 / Destination entity container.
    pub to_entity: Option<EntityUid>,
    /// 物品编号 / Item id.
    pub item: i32,
    /// 数量 / Count.
    pub count: i32,
    /// 来源发起（送出）为真，目标吸取为假 / True when the source pushes.
    pub source_initiated: bool,
}

/// 一次待定的方块变化。返回拒绝时调用方不写方块。 / A pending block change.
pub enum BlockChange<'a> {
    /// 玩家或生物的死亡掉落算好、生成之前。物品和经验可改，不能拒绝。只看
    /// [`crate::entity::hooks::DROPS`]，没有自己的位。
    /// Death drops of a player or mob, computed but not spawned. Items and experience are
    /// editable; no veto. Gated by [`crate::entity::hooks::DROPS`] rather than a bit here.
    DeathDrops {
        /// 死者 / Who died.
        subject: crate::entity::hooks::Subject,
        /// 致命伤害 / The killing blow.
        source: &'a crate::entity::mob::DamageSource,
        /// 物品 / Items.
        stacks: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
        /// 经验 / Experience.
        experience: &'a mut i32,
    },
    /// `ServerExplosion.interactWithBlocks` 之前。监听方可以删列表里的格，清空等于拒绝。
    /// Before `interactWithBlocks`; listeners may drop positions.
    Explode {
        /// 爆炸中心 / Centre.
        center: Vec3,
        /// 爆炸强度 / Power.
        power: f32,
        /// 直接来源实体 / Direct source entity.
        source: Option<EntityUid>,
        /// 直接来源的实体类型 / Direct source entity type.
        source_type: Option<i32>,
        /// 要破坏的格，按算出的顺序 / Positions in computed order.
        blocks: &'a mut Vec<BlockPos>,
    },
    /// `PistonBaseBlock.moveBlocks` 解析成功之后、改方块之前。
    /// After `PistonStructureResolver.resolve` and before any block moves.
    Piston {
        /// 活塞座 / Piston base.
        pos: BlockPos,
        /// 活塞朝向 / Piston facing.
        direction: Direction,
        /// 伸出为真，粘性活塞往回拉为假 / Extending, or a sticky pull.
        extending: bool,
        /// 被推动的格 / Moved cells.
        moved: &'a [BlockPos],
        /// 被打掉的格 / Destroyed cells.
        destroyed: &'a [BlockPos],
    },
    /// `FlowingFluid.spreadTo` 之前。 / Before `FlowingFluid.spreadTo`.
    Flow {
        /// 流出的格 / Source cell.
        from: BlockPos,
        /// 流入的格 / Target cell.
        to: BlockPos,
        /// 流向 / Direction.
        direction: Direction,
        /// 目标原状态 / Previous target state.
        previous: BlockState,
        /// 流入后的流体方块 / Proposed fluid block.
        proposed: BlockState,
    },
    /// `FlowingFluid.tick` 里非源头的流体原地改高度或干涸（Paper 的 `FluidLevelChangeEvent`）。
    ///
    /// A non-source fluid rewriting its own cell in `FlowingFluid.tick`.
    Level {
        /// 流体格 / Fluid cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 新的流体方块或空气 / New fluid block or air.
        proposed: BlockState,
    },
    /// `FireBlock.checkBurnOut` 烧掉一格。 / Fire burning a neighbour.
    Burn {
        /// 火所在格 / Fire cell.
        fire: BlockPos,
        /// 被烧的格 / Burning cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 换成的火或空气 / Fire or air.
        proposed: BlockState,
    },
    /// `FireBlock.tick` 往外点火，或者 `LavaFluid.randomTick` 点火。
    /// Fire spreading to an air cell, or lava igniting one.
    Ignite {
        /// 火或岩浆所在格 / Fire or lava cell.
        fire: BlockPos,
        /// 新火的格 / Target cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 新火 / Fire state.
        proposed: BlockState,
    },
    /// 随机刻生长。 / Random tick growth.
    Grow {
        /// 变化的格 / Cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
    },
    /// 蔓延到别的格。 / Spread from one cell to another.
    Spread {
        /// 来源格 / Source cell.
        source: BlockPos,
        /// 目标格 / Target cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
    },
    /// `LeavesBlock.randomTick` 消失之前。 / Leaves about to decay.
    Decay {
        /// 树叶格 / Leaves cell.
        pos: BlockPos,
        /// 树叶状态 / Leaves state.
        state: BlockState,
    },
    /// 天气、流体、环境或实体让方块形成（雪傀儡、冰霜行者是 Paper 的 `EntityBlockFormEvent`）。
    /// A block forming from weather, fluids, surroundings or an entity.
    Form {
        /// 变化的格 / Cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
        /// 造成形成的实体 / Forming entity.
        entity: Option<EntityUid>,
    },
    /// 方块融化、干涸或消退。 / A block melting, drying or fading.
    Fade {
        /// 变化的格 / Cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
    },
    /// 生物或玩家改动一格（Paper 的 `EntityChangeBlockEvent`）。
    /// A mob or player changing one cell (`EntityChangeBlockEvent`).
    EntityChange {
        /// 实体 / Entity.
        entity: EntityUid,
        /// 变化的格 / Cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
    },
    /// 骨粉催熟改动了这些格之后。世界里已经是新状态，被拒绝或删掉的格由调用方写回。
    /// After bone meal changed these cells; the caller restores vetoed or dropped cells.
    Fertilize {
        /// 用骨粉的玩家，发射器为空 / Player, `None` for a dispenser.
        player: Option<EntityUid>,
        /// 施骨粉的格 / Fertilized cell.
        pos: BlockPos,
        /// 改动的格，按第一次写入的顺序 / Changed cells in first-write order.
        cells: &'a mut Vec<BlockPos>,
    },
    /// 树或大型蘑菇长成之后（Paper 的 `StructureGrowEvent`），格是这次写过的，按第一次写入的顺序。
    ///
    /// After a tree or huge mushroom grew (`StructureGrowEvent`): the cells written, in
    /// first-write order.
    Structure {
        /// 骨粉催的为 `Some`，里面是用骨粉的玩家 / `Some` for bone meal, holding the player.
        bone_meal: Option<Option<EntityUid>>,
        /// 树苗、蘑菇或菌所在格 / Sapling, mushroom or fungus cell.
        pos: BlockPos,
        /// 长之前的树苗、蘑菇或菌 / The sapling, mushroom or fungus before growing.
        previous: BlockState,
        /// 写过的格 / Written cells.
        cells: &'a mut Vec<BlockPos>,
    },
    /// `FarmBlock.randomTick` 改湿度之前。 / Before farmland moisture changes.
    Moisture {
        /// 耕地格 / Farmland cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
    },
    /// 海绵吸水之前，列表是要吸干的格，按搜索顺序。
    /// Before a sponge drains the listed cells, in search order.
    Sponge {
        /// 海绵格 / Sponge cell.
        pos: BlockPos,
        /// 要吸干的格 / Cells to drain.
        cells: &'a mut Vec<BlockPos>,
    },
    /// 炼药锅变化之前。 / Before a cauldron changes.
    Cauldron {
        /// 相关实体或玩家 / Entity or player involved.
        entity: Option<EntityUid>,
        /// 炼药锅格 / Cauldron cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
        /// 原因 / Reason.
        reason: CauldronReason,
    },
    /// 蔓延以外的点火之前（Paper 的 `BlockIgniteEvent`）。
    /// Before an ignition other than spreading fire (`BlockIgniteEvent`).
    IgniteBy {
        /// 点火的实体、玩家或弹射物的主人 / Igniting entity, player or projectile owner.
        entity: Option<EntityUid>,
        /// 被点着的格 / Ignited cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 火，或点着的营火、蜡烛 / Fire, or the lit campfire or candle.
        proposed: BlockState,
        /// 原因 / Cause.
        cause: IgniteCause,
    },
    /// TNT 被点燃之前（Paper 的 `TNTPrimeEvent`）。 / Before TNT is primed (`TNTPrimeEvent`).
    Prime {
        /// 点燃的实体、玩家或弹射物的主人 / Priming entity, player or projectile owner.
        entity: Option<EntityUid>,
        /// TNT 格 / TNT cell.
        pos: BlockPos,
        /// 原因 / Cause.
        cause: PrimeCause,
    },
    /// 发射器或投掷器发出物品之前（Paper 的 `BlockDispenseEvent`）。
    /// Before a dispenser or dropper dispenses (`BlockDispenseEvent`).
    Dispense {
        /// 发射器格 / Dispenser cell.
        pos: BlockPos,
        /// 选中的格子 / Chosen slot.
        slot: u8,
        /// 物品编号 / Item id.
        item: i32,
        /// 格子里的数量 / Count in the slot.
        count: i32,
        /// 朝向 / Facing.
        direction: mc_bamboo_core::Direction,
        /// 投掷器 / A dropper.
        dropper: bool,
    },
    /// 熔炉点火消耗燃料之前，燃烧刻数可改（Paper 的 `FurnaceBurnEvent`）。
    /// Before a furnace consumes fuel; the burn ticks are editable.
    FurnaceBurn {
        /// 熔炉格 / Furnace cell.
        pos: BlockPos,
        /// 燃料物品编号 / Fuel item id.
        fuel: i32,
        /// 燃烧刻数 / Burn ticks.
        burn_time: &'a mut i32,
        /// 炉子种类 / Station.
        station: CookStation,
    },
    /// 熔炉或营火烧好一件之前（Paper 的 `FurnaceSmeltEvent`、`BlockCookEvent`）。
    /// Before a furnace or campfire finishes a cook.
    Cook {
        /// 炉子或营火格 / Station cell.
        pos: BlockPos,
        /// 原料物品编号 / Ingredient item id.
        source: i32,
        /// 产物物品编号 / Result item id.
        result: i32,
        /// 产物数量 / Result count.
        count: i32,
        /// 炉子种类 / Station.
        station: CookStation,
        /// 营火的格子 / Campfire slot.
        slot: u8,
    },
    /// 酿造台酿好之前（Paper 的 `BrewEvent`）。 / Before a brewing stand finishes.
    Brew {
        /// 酿造台格 / Brewing stand cell.
        pos: BlockPos,
        /// 材料物品编号 / Ingredient item id.
        ingredient: i32,
        /// 剩余燃料次数 / Remaining fuel uses.
        fuel: i32,
    },
    /// 漏斗或投掷器在容器间搬一件物品之前。 / Before an item moves between containers.
    Move(ItemMove),
    /// 压力板或绊线候选 / Plate or wire candidate.
    Trigger {
        /// 触发者 / Actor.
        entity: EntityUid,
        /// 位置 / Position.
        pos: BlockPos,
        /// 当前状态 / Current state.
        state: BlockState,
    },
    /// 放置实体 / Place an entity.
    PlaceEntity {
        /// 玩家 / Player.
        player: EntityUid,
        /// 目标位置 / Proposed location.
        at: Vec3,
        /// 实体类型 / Entity type.
        entity_type: i32,
    },
    /// 展示框操作 / Frame edit.
    Frame {
        /// 玩家 / Player.
        player: EntityUid,
        /// 展示框 / Frame.
        frame: EntityUid,
        /// 位置 / Position.
        pos: BlockPos,
        /// 物品 / Item.
        item_id: i32,
        /// 操作 / Action.
        action: FrameAction,
    },
    /// 命名牌 / Name tag.
    Name {
        /// 玩家 / Player.
        player: EntityUid,
        /// 目标 / Target.
        entity: EntityUid,
        /// 位置 / Position.
        at: Vec3,
        /// 名字 / Name.
        name: &'a mc_bamboo_nbt::Tag,
    },
    /// 牵引关系变更 / Leash change.
    Leash {
        /// 玩家 / Player.
        player: EntityUid,
        /// 被牵引实体 / Leashed entity.
        entity: EntityUid,
        /// 系上时为新牵引者，解开时为原牵引者 / New holder on attach, old on detach.
        holder: EntityUid,
        /// 交互位置 / Interaction position.
        at: Vec3,
        /// 系上或转移 / Attach or transfer.
        attach: bool,
    },
    /// 登记告示牌编辑者之前 / Before authorizing a sign editor.
    OpenSign {
        /// 玩家 / Player.
        player: EntityUid,
        /// 告示牌坐标 / Sign position.
        pos: BlockPos,
        /// 是否为正面 / Whether editing the front.
        front: bool,
    },
    /// 查找容器后，开始搬运前。 / After lookup, before transfer.
    Search {
        /// 发起格 / Initiator cell.
        origin: BlockPos,
        /// 查找格 / Searched cell.
        target: BlockPos,
        /// 漏斗矿车 / Hopper minecart.
        cart: Option<EntityUid>,
        /// 命中的容器实体 / Selected entity container.
        container: Option<EntityUid>,
        /// 命中容器 / A container was found.
        found: bool,
        /// 吸取 / Pull.
        pull: bool,
        /// 投掷器 / Dropper.
        dropper: bool,
    },
    /// 龙蛋传送之前。 / Before a dragon egg teleports.
    Teleport {
        /// 原位置 / Origin.
        from: BlockPos,
        /// 目标位置 / Destination.
        to: BlockPos,
        /// 方块状态 / Block state.
        state: BlockState,
    },
    /// 音符盒排下奏响的方块事件之前（Paper 的 `NotePlayEvent`）。
    /// Before a note block queues its play event.
    NotePlay {
        /// 敲或右键的玩家，红石为空 / Player, `None` for redstone.
        player: Option<EntityUid>,
        /// 音符盒格 / Note block cell.
        pos: BlockPos,
        /// 乐器序号 / Instrument ordinal.
        instrument: u8,
        /// 音高 / Note.
        note: u8,
    },
    /// 钟被敲响之前（Paper 的 `BellRingEvent`）。 / Before a bell rings.
    BellRing {
        /// 敲钟的实体 / Ringing entity.
        entity: Option<EntityUid>,
        /// 钟格 / Bell cell.
        pos: BlockPos,
        /// 敲击方向 / Hit direction.
        direction: Direction,
    },
    /// 幽匿方块收下一个游戏事件之前（Paper 的 `BlockReceiveGameEvent` 的子集）。
    /// Before a sculk block accepts a game event.
    GameEvent {
        /// 事件来源实体或玩家 / Source entity or player.
        entity: Option<EntityUid>,
        /// 收事件的方块 / Receiving block.
        pos: BlockPos,
        /// 游戏事件 / Game event.
        event: crate::game_event::GameEvent,
        /// 事件源坐标 / Event source position.
        source: mc_bamboo_core::Vec3,
    },
    /// 方块掉经验之前，可以改经验值（Paper 的 `BlockExpEvent`），不能拒绝。
    /// Before a block drops experience; the amount may be edited, never vetoed.
    Exp {
        /// 被破坏的格 / Broken cell.
        pos: BlockPos,
        /// 被破坏的方块 / Broken block.
        state: BlockState,
        /// 经验值 / Experience.
        experience: &'a mut i32,
    },
    /// 被破坏的方块算出掉落物之后、生成物品实体之前（Paper 的 `BlockDropItemEvent`），
    /// 监听方可以改或清空 `items`，不能拒绝。
    ///
    /// After a broken block computes its drops and before they spawn; listeners may edit or
    /// clear `items` but not veto.
    Drop {
        /// 挖掉方块的玩家，或爆炸背后的玩家 / Mining player, or the player behind a blast.
        player: Option<EntityUid>,
        /// 破坏方块的实体或爆炸的直接来源 / Breaking entity or blast source.
        entity: Option<EntityUid>,
        /// 被破坏的格 / Broken cell.
        pos: BlockPos,
        /// 被破坏的方块 / Broken block.
        state: BlockState,
        /// 原因 / Cause.
        cause: DropCause,
        /// 掉落物，按生成顺序 / Drops in spawn order.
        items: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 熔炉、营火、酿造台开始烧一件、定下总时长之前，监听方可以改 `total`，不能拒绝。
    ///
    /// Before a cooking station fixes the total ticks of its next item; listeners may edit
    /// `total` but not veto.
    CookStart {
        /// 方块格 / Block cell.
        pos: BlockPos,
        /// 种类 / Station.
        station: CookStation,
        /// 原料或材料物品编号 / Input or ingredient item id.
        item: i32,
        /// 总刻数 / Total ticks.
        total: &'a mut i32,
    },
    /// 玩家从熔炉取出成品、生成经验球之前，监听方可以改 `experience`，不能拒绝。
    ///
    /// Before orbs spawn for a player taking furnace output; listeners may edit `experience`.
    Extract {
        /// 取出的玩家 / Taking player.
        player: EntityUid,
        /// 炉子格 / Furnace cell.
        pos: BlockPos,
        /// 炉子种类 / Station.
        station: CookStation,
        /// 经验 / Experience.
        experience: &'a mut i32,
    },
    /// 酿造台吃一个燃料之前，监听方可以改 `uses` 或拒绝。
    /// Before a brewing stand eats a fuel item; listeners may edit `uses` or veto.
    BrewFuel {
        /// 酿造台 / Brewing stand.
        pos: BlockPos,
        /// 燃料物品编号 / Fuel item id.
        fuel: i32,
        /// 补上的次数 / Refilled uses.
        uses: &'a mut i32,
    },
    /// 漏斗或漏斗矿车吸地上的物品实体之前（Paper 的 `InventoryPickupItemEvent`）。
    /// Before a hopper or hopper minecart absorbs an item entity.
    Pickup {
        /// 漏斗格，漏斗矿车是它所在的格 / Hopper cell, or the minecart's cell.
        pos: BlockPos,
        /// 漏斗矿车，方块漏斗为空 / Hopper minecart; `None` for a hopper block.
        cart: Option<EntityUid>,
        /// 地上的物品实体 / The item entity.
        item_entity: EntityUid,
        /// 物品编号 / Item id.
        item: i32,
        /// 地上这一堆的数量 / Ground stack count.
        count: i32,
    },
    /// 发射器给实体穿装备之前（Paper 的 `BlockDispenseArmorEvent`）。
    /// Before a dispenser equips an entity.
    Equip {
        /// 发射器 / Dispenser.
        pos: BlockPos,
        /// 目标实体 / Target entity.
        entity: EntityUid,
        /// 物品编号 / Item id.
        item: i32,
        /// 装备栏位 / Equipment slot.
        slot: u8,
    },
    /// 发射器剪实体之前（Paper 的 `BlockShearEntityEvent`）。监听方可以改或清空 `drops`。
    /// Before a dispenser shears an entity; listeners may edit or clear `drops`.
    Shear {
        /// 发射器 / Dispenser.
        pos: BlockPos,
        /// 目标实体 / Target entity.
        entity: EntityUid,
        /// 剪刀物品编号 / Shears item id.
        tool: i32,
        /// 要掉的东西 / What the cut drops.
        drops: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 玩家抛竿或收竿结算之前（Paper 的 `PlayerFishEvent`）。钓到东西时监听方可以改或清空
    /// `items`；别的状态下 `items` 是空的，改了也不用。
    ///
    /// Before a player casts or settles a reel-in. On a catch listeners may edit or clear
    /// `items`; in other states it is empty and ignored.
    Fish {
        /// 钓鱼的玩家 / Fishing player.
        player: EntityUid,
        /// 浮漂，抛竿时没有 / Bobber; none when casting.
        hook: Option<EntityUid>,
        /// 钩住的实体 / Hooked entity.
        caught: Option<EntityUid>,
        /// 玩家所在 / Player position.
        at: Vec3,
        /// 状态，见 [`FishState`] / State, see [`FishState`].
        state: FishState,
        /// 用的手 / Hand used.
        hand: mc_bamboo_core::Hand,
        /// 钓到的东西 / Caught items.
        items: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 非玩家实体穿传送门离开之前（Paper 的 `EntityPortalEvent`），由游戏层的串行换维度流程问。
    /// Before a non-player entity leaves through a portal, asked by the game layer.
    EntityPortal {
        /// 穿门的实体 / Travelling entity.
        entity: EntityUid,
        /// 实体类型 / Entity type.
        entity_type: i32,
        /// 实体现在的位置 / Current position.
        at: Vec3,
        /// 目标维度编号（游戏层的维度序号） / Target dimension index from the game layer.
        to: u32,
        /// 传送门种类，ABI 的 `PORTAL_*` / Portal kind, ABI `PORTAL_*`.
        portal: u8,
    },
    /// 玩家手上的物品掉耐久之前（Paper 的 `PlayerItemDamageEvent`），`damage` 是附魔算过的
    /// 扣减量，监听方可以改。
    /// Before a player's held item loses durability; listeners may edit `damage`.
    ItemDamage {
        /// 玩家 / Player.
        player: EntityUid,
        /// 玩家脚下 / Player position.
        at: Vec3,
        /// 物品 / Item.
        item: i32,
        /// 哪只手 / Hand.
        hand: mc_bamboo_core::Hand,
        /// 附魔前的扣减量 / Loss before enchantments.
        original: i32,
        /// 附魔后的扣减量 / Loss after enchantments.
        damage: &'a mut i32,
    },
    /// 玩家手上的物品用坏了（Paper 的 `PlayerItemBreakEvent`），只通知。
    /// A player's held item broke; notice only.
    ItemBreak {
        /// 玩家 / Player.
        player: EntityUid,
        /// 玩家脚下 / Player position.
        at: Vec3,
        /// 物品 / Item.
        item: i32,
        /// 哪只手 / Hand.
        hand: mc_bamboo_core::Hand,
    },
    /// 实体引发的爆炸开始之前（Paper 的 `ExplosionPrimeEvent`）。
    /// Before an entity's explosion starts.
    ExplosionPrime {
        /// 爆炸的实体 / Exploding entity.
        source: EntityUid,
        /// 实体类型 / Entity type.
        source_type: i32,
        /// 爆炸中心 / Centre.
        center: Vec3,
        /// 爆炸强度 / Power.
        power: f32,
        /// 是否放火 / Whether it sets fire.
        fire: bool,
    },
    /// 玩家右键床、官方算完能不能睡之后（Paper 的 `PlayerBedEnterEvent`）。`sleeps` 是 0 或 1，
    /// 监听方可以改；`problem` 是官方的失败原因。
    ///
    /// After a bed click computes whether the player may sleep; listeners may edit `sleeps`
    /// (0 or 1). `problem` is vanilla's reason.
    BedEnter {
        /// 上床的玩家 / Player.
        player: EntityUid,
        /// 床头 / Bed head.
        pos: BlockPos,
        /// 官方结果，`None` 是能睡 / Vanilla result, `None` when sleep is possible.
        problem: Option<crate::level::BedProblem>,
        /// 能不能睡 / Whether the player sleeps.
        sleeps: &'a mut i32,
    },
    /// 睡着的玩家离开床之前（Paper 的 `PlayerBedLeaveEvent`），只通知。
    /// Before a sleeping player leaves the bed; notice only.
    BedLeave {
        /// 下床的玩家 / Player.
        player: EntityUid,
        /// 床头 / Bed head.
        pos: BlockPos,
        /// 强制叫醒 / Forced wake.
        forced: bool,
    },
    /// 玩家剪实体之前（Paper 的 `PlayerShearEntityEvent`）。监听方可以改或清空 `drops`。
    /// Before a player shears an entity; listeners may edit or clear `drops`.
    PlayerShear {
        /// 剪的玩家 / Shearing player.
        player: EntityUid,
        /// 目标实体 / Target entity.
        entity: EntityUid,
        /// 实体所在 / Entity position.
        at: Vec3,
        /// 剪刀物品编号 / Shears item id.
        tool: i32,
        /// 用的手 / Hand used.
        hand: mc_bamboo_core::Hand,
        /// 要掉的东西 / What the cut drops.
        drops: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 合成器算出成品之后、吐出之前，监听方可以拒绝或改写成品（Paper 的 `CrafterCraftEvent`）。
    /// After a crafter assembles and before it ejects; listeners may veto or rewrite the result.
    Craft {
        /// 合成器 / Crafter.
        pos: BlockPos,
        /// 成品，零或一堆 / The result, zero or one stack.
        result: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 堆肥桶抽完层数、写入之前，监听方可以改层数或拒绝（Paper 的 `CompostItemEvent`）。
    /// After a composter rolls its layers and before it writes; listeners may edit or veto.
    Compost {
        /// 放物品的玩家，漏斗为空 / Composting player; `None` for a hopper.
        player: Option<EntityUid>,
        /// 堆肥桶 / Composter.
        pos: BlockPos,
        /// 物品编号 / Item id.
        item: i32,
        /// 要加的层数 / Layers to add.
        layers: &'a mut i32,
    },
    /// 生存或冒险模式的玩家开始挖一格、算出第一下的进度之后（Paper 的 `BlockDamageEvent`）。
    /// 监听方可以拒绝（不开始挖），或改 `insta_break`（0 或 1）决定当场挖掉与否。
    ///
    /// After a survival or adventure player starts digging and the first hit's progress is
    /// known; listeners may refuse, or set `insta_break` (0 or 1) to break it at once or not.
    Damage {
        /// 挖方块的玩家 / Digging player.
        player: EntityUid,
        /// 被挖的格 / Dug cell.
        pos: BlockPos,
        /// 方块状态 / Block state.
        state: BlockState,
        /// 点到的面 / Clicked face.
        face: Direction,
        /// 主手物品 / Main-hand item.
        item: i32,
        /// 是否当场挖掉，0 或 1 / Whether it breaks at once, 0 or 1.
        insta_break: &'a mut i32,
    },
    /// 方块物品放方块、算出要放的状态和官方的能否放置之后（Paper 的 `BlockCanBuildEvent`）。
    /// 监听方可以改 `buildable`（0 或 1），不能拒绝。
    ///
    /// After a block item computes the state and vanilla's placeability; listeners may set
    /// `buildable` (0 or 1) but not veto.
    CanBuild {
        /// 放方块的玩家，发射器为 `None` / Placing player; `None` for a dispenser.
        player: Option<EntityUid>,
        /// 要放的格 / Target cell.
        pos: BlockPos,
        /// 要放的状态 / State to place.
        state: BlockState,
        /// 能否放置，0 或 1 / Placeability, 0 or 1.
        buildable: &'a mut i32,
    },
    /// 玩家右键收获（甜浆果、发光浆果、剪蜂巢的蜜脾），算出收获物之后、掉出来之前
    /// （Paper 的 `PlayerHarvestBlockEvent`）。监听方可以改或清空 `items`，也可以拒绝。
    ///
    /// A player's harvest after the items are computed and before they drop; listeners may
    /// edit or clear `items`, or refuse.
    Harvest {
        /// 收获的玩家 / Harvesting player.
        player: EntityUid,
        /// 被收获的格 / Harvested cell.
        pos: BlockPos,
        /// 收获前的状态 / State before the harvest.
        state: BlockState,
        /// 用的手 / Hand used.
        hand: mc_bamboo_core::Hand,
        /// 收获物 / Harvested items.
        items: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 玩家挖到一半放弃（Paper 的 `BlockDamageAbortEvent`），不能拒绝。
    /// A player aborted digging; not vetoable.
    DamageAbort {
        /// 挖方块的玩家 / Digging player.
        player: EntityUid,
        /// 放弃的格 / Aborted cell.
        pos: BlockPos,
        /// 方块状态 / Block state.
        state: BlockState,
        /// 主手物品 / Main-hand item.
        item: i32,
    },
    /// 监守者、悦灵这类实体监听者记下一次振动候选之前（实体侧的 `BlockReceiveGameEvent`）。
    /// Before an entity listener records a vibration candidate.
    EntityGameEvent {
        /// 收振动的实体 / Listening entity.
        entity: EntityUid,
        /// 发出事件的实体 / Source entity.
        source_entity: Option<EntityUid>,
        /// 游戏事件 / Game event.
        event: crate::game_event::GameEvent,
        /// 事件源坐标 / Event source position.
        source: Vec3,
    },
    /// 刷怪笼或试炼刷怪笼刷出一只、放进世界之前（Paper 的 `SpawnerSpawnEvent`、
    /// `TrialSpawnerSpawnEvent`）。
    /// Before a spawner or trial spawner adds a mob it built.
    SpawnerSpawn {
        /// 刷怪笼格 / Spawner cell.
        pos: BlockPos,
        /// 刚构造的生物 / The built mob.
        entity: EntityUid,
        /// 实体类型 / Entity type.
        entity_type: i32,
        /// 落点 / Spawn location.
        at: Vec3,
        /// 试炼刷怪笼 / Trial spawner.
        trial: bool,
    },
    /// 信标给一个玩家加一种效果之前（Paper 的 `BeaconEffectEvent`）。
    /// Before a beacon gives one player one effect.
    BeaconEffect {
        /// 玩家 / Player.
        player: EntityUid,
        /// 信标 / Beacon.
        pos: BlockPos,
        /// 效果编号 / Effect id.
        effect: i32,
        /// 等级减一 / Amplifier.
        amplifier: i32,
        /// 持续刻数 / Duration.
        duration: i32,
        /// 主效果 / Primary effect.
        primary: bool,
    },
    /// 宝库或试炼刷怪笼弹奖励之前，监听方可以改、清空或拒绝（Paper 的
    /// `BlockDispenseLootEvent`）。
    /// Before a vault or trial spawner dispenses loot; listeners may edit, clear or veto.
    Loot {
        /// 插钥匙的玩家 / Key player.
        player: Option<EntityUid>,
        /// 方块格 / Block cell.
        pos: BlockPos,
        /// 试炼刷怪笼 / Trial spawner.
        trial: bool,
        /// 奖励 / Loot.
        items: &'a mut Vec<mc_bamboo_protocol::item::ItemStack>,
    },
    /// 宝库换状态之前（Paper 的 `VaultChangeStateEvent`）。
    /// Before a vault changes state.
    Vault {
        /// 插钥匙解锁的玩家 / Unlocking player.
        player: Option<EntityUid>,
        /// 宝库 / Vault.
        pos: BlockPos,
        /// 原状态 / Previous state.
        from: crate::state::VaultState,
        /// 新状态 / New state.
        to: crate::state::VaultState,
    },
    /// 传送门或末地平台生成之前（Paper 的 `PortalCreateEvent`）。
    /// Before a portal or the end platform is built.
    Portal {
        /// 造成生成的实体 / Causing entity.
        entity: Option<EntityUid>,
        /// 最小角 / Minimum corner.
        min: BlockPos,
        /// 最大角（含） / Maximum corner, inclusive.
        max: BlockPos,
        /// 原因 / Reason.
        reason: PortalReason,
    },
}

impl BlockChange<'_> {
    /// 这次变化对应的监听位。 / The subscription bit for this change.
    pub const fn bit(&self) -> Mask {
        match self {
            // 问不问由实体事件的位决定。 / Gated by the entity event bit.
            Self::DeathDrops { .. } => 0,
            Self::Explode { .. } => EXPLODE,
            Self::Piston { .. } => PISTON,
            Self::Flow { .. } => FLOW,
            Self::Level { .. } => LEVEL,
            Self::Burn { .. } => BURN,
            Self::Ignite { .. } => IGNITE,
            Self::Grow { .. } => GROW,
            Self::Spread { .. } => SPREAD,
            Self::Decay { .. } => DECAY,
            Self::Form { .. } => FORM,
            Self::Fade { .. } => FADE,
            Self::EntityChange { .. } => ENTITY_CHANGE,
            Self::Fertilize { .. } => FERTILIZE,
            Self::Structure { .. } => STRUCTURE,
            Self::Moisture { .. } => MOISTURE,
            Self::Sponge { .. } => SPONGE,
            Self::Cauldron { .. } => CAULDRON,
            Self::Teleport { .. } => TELEPORT,
            Self::IgniteBy { .. } => IGNITE_SOURCE,
            Self::Prime { .. } => PRIME,
            Self::Dispense { .. } => DISPENSE,
            Self::FurnaceBurn { .. } => FUEL,
            Self::Cook { .. } => COOK,
            Self::Brew { .. } => BREW,
            Self::Leash { attach: true, .. } => LEASH,
            Self::Leash { attach: false, .. } => UNLEASH,
            Self::Move(_) => MOVE,
            Self::Trigger { .. } => TRIGGER,
            Self::Frame { .. } => FRAME,
            Self::Name { .. } => NAME,
            Self::PlaceEntity { .. } => PLACE_ENTITY,
            Self::OpenSign { .. } => OPEN_SIGN,
            Self::Search { .. } => SEARCH,
            Self::NotePlay { .. } => NOTE,
            Self::BellRing { .. } => BELL,
            Self::GameEvent { .. } => RECEIVE,
            Self::Exp { .. } => EXP,
            Self::Drop { .. } => DROP,
            Self::CookStart { .. } => COOK_START,
            Self::Extract { .. } => EXTRACT,
            Self::BrewFuel { .. } => BREW_FUEL,
            Self::Pickup { .. } => PICKUP,
            Self::Equip { .. } => EQUIP,
            Self::Craft { .. } => CRAFT,
            Self::Compost { .. } => COMPOST,
            Self::SpawnerSpawn { .. } => SPAWNER,
            Self::EntityGameEvent { .. } => ENTITY_RECEIVE,
            Self::Damage { .. } => DAMAGE,
            Self::CanBuild { .. } => CAN_BUILD,
            Self::Harvest { .. } => HARVEST,
            Self::DamageAbort { .. } => DAMAGE_ABORT,
            Self::BeaconEffect { .. } => BEACON,
            Self::Loot { .. } => LOOT,
            Self::Vault { .. } => VAULT,
            Self::Shear { .. } => SHEAR,
            Self::PlayerShear { .. } => PLAYER_SHEAR,
            Self::Fish { .. } => FISH,
            Self::BedEnter { .. } => BED_ENTER,
            Self::ExplosionPrime { .. } => EXPLOSION_PRIME,
            Self::EntityPortal { .. } => ENTITY_PORTAL,
            Self::ItemDamage { .. } => ITEM_DAMAGE,
            Self::ItemBreak { .. } => ITEM_BREAK,
            Self::BedLeave { .. } => BED_LEAVE,
            Self::Portal { .. } => PORTAL,
        }
    }

    /// 决定归属的那一格。 / The cell that decides ownership.
    pub fn anchor(&self) -> BlockPos {
        match self {
            Self::DeathDrops { subject, .. } => BlockPos::containing(subject.position),
            Self::Explode { center, .. } => BlockPos::containing(*center),
            Self::Piston { pos, .. } => *pos,
            Self::Flow { to, .. } => *to,
            Self::Burn { pos, .. }
            | Self::Ignite { pos, .. }
            | Self::Grow { pos, .. }
            | Self::Spread { pos, .. }
            | Self::Decay { pos, .. }
            | Self::Form { pos, .. }
            | Self::Fade { pos, .. }
            | Self::EntityChange { pos, .. }
            | Self::Fertilize { pos, .. }
            | Self::Structure { pos, .. }
            | Self::Level { pos, .. }
            | Self::Moisture { pos, .. }
            | Self::Sponge { pos, .. }
            | Self::Cauldron { pos, .. }
            | Self::IgniteBy { pos, .. }
            | Self::Prime { pos, .. }
            | Self::Dispense { pos, .. }
            | Self::FurnaceBurn { pos, .. }
            | Self::Cook { pos, .. }
            | Self::Brew { pos, .. }
            | Self::NotePlay { pos, .. }
            | Self::BellRing { pos, .. }
            | Self::GameEvent { pos, .. }
            | Self::Exp { pos, .. } => *pos,
            Self::Portal { min, .. } => *min,
            Self::Drop { pos, .. }
            | Self::CookStart { pos, .. }
            | Self::Extract { pos, .. }
            | Self::BrewFuel { pos, .. }
            | Self::Pickup { pos, .. }
            | Self::Equip { pos, .. }
            | Self::Craft { pos, .. }
            | Self::Compost { pos, .. }
            | Self::SpawnerSpawn { pos, .. }
            | Self::BeaconEffect { pos, .. }
            | Self::Loot { pos, .. }
            | Self::Vault { pos, .. }
            | Self::Damage { pos, .. }
            | Self::CanBuild { pos, .. }
            | Self::Harvest { pos, .. }
            | Self::DamageAbort { pos, .. }
            | Self::Shear { pos, .. }
            | Self::BedEnter { pos, .. }
            | Self::BedLeave { pos, .. } => *pos,
            Self::Teleport { from, .. } => *from,
            Self::Move(moved) => moved.from,
            Self::Trigger { pos, .. } | Self::Frame { pos, .. } | Self::OpenSign { pos, .. } => {
                *pos
            }
            Self::Search { origin, .. } => *origin,
            Self::EntityGameEvent { source, .. } => BlockPos::containing(*source),
            Self::PlayerShear { at, .. } | Self::Fish { at, .. } => BlockPos::containing(*at),
            Self::ExplosionPrime { center, .. } => BlockPos::containing(*center),
            Self::PlaceEntity { at, .. }
            | Self::Name { at, .. }
            | Self::Leash { at, .. }
            | Self::EntityPortal { at, .. }
            | Self::ItemDamage { at, .. }
            | Self::ItemBreak { at, .. } => BlockPos::containing(*at),
        }
    }
}

impl crate::world::World<'_> {
    #[inline]
    pub(crate) fn refuses_placement(
        &self,
        player: EntityUid,
        entity: &crate::entity::Entity,
    ) -> bool {
        self.watches(PLACE_ENTITY)
            && self.vetoes(BlockChange::PlaceEntity {
                player,
                at: entity.position,
                entity_type: entity.kind.entity_type(),
            })
    }

    #[inline]
    pub(crate) fn vetoes_leash(
        &self,
        player: EntityUid,
        entity: EntityUid,
        holder: EntityUid,
        at: Vec3,
        attach: bool,
    ) -> bool {
        self.watches(if attach { LEASH } else { UNLEASH })
            && self.vetoes(BlockChange::Leash {
                player,
                entity,
                holder,
                at,
                attach,
            })
    }

    /// 音符盒奏响之前问监听方，返回真表示拒绝。 / Ask before a note plays; true vetoes.
    #[inline]
    pub(crate) fn vetoes_note(
        &self,
        player: Option<EntityUid>,
        pos: BlockPos,
        instrument: u8,
        note: u8,
    ) -> bool {
        self.watches(NOTE)
            && self.vetoes(BlockChange::NotePlay {
                player,
                pos,
                instrument,
                note,
            })
    }

    /// 钟被敲响之前问监听方，返回真表示拒绝。 / Ask before a bell rings; true vetoes.
    #[inline]
    pub(crate) fn vetoes_bell(
        &self,
        entity: Option<EntityUid>,
        pos: BlockPos,
        direction: Direction,
    ) -> bool {
        self.watches(BELL)
            && self.vetoes(BlockChange::BellRing {
                entity,
                pos,
                direction,
            })
    }

    /// 幽匿方块收下游戏事件之前问监听方，返回真表示拒绝。
    /// Ask before a sculk block accepts a game event; true vetoes.
    #[inline]
    pub(crate) fn vetoes_game_event(
        &self,
        entity: Option<EntityUid>,
        pos: BlockPos,
        event: crate::game_event::GameEvent,
        source: mc_bamboo_core::Vec3,
    ) -> bool {
        self.watches(RECEIVE)
            && self.vetoes(BlockChange::GameEvent {
                entity,
                pos,
                event,
                source,
            })
    }

    /// 方块掉经验之前让监听方改经验值。这个事件不能拒绝。
    /// Let listeners edit a block's experience drop; this event cannot be vetoed.
    #[inline]
    pub(crate) fn adjust_experience(&self, pos: BlockPos, state: BlockState, experience: &mut i32) {
        if self.watches(EXP) {
            let _ = self.vetoes(BlockChange::Exp {
                pos,
                state,
                experience,
            });
        }
    }

    /// 开始烧一件之前让监听方改总刻数。这个事件不能拒绝；改后的值夹在 1 到 32767。
    ///
    /// Let listeners edit the total ticks of the next item; not vetoable, clamped to 1–32767.
    #[inline]
    pub(crate) fn adjust_cook_start(
        &self,
        pos: BlockPos,
        station: CookStation,
        item: i32,
        total: &mut i32,
    ) {
        if self.watches(COOK_START) {
            let _ = self.vetoes(BlockChange::CookStart {
                pos,
                station,
                item,
                total,
            });
        }
    }

    /// 玩家取出熔炉成品时让监听方改经验。这个事件不能拒绝。
    /// Let listeners edit the experience of a furnace take; not vetoable.
    #[inline]
    pub(crate) fn adjust_extract(
        &self,
        player: EntityUid,
        pos: BlockPos,
        station: CookStation,
        experience: &mut i32,
    ) {
        if self.watches(EXTRACT) {
            let _ = self.vetoes(BlockChange::Extract {
                player,
                pos,
                station,
                experience,
            });
        }
    }

    /// 酿造台吃燃料之前问监听方，监听方可以改补上的次数。返回真表示拒绝。
    /// Ask before a brewing stand eats fuel; listeners may edit the uses. True vetoes.
    #[inline]
    pub(crate) fn vetoes_brew_fuel(&self, pos: BlockPos, fuel: i32, uses: &mut i32) -> bool {
        self.watches(BREW_FUEL) && self.vetoes(BlockChange::BrewFuel { pos, fuel, uses })
    }

    /// 漏斗或漏斗矿车吸地上的物品实体之前问监听方，返回真表示拒绝。热路径：没人听时只测一位。
    ///
    /// Ask before a hopper absorbs an item entity; true vetoes. Hot path: one bit test unheard.
    #[inline]
    pub(crate) fn vetoes_pickup(
        &self,
        pos: BlockPos,
        cart: Option<EntityUid>,
        item_entity: EntityUid,
        stack: &mc_bamboo_protocol::item::ItemStack,
    ) -> bool {
        self.watches(PICKUP)
            && self.vetoes(BlockChange::Pickup {
                pos,
                cart,
                item_entity,
                item: stack.item,
                count: stack.count,
            })
    }

    /// 发射器给实体穿装备之前问监听方，返回真表示拒绝。
    /// Ask before a dispenser equips an entity; true vetoes.
    #[inline]
    pub(crate) fn vetoes_equip(
        &self,
        pos: BlockPos,
        entity: EntityUid,
        item: i32,
        slot: u8,
    ) -> bool {
        self.watches(EQUIP)
            && self.vetoes(BlockChange::Equip {
                pos,
                entity,
                item,
                slot,
            })
    }

    /// 发射器剪实体之前问监听方，返回真表示拒绝；监听方可以改 `drops`。调用方先测 [`SHEAR`] 位。
    /// Ask before a dispenser shears an entity; true vetoes and `drops` may change. The caller
    /// tests [`SHEAR`] first.
    pub(crate) fn vetoes_shear(
        &self,
        pos: BlockPos,
        entity: EntityUid,
        tool: i32,
        drops: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> bool {
        self.vetoes(BlockChange::Shear {
            pos,
            entity,
            tool,
            drops,
        })
    }

    /// 玩家剪实体之前问监听方，返回真表示拒绝；监听方可以改 `drops`。调用方先测
    /// [`PLAYER_SHEAR`] 位。
    ///
    /// Ask before a player shears an entity; true vetoes and `drops` may change. The caller
    /// tests [`PLAYER_SHEAR`] first.
    /// 玩家抛竿或收竿之前问监听方，返回真表示拒绝；钓到东西时监听方可以改 `items`。
    /// 游戏层先测 [`FISH`] 位再调。
    ///
    /// Ask before a player casts or reels in; true vetoes, and on a catch `items` may
    /// change. The game layer tests [`FISH`] first.
    #[allow(clippy::too_many_arguments)]
    pub fn vetoes_fish(
        &self,
        player: EntityUid,
        hook: Option<EntityUid>,
        caught: Option<EntityUid>,
        at: Vec3,
        state: FishState,
        hand: mc_bamboo_core::Hand,
        items: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> bool {
        self.vetoes(BlockChange::Fish {
            player,
            hook,
            caught,
            at,
            state,
            hand,
            items,
        })
    }

    /// 玩家上床前问监听方：返回 `None` 表示拒绝（什么都不发生），否则是改过的失败原因。
    /// 监听方只能把「不是时候」「不安全」改成能睡，或把能睡改成不睡（不提示）。
    /// 没人听时原样返回，只测一位。
    ///
    /// Ask before a player gets into bed: `None` refuses (nothing happens), otherwise the
    /// possibly edited problem. Listeners may only turn "not now" or "not safe" into sleep,
    /// or sleep into a silent refusal. Unheard it returns as is after one bit test.
    pub(crate) fn bed_enter(
        &self,
        player: EntityUid,
        pos: BlockPos,
        problem: Option<crate::level::BedProblem>,
    ) -> Option<Option<crate::level::BedProblem>> {
        use crate::level::BedProblem;
        if !self.watches(BED_ENTER) {
            return Some(problem);
        }
        let mut sleeps = i32::from(problem.is_none());
        if self.vetoes(BlockChange::BedEnter {
            player,
            pos,
            problem,
            sleeps: &mut sleeps,
        }) {
            return None;
        }
        match (problem, sleeps != 0) {
            (None, false) => None,
            (Some(BedProblem::NotPossibleNow | BedProblem::NotSafe), true) => Some(None),
            _ => Some(problem),
        }
    }

    /// 实体爆炸开始前问监听方，返回真表示拒绝：这次爆炸整个不发生，爆炸源的结局由调用方
    /// 照 Paper 处理。只用于在串行世界里决定爆炸的来源（火球、凋灵之首命中，末影水晶和
    /// TNT 矿车受伤）；在自己的实体刻里决定的走 [`crate::entity::hooks::rejects_explosion`]。
    /// 没人听时只测一位。
    ///
    /// Ask before an entity's explosion starts; true refuses the whole blast and the caller
    /// settles the source as Paper does. Only for sources decided in the serial world
    /// (fireball and wither skull hits, end crystal and TNT minecart damage); decisions in the
    /// entity's own tick use [`crate::entity::hooks::rejects_explosion`].
    pub(crate) fn vetoes_explosion_prime(
        &self,
        source: &crate::entity::EntityPublic,
        center: Vec3,
        power: f32,
        fire: bool,
    ) -> bool {
        self.watches(EXPLOSION_PRIME)
            && self.vetoes(BlockChange::ExplosionPrime {
                source: source.uid,
                source_type: source.kind.entity_type(),
                center,
                power,
                fire,
            })
    }

    /// 非玩家实体穿传送门之前问监听方，返回真表示拒绝。游戏层先测 [`ENTITY_PORTAL`] 位再调。
    /// Ask before a non-player entity uses a portal; true refuses. The game layer tests
    /// [`ENTITY_PORTAL`] first.
    pub fn vetoes_entity_portal(
        &self,
        entity: &crate::entity::EntityPublic,
        to: u32,
        portal: u8,
    ) -> bool {
        self.vetoes(BlockChange::EntityPortal {
            entity: entity.uid,
            entity_type: entity.kind.entity_type(),
            at: entity.position,
            to,
            portal,
        })
    }

    /// 玩家手上的物品掉耐久前问监听方：返回真表示拒绝（这次不扣），监听方可以改 `damage`。
    /// 没人听时只测一位。
    ///
    /// Ask before a player's held item loses durability: true refuses (nothing is spent);
    /// listeners may edit `damage`. Unheard it costs one bit test.
    pub(crate) fn vetoes_item_damage(
        &self,
        player: EntityUid,
        at: Vec3,
        item: i32,
        hand: mc_bamboo_core::Hand,
        original: i32,
        damage: &mut i32,
    ) -> bool {
        self.watches(ITEM_DAMAGE)
            && self.vetoes(BlockChange::ItemDamage {
                player,
                at,
                item,
                hand,
                original,
                damage,
            })
    }

    /// 玩家手上的物品用坏之后通知监听方。没人听时只测一位。
    /// Tell listeners a player's held item broke. Unheard it costs one bit test.
    pub(crate) fn tell_item_break(
        &self,
        player: EntityUid,
        at: Vec3,
        item: i32,
        hand: mc_bamboo_core::Hand,
    ) {
        if self.watches(ITEM_BREAK) {
            let _ = self.vetoes(BlockChange::ItemBreak {
                player,
                at,
                item,
                hand,
            });
        }
    }

    /// 玩家下床前通知监听方。游戏层先测 [`BED_LEAVE`] 位再调。
    /// Tell listeners a player leaves the bed. The game layer tests [`BED_LEAVE`] first.
    pub fn bed_leave(&self, player: EntityUid, pos: BlockPos, forced: bool) {
        let _ = self.vetoes(BlockChange::BedLeave {
            player,
            pos,
            forced,
        });
    }

    pub(crate) fn vetoes_player_shear(
        &self,
        player: EntityUid,
        entity: EntityUid,
        at: Vec3,
        tool: i32,
        hand: mc_bamboo_core::Hand,
        drops: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> bool {
        self.vetoes(BlockChange::PlayerShear {
            player,
            entity,
            at,
            tool,
            hand,
            drops,
        })
    }

    /// 合成器吐出成品之前问监听方，监听方可以改写或清空 `result`，多给的放进 `extra`。
    /// 返回真表示拒绝。
    ///
    /// Ask before a crafter ejects its result; listeners may rewrite or clear it, and `extra`
    /// takes whatever they add. True vetoes.
    pub(crate) fn vetoes_craft(
        &self,
        pos: BlockPos,
        result: &mut mc_bamboo_protocol::item::ItemStack,
        extra: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> bool {
        if !self.watches(CRAFT) {
            return false;
        }
        let mut list = vec![std::mem::take(result)];
        let vetoed = self.vetoes(BlockChange::Craft {
            pos,
            result: &mut list,
        });
        let mut list = list.into_iter();
        *result = list
            .next()
            .unwrap_or_else(mc_bamboo_protocol::item::ItemStack::empty);
        extra.extend(list);
        vetoed
    }

    /// 堆肥桶写入层数之前问监听方，监听方可以改 `layers`。返回真表示拒绝。
    /// Ask before a composter writes its layers; listeners may edit them. True vetoes.
    #[inline]
    pub(crate) fn vetoes_compost(
        &self,
        player: Option<EntityUid>,
        pos: BlockPos,
        item: i32,
        layers: &mut i32,
    ) -> bool {
        self.watches(COMPOST)
            && self.vetoes(BlockChange::Compost {
                player,
                pos,
                item,
                layers,
            })
    }

    /// 玩家开始挖一格时问监听方，返回真表示拒绝；监听方可以改 `insta_break`（0 或 1）。
    /// 游戏层的挖掘逻辑调用；先用 [`Self::watches`] 测 [`DAMAGE`] 位。
    ///
    /// Ask when a player starts digging; true vetoes, and listeners may set `insta_break`
    /// (0 or 1). Called by the game layer's mining after testing [`DAMAGE`].
    pub fn vetoes_damage(
        &self,
        player: EntityUid,
        pos: BlockPos,
        state: BlockState,
        face: Direction,
        item: i32,
        insta_break: &mut i32,
    ) -> bool {
        self.vetoes(BlockChange::Damage {
            player,
            pos,
            state,
            face,
            item,
            insta_break,
        })
    }

    /// 方块物品放方块前让监听方改能否放置；没人听时原样返回，只测一位。
    /// Let listeners override placeability; unheard it returns as is after one bit test.
    #[inline]
    pub(crate) fn can_build(
        &self,
        player: Option<EntityUid>,
        pos: BlockPos,
        state: BlockState,
        buildable: bool,
    ) -> bool {
        if !self.watches(CAN_BUILD) {
            return buildable;
        }
        let mut value = i32::from(buildable);
        let _ = self.vetoes(BlockChange::CanBuild {
            player,
            pos,
            state,
            buildable: &mut value,
        });
        value != 0
    }

    /// 玩家右键收获、收获物掉出来之前问监听方，返回真表示拒绝；监听方可以改 `items`。
    /// Ask before a player's harvest drops; true vetoes, and listeners may edit `items`.
    #[inline]
    pub(crate) fn vetoes_harvest(
        &self,
        player: EntityUid,
        pos: BlockPos,
        state: BlockState,
        hand: mc_bamboo_core::Hand,
        items: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> bool {
        self.watches(HARVEST)
            && self.vetoes(BlockChange::Harvest {
                player,
                pos,
                state,
                hand,
                items,
            })
    }

    /// 玩家放弃挖一格之后告诉监听方。游戏层先测 [`DAMAGE_ABORT`] 位。
    /// Tell listeners a player aborted digging; the game layer tests [`DAMAGE_ABORT`] first.
    pub fn note_damage_abort(
        &self,
        player: EntityUid,
        pos: BlockPos,
        state: BlockState,
        item: i32,
    ) {
        let _ = self.vetoes(BlockChange::DamageAbort {
            player,
            pos,
            state,
            item,
        });
    }

    /// 实体监听者记下振动候选之前问监听方，返回真表示拒绝。
    /// Ask before an entity listener records a vibration; true vetoes.
    #[inline]
    pub(crate) fn vetoes_entity_game_event(
        &self,
        entity: EntityUid,
        source_entity: Option<EntityUid>,
        event: crate::game_event::GameEvent,
        source: Vec3,
    ) -> bool {
        self.watches(ENTITY_RECEIVE)
            && self.vetoes(BlockChange::EntityGameEvent {
                entity,
                source_entity,
                event,
                source,
            })
    }

    /// 刷怪笼把刚构造的生物放进世界之前问监听方，返回真表示拒绝。
    /// Ask before a spawner adds the mob it built; true vetoes.
    #[inline]
    pub(crate) fn vetoes_spawner_spawn(
        &self,
        pos: BlockPos,
        entity: &crate::entity::Entity,
        trial: bool,
    ) -> bool {
        self.watches(SPAWNER)
            && self.vetoes(BlockChange::SpawnerSpawn {
                pos,
                entity: entity.id,
                entity_type: entity.kind.entity_type(),
                at: entity.position,
                trial,
            })
    }

    /// 信标给玩家加效果之前问监听方，返回真表示拒绝。
    /// Ask before a beacon gives a player an effect; true vetoes.
    #[inline]
    pub(crate) fn vetoes_beacon_effect(
        &self,
        player: EntityUid,
        pos: BlockPos,
        (effect, amplifier, duration): (i32, i32, i32),
        primary: bool,
    ) -> bool {
        self.watches(BEACON)
            && self.vetoes(BlockChange::BeaconEffect {
                player,
                pos,
                effect,
                amplifier,
                duration,
                primary,
            })
    }

    /// 宝库或试炼刷怪笼弹奖励之前让监听方改、清空或拒绝，返回真表示拒绝。
    /// Let listeners edit, clear or veto a vault or trial spawner's loot; true vetoes.
    #[inline]
    pub(crate) fn vetoes_loot(
        &self,
        player: Option<EntityUid>,
        pos: BlockPos,
        trial: bool,
        items: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) -> bool {
        self.watches(LOOT)
            && self.vetoes(BlockChange::Loot {
                player,
                pos,
                trial,
                items,
            })
    }

    /// 宝库换状态之前问监听方，返回真表示拒绝。
    /// Ask before a vault changes state; true vetoes.
    #[inline]
    pub(crate) fn vetoes_vault(
        &self,
        player: Option<EntityUid>,
        pos: BlockPos,
        from: crate::state::VaultState,
        to: crate::state::VaultState,
    ) -> bool {
        self.watches(VAULT)
            && self.vetoes(BlockChange::Vault {
                player,
                pos,
                from,
                to,
            })
    }

    /// 掉落物生成之前让监听方改或清空列表。这个事件不能拒绝。游戏层的玩家挖掘也用它。
    ///
    /// Let listeners edit or clear a broken block's drops; this event cannot be vetoed. The
    /// game layer's player mining uses it too.
    #[inline]
    pub fn adjust_drops(
        &self,
        player: Option<EntityUid>,
        entity: Option<EntityUid>,
        pos: BlockPos,
        state: BlockState,
        cause: DropCause,
        items: &mut Vec<mc_bamboo_protocol::item::ItemStack>,
    ) {
        if self.watches(DROP) {
            let _ = self.vetoes(BlockChange::Drop {
                player,
                entity,
                pos,
                state,
                cause,
                items,
            });
        }
    }

    /// 传送门或末地平台生成之前问监听方，返回真表示拒绝。游戏层建对面的门和末地平台时也用。
    ///
    /// Ask before a portal or the end platform is built; true vetoes. The game layer uses it
    /// for paired portals and the end platform.
    #[inline]
    pub fn vetoes_portal(
        &self,
        entity: Option<EntityUid>,
        min: BlockPos,
        max: BlockPos,
        reason: PortalReason,
    ) -> bool {
        self.watches(PORTAL)
            && self.vetoes(BlockChange::Portal {
                entity,
                min,
                max,
                reason,
            })
    }

    /// 蔓延以外的点火之前问监听方，返回真表示拒绝。 / Ask before an ignition; true vetoes.
    #[inline]
    pub(crate) fn vetoes_ignition(
        &self,
        entity: Option<EntityUid>,
        pos: BlockPos,
        proposed: BlockState,
        cause: IgniteCause,
    ) -> bool {
        self.watches(IGNITE_SOURCE)
            && self.vetoes(BlockChange::IgniteBy {
                entity,
                pos,
                previous: self.block_state(pos),
                proposed,
                cause,
            })
    }

    /// TNT 被点燃之前问监听方，返回真表示拒绝。 / Ask before priming TNT; true vetoes.
    #[inline]
    pub(crate) fn vetoes_prime(
        &self,
        entity: Option<EntityUid>,
        pos: BlockPos,
        cause: PrimeCause,
    ) -> bool {
        self.watches(PRIME) && self.vetoes(BlockChange::Prime { entity, pos, cause })
    }

    /// 容器间搬一件物品之前问监听方，返回真表示拒绝。漏斗每次搬运都经过这里，
    /// 没人听时只测一位。
    ///
    /// Ask before moving an item between containers; true vetoes. Every hopper move passes
    /// here, so with no listener it is one bit test.
    #[inline]
    pub(crate) fn vetoes_move(&self, moved: impl FnOnce() -> ItemMove) -> bool {
        self.watches(MOVE) && self.vetoes(BlockChange::Move(moved()))
    }

    /// 发射器或投掷器发出物品之前问监听方，返回真表示拒绝。
    /// Ask before a dispenser or dropper dispenses; true vetoes.
    #[inline]
    pub(crate) fn vetoes_dispense(
        &self,
        pos: BlockPos,
        slot: usize,
        item: &mc_bamboo_protocol::item::ItemStack,
        direction: mc_bamboo_core::Direction,
        dropper: bool,
    ) -> bool {
        self.watches(DISPENSE)
            && self.vetoes(BlockChange::Dispense {
                pos,
                slot: u8::try_from(slot).unwrap_or(u8::MAX),
                item: item.item,
                count: item.count,
                direction,
                dropper,
            })
    }

    /// 熔炉或营火烧好一件之前问监听方，返回真表示拒绝。
    /// Ask before a furnace or campfire finishes a cook; true vetoes.
    #[inline]
    pub(crate) fn vetoes_cook(
        &self,
        pos: BlockPos,
        (station, slot): (CookStation, u8),
        source: i32,
        result: &mc_bamboo_protocol::item::ItemStack,
    ) -> bool {
        self.watches(COOK)
            && self.vetoes(BlockChange::Cook {
                pos,
                source,
                result: result.item,
                count: result.count,
                station,
                slot,
            })
    }

    /// 酿造台酿好之前问监听方，返回真表示拒绝。 / Ask before a brew finishes; true vetoes.
    #[inline]
    pub(crate) fn vetoes_brew(&self, pos: BlockPos, ingredient: i32, fuel: i32) -> bool {
        self.watches(BREW)
            && self.vetoes(BlockChange::Brew {
                pos,
                ingredient,
                fuel,
            })
    }

    /// 熔炉消耗燃料之前问监听方，监听方可以改 `burn_time`。返回真表示拒绝。
    ///
    /// Ask before a furnace consumes fuel; listeners may edit `burn_time`. True vetoes.
    #[inline]
    pub(crate) fn vetoes_fuel(
        &self,
        pos: BlockPos,
        fuel: i32,
        station: CookStation,
        burn_time: &mut i32,
    ) -> bool {
        self.watches(FUEL)
            && self.vetoes(BlockChange::FurnaceBurn {
                pos,
                fuel,
                burn_time,
                station,
            })
    }

    /// 生长之前问监听方，返回真表示拒绝。 / Ask before growth; true vetoes.
    #[inline]
    pub(crate) fn vetoes_grow(&self, pos: BlockPos, proposed: BlockState) -> bool {
        self.watches(GROW)
            && self.vetoes(BlockChange::Grow {
                pos,
                previous: self.block_state(pos),
                proposed,
            })
    }

    /// 从 `source` 蔓延到 `pos` 之前问监听方。 / Ask before spreading from `source` to `pos`.
    #[inline]
    pub(crate) fn vetoes_spread(
        &self,
        source: BlockPos,
        pos: BlockPos,
        proposed: BlockState,
    ) -> bool {
        self.watches(SPREAD)
            && self.vetoes(BlockChange::Spread {
                source,
                pos,
                previous: self.block_state(pos),
                proposed,
            })
    }

    /// 方块形成之前问监听方。 / Ask before a block forms.
    #[inline]
    pub(crate) fn vetoes_form(&self, pos: BlockPos, proposed: BlockState) -> bool {
        self.watches(FORM)
            && self.vetoes(BlockChange::Form {
                pos,
                previous: self.block_state(pos),
                proposed,
                entity: None,
            })
    }

    /// 实体让方块形成之前问监听方（雪傀儡、冰霜行者），返回真表示拒绝。
    ///
    /// Ask before an entity forms a block (snow golem, frost walker); true vetoes.
    #[inline]
    pub fn vetoes_entity_form(
        &self,
        entity: EntityUid,
        pos: BlockPos,
        proposed: BlockState,
    ) -> bool {
        self.watches(FORM)
            && self.vetoes(BlockChange::Form {
                pos,
                previous: self.block_state(pos),
                proposed,
                entity: Some(entity),
            })
    }

    /// 生物或玩家改一格之前问监听方，返回真表示拒绝。
    ///
    /// Ask before a mob or player changes one cell; true vetoes.
    #[inline]
    pub fn vetoes_entity_change(
        &self,
        entity: EntityUid,
        pos: BlockPos,
        proposed: BlockState,
    ) -> bool {
        self.watches(ENTITY_CHANGE)
            && self.vetoes(BlockChange::EntityChange {
                entity,
                pos,
                previous: self.block_state(pos),
                proposed,
            })
    }

    /// 炼药锅变化之前问监听方，返回真表示拒绝。
    ///
    /// Ask before a cauldron changes; true vetoes.
    #[inline]
    pub(crate) fn vetoes_cauldron(
        &self,
        entity: Option<EntityUid>,
        pos: BlockPos,
        previous: BlockState,
        proposed: BlockState,
        reason: CauldronReason,
    ) -> bool {
        self.watches(CAULDRON)
            && self.vetoes(BlockChange::Cauldron {
                entity,
                pos,
                previous,
                proposed,
                reason,
            })
    }

    /// 方块消退之前问监听方。 / Ask before a block fades.
    #[inline]
    pub(crate) fn vetoes_fade(&self, pos: BlockPos, proposed: BlockState) -> bool {
        self.watches(FADE)
            && self.vetoes(BlockChange::Fade {
                pos,
                previous: self.block_state(pos),
                proposed,
            })
    }
}

impl crate::world::World<'_> {
    /// 骨粉催熟（Paper 的 `BlockFertilizeEvent`）：有人监听时记下 `grow` 改动的格，跑完后交给
    /// 监听方；被拒绝或从列表里删掉的格按原状态写回，写回不再触发连锁。没人监听时直接跑。
    ///
    /// 整次被拒绝、或者列表被删空时返回 `None`，调用方当成「这里不能施肥」：骨粉不扣、
    /// 不发粒子，发射器走失败的那条路。只删掉一部分格时照常算用掉了。
    ///
    /// Bone meal growth (`BlockFertilizeEvent`). With listeners, record the cells `grow`
    /// changes and hand them over afterwards; vetoed or dropped cells are written back
    /// without further side effects. Without listeners `grow` just runs.
    ///
    /// Returns `None` when vetoed or emptied, which callers treat as "cannot fertilize here":
    /// no bone meal spent, no particles, and the dispenser's failure path. A partly
    /// narrowed list still counts as used.
    pub(crate) fn fertilize<R>(
        &mut self,
        player: Option<EntityUid>,
        pos: BlockPos,
        grow: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        // 骨粉长树时树的事件要知道是谁用的骨粉。 / Trees grown here need the bone meal user.
        let outer_by = self.bone_meal.replace(player);
        let result = if self.watches(FERTILIZE) {
            let (result, changed) = self.captured(grow);
            if changed.is_empty() {
                Some(result)
            } else {
                let mut cells: Vec<BlockPos> = changed.iter().map(|&(at, _)| at).collect();
                let vetoed = self.vetoes(BlockChange::Fertilize {
                    player,
                    pos,
                    cells: &mut cells,
                });
                self.restore(&changed, vetoed, &cells);
                (!vetoed && !cells.is_empty()).then_some(result)
            }
        } else {
            Some(grow(self))
        };
        self.bone_meal = outer_by;
        result
    }

    /// 树或大型蘑菇长成（Paper 的 `StructureGrowEvent`）：有人监听时记下 `grow` 写过的格，
    /// 长完交给监听方。整次拒绝时全部写回原状态，树苗、蘑菇或菌回到原处；删掉的格写回原状态。
    /// 长不成（地物放不下）时没有事件。
    ///
    /// A tree or huge mushroom growing (`StructureGrowEvent`). With listeners, record what
    /// `grow` writes and hand it over afterwards; a veto writes everything back, restoring the
    /// sapling, mushroom or fungus, and dropped cells are written back. No event when nothing
    /// grew.
    pub(crate) fn grow_structure<R>(
        &mut self,
        pos: BlockPos,
        previous: BlockState,
        grow: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if !self.watches(STRUCTURE) {
            return grow(self);
        }
        let (result, changed) = self.captured(grow);
        if !changed.is_empty() {
            let mut cells: Vec<BlockPos> = changed.iter().map(|&(at, _)| at).collect();
            let vetoed = self.vetoes(BlockChange::Structure {
                bone_meal: self.bone_meal,
                pos,
                previous,
                cells: &mut cells,
            });
            self.restore(&changed, vetoed, &cells);
        }
        result
    }

    /// 跑 `work` 并记下每格第一次写之前的状态，只留下最后和原来不同的格。外层也在记时，
    /// 把这一段的记录并进外层，外层的事件仍看得到这些格。
    ///
    /// Run `work` recording each cell's first pre-write state, keeping cells that end up
    /// changed. An outer capture also receives these records.
    fn captured<R>(
        &mut self,
        work: impl FnOnce(&mut Self) -> R,
    ) -> (R, Vec<(BlockPos, BlockState)>) {
        let outer = self.capture.replace(Vec::new());
        let result = work(self);
        let inner = std::mem::replace(&mut self.capture, outer).unwrap_or_default();
        if let Some(outer) = &mut self.capture {
            for &(at, old) in &inner {
                if !outer.iter().any(|&(p, _)| p == at) {
                    outer.push((at, old));
                }
            }
        }
        let changed = inner
            .into_iter()
            .filter(|&(at, old)| self.block_state(at) != old)
            .collect();
        (result, changed)
    }

    /// 这一段写的方块算在 `cause` 头上，是谁沿用外面的。
    /// Put the blocks written by `work` down to `cause`, keeping who did it.
    pub fn causing<R>(&mut self, cause: Cause, work: impl FnOnce(&mut Self) -> R) -> R {
        let actor = Who::Same;
        self.blamed(Blame { cause, actor }, work)
    }

    /// 同 [`Self::causing`]，是谁也一起换。 / Like [`Self::causing`], naming who as well.
    pub fn blamed<R>(&mut self, blame: Blame, work: impl FnOnce(&mut Self) -> R) -> R {
        let outer = self.level_mut().blame(blame);
        let result = work(self);
        self.level_mut().blame(outer);
        result
    }

    /// 从现在起写的方块算在这个实体头上。 / Blocks written from now on are put down to this entity.
    #[cold]
    pub(crate) fn blame_entity(&mut self, entity: &crate::entity::Entity) {
        // 下落的沙子落地是掉落那一回事的后一半。
        // Falling sand coming to rest is the second half of losing its support.
        let cause = if matches!(entity.kind, crate::entity::EntityKind::FallingBlock(_)) {
            Cause::Drop
        } else {
            Cause::Entity
        };
        let actor = crate::entity::hooks::Subject::of(entity, entity.kind.entity_type());
        self.level_mut().blame(Blame {
            cause,
            actor: Who::Is(actor),
        });
    }

    /// 倒着写回被拒绝或删掉的格，不再触发连锁。 / Write back refused or dropped cells.
    fn restore(&mut self, changed: &[(BlockPos, BlockState)], all: bool, kept: &[BlockPos]) {
        self.causing(Cause::Undo, |world| {
            for &(at, old) in changed.iter().rev() {
                if all || !kept.contains(&at) {
                    world.set_block(
                        at,
                        old,
                        crate::world::UPDATE_CLIENTS | crate::world::UPDATE_SKIP_ALL_SIDEEFFECTS,
                    );
                }
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::entity::{Entity, ctx::Command, mob::MobType};
    use crate::{
        BlockTicks,
        entity::hooks::{BlockHooks, EntityEvent, EntityHooks, Subject},
        level::LevelEntities,
        state::{AGE_15, DISTANCE, EXTENDED, FACING, MOISTURE},
        testing::TestLevel,
        world::World,
    };
    use mc_bamboo_data::blocks;
    use std::sync::{Arc, Mutex};

    /// 记下每次变化的位；`keep` 有值时爆炸只留前几格、不拒绝，其余一律拒绝。
    /// Records each change; with `keep` an explosion is trimmed instead of vetoed.
    /// 带格列表的事件（爆炸、骨粉、海绵）同样只收窄。`actors` 记下事件里的实体。
    /// List events (explosion, bone meal, sponge) are trimmed alike; `actors` records entities.
    #[derive(Default)]
    pub(crate) struct Veto {
        seen: Mutex<Vec<Mask>>,
        actors: Mutex<Vec<EntityUid>>,
        keep: Option<usize>,
        /// 有值时熔炉燃料事件不拒绝，只把燃烧刻数改成它；方块经验事件也改成它。
        /// Rewrites burn ticks instead of vetoing, and block experience alike.
        burn: Option<i32>,
        /// 有值时把方块掉落物换成它。 / Replaces block drops with these.
        drops: Option<Vec<mc_bamboo_protocol::item::ItemStack>>,
        /// 掉落事件的 (原因, 实体)。 / (cause, entity) of drop events.
        drop_causes: Mutex<Vec<(DropCause, Option<EntityUid>)>>,
    }
    impl Veto {
        /// 改数值事件不拒绝、把数值改成 `value`；`None` 时一律拒绝。
        /// Rewrites amount events to `value` instead of vetoing; `None` vetoes everything.
        pub(crate) fn with_amount(value: Option<i32>) -> Self {
            Self {
                burn: value,
                ..Self::default()
            }
        }
    }
    impl BlockHooks for Veto {
        fn entity_event(&self, _: Subject, _: EntityEvent<'_>) -> bool {
            false
        }
        fn block_change(&self, _: &World<'_>, change: BlockChange<'_>) -> bool {
            self.seen.lock().unwrap().push(change.bit());
            if let BlockChange::EntityChange { entity, .. }
            | BlockChange::Form {
                entity: Some(entity),
                ..
            }
            | BlockChange::Cauldron {
                entity: Some(entity),
                ..
            }
            | BlockChange::Fertilize {
                player: Some(entity),
                ..
            } = change
            {
                self.actors.lock().unwrap().push(entity);
            }
            match (change, self.keep) {
                (
                    BlockChange::Explode { blocks: cells, .. }
                    | BlockChange::Fertilize { cells, .. }
                    | BlockChange::Sponge { cells, .. }
                    | BlockChange::Structure { cells, .. },
                    Some(keep),
                ) => {
                    cells.truncate(keep);
                    false
                }
                (BlockChange::FurnaceBurn { burn_time, .. }, _) if self.burn.is_some() => {
                    *burn_time = self.burn.unwrap_or(0);
                    false
                }
                (BlockChange::CookStart { total: value, .. }, _)
                | (
                    BlockChange::Extract {
                        experience: value, ..
                    },
                    _,
                )
                | (BlockChange::BrewFuel { uses: value, .. }, _)
                | (BlockChange::Compost { layers: value, .. }, _)
                | (BlockChange::BedEnter { sleeps: value, .. }, _)
                | (BlockChange::ItemDamage { damage: value, .. }, _)
                | (
                    BlockChange::CanBuild {
                        buildable: value, ..
                    },
                    _,
                ) if self.burn.is_some() => {
                    *value = self.burn.unwrap_or(0);
                    false
                }
                (
                    BlockChange::Drop {
                        items,
                        cause,
                        entity,
                        ..
                    },
                    _,
                ) => {
                    self.drop_causes.lock().unwrap().push((cause, entity));
                    if let Some(drops) = &self.drops {
                        *items = drops.clone();
                    }
                    true
                }
                (BlockChange::Shear { drops: items, .. }, _)
                | (BlockChange::PlayerShear { drops: items, .. }, _)
                    if self.drops.is_some() =>
                {
                    if let Some(drops) = &self.drops {
                        *items = drops.clone();
                    }
                    false
                }
                (BlockChange::Harvest { items, .. }, _) if self.drops.is_some() => {
                    if let Some(drops) = &self.drops {
                        *items = drops.clone();
                    }
                    false
                }
                (BlockChange::Craft { result, .. }, _) if self.drops.is_some() => {
                    if let Some(drops) = &self.drops {
                        *result = drops.clone();
                    }
                    false
                }
                (BlockChange::Exp { experience, .. }, _) => {
                    if let Some(amount) = self.burn {
                        *experience = amount;
                    }
                    true
                }
                _ => true,
            }
        }
    }

    const POS: BlockPos = BlockPos::new(0, 64, 0);
    /// 湿度事件位；`MOISTURE` 在这里是方块属性。 / The moisture bit; `MOISTURE` is the property here.
    const MOISTURE_BIT: Mask = super::MOISTURE;

    pub(crate) fn listen(level: &mut TestLevel, bits: Mask, keep: Option<usize>) -> Arc<Veto> {
        let sink = Arc::new(Veto {
            keep,
            ..Veto::default()
        });
        level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
        sink
    }

    pub(crate) fn seen(sink: &Veto) -> Vec<Mask> {
        sink.seen.lock().unwrap().clone()
    }

    #[test]
    fn block_subscriptions_select_both_words_and_recompute_cache_eligibility() {
        const LAST: Mask = 1 << 127;
        assert_eq!(PLACE_ENTITY, 1 << 63);
        assert_eq!(FLOWER_POT, 1 << 64);
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        for (bits, cacheable) in [
            (0, true),
            (EXPLODE, false),
            (FLOWER_POT, true),
            (PLACE_ENTITY, false),
            (BED_LEAVE | FLOWER_POT, true),
            (PLACE_ENTITY | FLOWER_POT, false),
            (LAST, false),
            (Mask::MAX, false),
        ] {
            listen(&mut level, bits, None);
            let hooks = &level.entities_table().hooks;
            assert_eq!(hooks.allows_redstone_cache(), cacheable);
            assert_eq!(hooks.watches_block(FLOWER_POT), bits & FLOWER_POT != 0);
            assert!(
                hooks
                    .clone()
                    .with_blocks(FLOWER_POT)
                    .allows_redstone_cache()
            );
            let world = World::new(&mut level, &mut ticks);
            for bit in [
                EXPLODE,
                BED_LEAVE,
                PLACE_ENTITY,
                FLOWER_POT,
                LAST,
                EXPLODE | FLOWER_POT,
            ] {
                assert_eq!(world.watches(bit), bits & bit != 0, "{bits:x} & {bit:x}");
            }
        }
    }

    fn random_tick(level: &mut TestLevel, pos: BlockPos) {
        crate::random_tick::random_tick(level, &mut BlockTicks::new(), pos);
    }

    /// 一块泥土，`explode_respawn_pillar` 在中间炸：没人听时炸掉一片，拒绝时一格不少，
    /// 只留一格时正好少一格。
    ///
    /// A dirt cube blown up in the middle: a veto keeps every block, trimming to one
    /// position breaks exactly one.
    fn blast(listener: Option<(Mask, Option<usize>)>) -> (usize, Vec<Mask>) {
        let mut level = TestLevel::new();
        for x in -2..=2 {
            for y in -2..=2 {
                for z in -2..=2 {
                    level.set(POS.offset(x, y, z), BlockState(blocks::DIRT));
                }
            }
        }
        let sink = listener.map(|(bits, keep)| listen(&mut level, bits, keep));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.explode_respawn_pillar(Vec3::new(0.5, 64.5, 0.5));
        drop(world);
        let air = (-2..=2)
            .flat_map(|x| (-2..=2).flat_map(move |y| (-2..=2).map(move |z| (x, y, z))))
            .filter(|&(x, y, z)| level.get(POS.offset(x, y, z)).is_air())
            .count();
        (air, sink.map(|s| seen(&s)).unwrap_or_default())
    }

    #[test]
    fn an_explosion_can_be_vetoed_or_trimmed() {
        let (open, _) = blast(None);
        assert!(open > 1);
        assert_eq!(blast(Some((EXPLODE, None))), (0, vec![EXPLODE]));
        assert_eq!(blast(Some((EXPLODE, Some(1)))), (1, vec![EXPLODE]));
        // 只听别的事件时照常炸。 / Other subscriptions leave the blast alone.
        assert_eq!(blast(Some((FLOW, None))), (open, vec![]));
    }

    #[test]
    fn a_vetoed_piston_stays_retracted() {
        let push = |bits| {
            let mut level = TestLevel::new();
            let base = BlockState(blocks::PISTON).with(FACING, Direction::Up);
            level.set(POS, base);
            level.set(POS.below(), BlockState(blocks::REDSTONE_BLOCK));
            level.set(POS.above(), BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.block_event(POS, base.block(), 0, 0);
            world.run_block_events();
            (world.block_state(POS).get(EXTENDED), seen(&sink))
        };
        assert_eq!(push(0), (true, vec![]));
        assert_eq!(push(PISTON), (false, vec![PISTON]));
    }

    #[test]
    fn a_vetoed_flow_leaves_the_neighbours_dry() {
        let flow = |bits| {
            let mut level = TestLevel::new();
            for x in -1..=1 {
                for z in -1..=1 {
                    level.set(POS.offset(x, -1, z), BlockState(blocks::STONE));
                }
            }
            level.set(POS, BlockState::WATER);
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::fluid::tick(&mut world, POS, BlockState::WATER.fluid().fluid());
            drop(world);
            (level.get(POS.east()).fluid().is_water(), seen(&sink))
        };
        assert!(flow(0).0);
        let (wet, seen) = flow(FLOW);
        assert!(!wet);
        assert_eq!(seen, vec![FLOW; 4]);
    }

    /// 石头上一格孤立的流动水：没人听时干涸成空气；拒绝时水留着、也不往外流。
    ///
    /// A lone flowing water cell on stone dries up unheard; refused, it stays and does not spread.
    #[test]
    fn a_refused_level_change_keeps_the_fluid() {
        let dry = |bits| {
            let mut level = TestLevel::new();
            for x in -1..=1 {
                for z in -1..=1 {
                    level.set(POS.offset(x, -1, z), BlockState(blocks::STONE));
                }
            }
            let flowing = BlockState::WATER.with(crate::state::LEVEL, 2);
            level.set(POS, flowing);
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::fluid::tick(&mut world, POS, flowing.fluid().fluid());
            drop(world);
            (level.get(POS) == flowing, level.get(POS), seen(&sink))
        };
        assert_eq!(dry(0), (false, BlockState::AIR, vec![]));
        let flowing = BlockState::WATER.with(crate::state::LEVEL, 2);
        assert_eq!(dry(LEVEL), (true, flowing, vec![LEVEL]));
    }

    /// 火挨着木板烧两百刻：没人听时木板烧掉，拒绝烧毁和蔓延时木板和四周的空气都不变。
    ///
    /// Fire beside planks for two hundred ticks: unheard the planks burn; with burn and
    /// spread vetoed the planks and the air around stay.
    #[test]
    fn vetoed_fire_neither_burns_nor_spreads() {
        let burn = |bits| {
            let mut level = TestLevel::new();
            let fire = BlockState(blocks::FIRE);
            level.set(POS.below(), BlockState(blocks::NETHERRACK));
            level.set(POS.east(), BlockState(blocks::OAK_PLANKS));
            level.set(POS.east().below(), BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let mut changed = false;
            for _ in 0..200 {
                level.set(POS, fire);
                let mut ticks = BlockTicks::new();
                let mut world = World::new(&mut level, &mut ticks);
                fire.tick(&mut world, POS);
                drop(world);
                let around = [POS.east(), POS.east().above(), POS.north(), POS.above()];
                changed |= !level.get(POS.east()).is(blocks::OAK_PLANKS)
                    || around[1..].iter().any(|&p| !level.get(p).is_air());
            }
            (changed, seen(&sink))
        };
        assert!(burn(0).0);
        let (changed, seen) = burn(BURN | IGNITE);
        assert!(!changed);
        assert!(seen.contains(&BURN) && seen.contains(&IGNITE));
    }

    #[test]
    fn vetoed_growth_keeps_the_cane_at_full_age() {
        let grow = |bits| {
            let mut level = TestLevel::new();
            let cane = BlockState(blocks::SUGAR_CANE).with(AGE_15, 15);
            level.set(POS, cane);
            let sink = listen(&mut level, bits, None);
            random_tick(&mut level, POS);
            (
                level.get(POS.above()).is(blocks::SUGAR_CANE),
                level.get(POS).get(AGE_15),
                seen(&sink),
            )
        };
        assert_eq!(grow(0), (true, 0, vec![]));
        assert_eq!(grow(GROW), (false, 15, vec![GROW]));
    }

    /// 紫水晶母岩每次随机刻五分之一的机会往一面长芽，一百次里总会长出来。
    ///
    /// Budding amethyst sprouts on one face a fifth of the time.
    #[test]
    fn vetoed_spread_grows_no_buds() {
        let spread = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::BUDDING_AMETHYST));
            let sink = listen(&mut level, bits, None);
            for _ in 0..100 {
                random_tick(&mut level, POS);
            }
            let buds = Direction::ALL
                .into_iter()
                .filter(|&side| !level.get(POS.relative(side)).is_air())
                .count();
            (buds, seen(&sink))
        };
        assert!(spread(0).0 > 0);
        let (buds, seen) = spread(SPREAD);
        assert_eq!(buds, 0);
        assert!(!seen.is_empty() && seen.iter().all(|&bit| bit == SPREAD));
    }

    #[test]
    fn vetoed_decay_keeps_the_leaves() {
        let decay = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::OAK_LEAVES).with(DISTANCE, 7));
            let sink = listen(&mut level, bits, None);
            random_tick(&mut level, POS);
            (level.get(POS).is(blocks::OAK_LEAVES), seen(&sink))
        };
        assert_eq!(decay(0), (false, vec![]));
        assert_eq!(decay(DECAY), (true, vec![DECAY]));
    }

    /// 放下的岩浆源挨着水：没人听时变黑曜石，拒绝形成时还是岩浆。
    ///
    /// A placed lava source beside water hardens unless the form is vetoed.
    #[test]
    fn vetoed_form_keeps_the_lava() {
        let form = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.east(), BlockState::WATER);
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_and_update(POS, BlockState(blocks::LAVA));
            drop(world);
            (level.get(POS), seen(&sink))
        };
        assert_eq!(form(0), (BlockState(blocks::OBSIDIAN), vec![]));
        assert_eq!(form(FORM), (BlockState(blocks::LAVA), vec![FORM]));
    }

    /// 干透的耕地上面没有庄稼，随机刻变回泥土；拒绝消退时留着。
    ///
    /// Dry farmland with nothing on top turns to dirt unless the fade is vetoed.
    #[test]
    fn vetoed_fade_keeps_the_farmland() {
        let fade = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::FARMLAND).with(MOISTURE, 0));
            let sink = listen(&mut level, bits, None);
            random_tick(&mut level, POS);
            (level.get(POS).is(blocks::FARMLAND), seen(&sink))
        };
        assert_eq!(fade(0), (false, vec![]));
        assert_eq!(fade(FADE), (true, vec![FADE]));
    }

    /// 一格岩浆四周围着木板：随机刻久了会点着上面或旁边的空气；拒绝点火时一团火都没有。
    ///
    /// Lava ringed by planks ignites nearby air over many random ticks; with ignition
    /// vetoed no fire appears.
    #[test]
    fn vetoed_ignition_keeps_lava_from_lighting_fires() {
        let ignite = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::LAVA));
            for x in -2..=2 {
                for z in -2..=2 {
                    if (x, z) != (0, 0) {
                        level.set(POS.offset(x, 0, z), BlockState(blocks::OAK_PLANKS));
                    }
                }
            }
            let sink = listen(&mut level, bits, None);
            let mut lit = false;
            for _ in 0..500 {
                let mut ticks = BlockTicks::new();
                let mut world = World::new(&mut level, &mut ticks);
                crate::fluid::random_tick(&mut world, POS, BlockState(blocks::LAVA).fluid());
                drop(world);
                lit |= (-2..=2).any(|x| {
                    (-2..=2)
                        .any(|z| (1..=3).any(|y| level.get(POS.offset(x, y, z)).is(blocks::FIRE)))
                });
            }
            let mut seen = seen(&sink);
            seen.dedup();
            (lit, seen)
        };
        assert_eq!(ignite(0), (true, vec![]));
        assert_eq!(ignite(IGNITE), (false, vec![IGNITE]));
    }

    /// 石头上一团老火，旁边没有能烧的：火刻里自己熄灭；拒绝消退时火留着。
    ///
    /// Old fire on stone with nothing to burn goes out unless the fade is vetoed.
    #[test]
    fn vetoed_fade_keeps_a_dying_fire() {
        let tick = |bits| {
            let mut level = TestLevel::new();
            let fire = BlockState(blocks::FIRE).with(AGE_15, 5);
            level.set(POS.below(), BlockState(blocks::STONE));
            level.set(POS, fire);
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            fire.tick(&mut world, POS);
            drop(world);
            (level.get(POS).is(blocks::FIRE), seen(&sink))
        };
        assert_eq!(tick(0), (false, vec![]));
        assert_eq!(tick(FADE), (true, vec![FADE]));
    }

    /// 滴水石块下挂一根钟乳石、上面两格是水：随机刻久了会往下长或在地上长石笋；
    /// 拒绝蔓延时一节都不长。
    ///
    /// A dripstone stalactite under water grows down or raises a stalagmite over many
    /// random ticks; with spread vetoed nothing grows.
    #[test]
    fn vetoed_spread_grows_no_dripstone() {
        use crate::state::{SPELEOTHEM_THICKNESS, SpeleothemThickness, VERTICAL_DIRECTION};
        let grow = |bits| {
            let mut level = TestLevel::new();
            let tip = BlockState(blocks::POINTED_DRIPSTONE)
                .with(VERTICAL_DIRECTION, Direction::Down)
                .with(SPELEOTHEM_THICKNESS, SpeleothemThickness::Tip);
            level.set(POS.above(), BlockState(blocks::DRIPSTONE_BLOCK));
            level.set(POS.above().above(), BlockState::WATER);
            level.set(POS, tip);
            level.set(
                POS.relative_by(Direction::Down, 4),
                BlockState(blocks::STONE),
            );
            let sink = listen(&mut level, bits, None);
            for _ in 0..3000 {
                random_tick(&mut level, POS);
            }
            let grown = (1..=3).any(|dy| !level.get(POS.relative_by(Direction::Down, dy)).is_air());
            let mut seen = seen(&sink);
            seen.dedup();
            (grown, seen)
        };
        assert_eq!(grow(0), (true, vec![]));
        assert_eq!(grow(SPREAD), (false, vec![SPREAD]));
    }

    /// 滴水石锥上方的泥巴滴干成黏土是形成：拒绝时泥巴留着。
    /// Mud above a dripstone drying into clay is a form; a veto keeps the mud.
    #[test]
    fn vetoed_form_keeps_dripping_mud() {
        use crate::state::{SPELEOTHEM_THICKNESS, SpeleothemThickness, VERTICAL_DIRECTION};
        let dry = |bits| {
            let mut level = TestLevel::new();
            let tip = BlockState(blocks::POINTED_DRIPSTONE)
                .with(VERTICAL_DIRECTION, Direction::Down)
                .with(SPELEOTHEM_THICKNESS, SpeleothemThickness::Tip);
            level.set(POS, tip);
            level.set(POS.above(), BlockState(blocks::DRIPSTONE_BLOCK));
            level.set(POS.above().above(), BlockState(blocks::MUD));
            let sink = listen(&mut level, bits, None);
            for _ in 0..200 {
                random_tick(&mut level, POS);
            }
            let mut seen = seen(&sink);
            seen.dedup();
            (level.get(POS.above().above()), seen)
        };
        assert_eq!(dry(0), (BlockState(blocks::CLAY), vec![]));
        assert_eq!(dry(FORM), (BlockState(blocks::MUD), vec![FORM]));
    }

    fn actors(sink: &Veto) -> Vec<EntityUid> {
        sink.actors.lock().unwrap().clone()
    }

    /// 编号 7 的 `kind` 在串行落地处执行一条命令。 / Apply one command for entity 7.
    fn apply(level: &mut TestLevel, kind: MobType, command: Command) {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        let mut me = Entity::by_mob_type(kind, Vec3::new(0.5, 70.0, 0.5));
        me.id = 7;
        crate::entity::ctx::apply(command, &mut me, &mut world);
    }

    /// 羊吃草、蠹虫钻进石头：拒绝时草方块和石头都不变，事件带着实体。
    /// A sheep eating grass and a silverfish entering stone keep both blocks when vetoed.
    #[test]
    fn vetoed_entity_changes_keep_the_blocks() {
        let run = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::GRASS_BLOCK));
            level.set(POS.east(), BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let eat = Command::EatBlock {
                pos: POS,
                grass_below: true,
            };
            apply(&mut level, MobType::Sheep, eat);
            let merge = Command::SilverfishMerge { pos: POS.east() };
            apply(&mut level, MobType::Silverfish, merge);
            (
                level.get(POS),
                level.get(POS.east()),
                seen(&sink),
                actors(&sink),
            )
        };
        let (grass, stone, _, _) = run(0);
        assert_eq!(grass, BlockState(blocks::DIRT));
        assert_eq!(stone, BlockState(blocks::INFESTED_STONE));
        assert_eq!(
            run(ENTITY_CHANGE),
            (
                BlockState(blocks::GRASS_BLOCK),
                BlockState(blocks::STONE),
                vec![ENTITY_CHANGE; 2],
                vec![7, 7]
            )
        );
    }

    /// 兔子啃胡萝卜、僵尸破门、着火的生物融化细雪：拒绝时三格都不变，事件带着实体。
    /// A rabbit's bite, a zombie breaking a door and a burning mob melting powder snow
    /// all keep their blocks when vetoed.
    #[test]
    fn vetoed_bites_door_breaks_and_melts_keep_the_blocks() {
        let carrots = BlockState(blocks::CARROTS).with(crate::state::AGE_7, 2);
        let door = BlockState(blocks::OAK_DOOR);
        let snow = BlockState(blocks::POWDER_SNOW);
        let run = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.below(), BlockState(blocks::FARMLAND));
            level.set(POS, carrots);
            level.set(POS.east(), door);
            level.set(POS.west(), snow);
            let sink = listen(&mut level, bits, None);
            {
                let mut ticks = BlockTicks::new();
                let mut world = World::new(&mut level, &mut ticks);
                crate::entity::mob::rabbit::eat_carrots(&mut world, POS, 7);
            }
            let open = Command::BreakDoor { pos: POS.east() };
            apply(&mut level, MobType::Zombie, open);
            let melt = Command::MeltPowderSnow { pos: POS.west() };
            apply(&mut level, MobType::Zombie, melt);
            let cells = [POS, POS.east(), POS.west()].map(|pos| level.get(pos));
            (cells, seen(&sink), actors(&sink))
        };
        let (cells, _, _) = run(0);
        assert_eq!(cells[0], carrots.with(crate::state::AGE_7, 1));
        assert_eq!(cells[1..], [BlockState::AIR; 2]);
        assert_eq!(
            run(ENTITY_CHANGE),
            ([carrots, door, snow], vec![ENTITY_CHANGE; 3], vec![7; 3])
        );
    }

    /// 雪傀儡留雪：拒绝时这一格还是空气，事件是带实体的形成。
    /// A snow golem's trail stays air when vetoed; the form event names the golem.
    #[test]
    fn vetoed_entity_form_leaves_no_snow() {
        let run = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.below(), BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let trail = Command::PlaceSnowTrail { cells: vec![POS] };
            apply(&mut level, MobType::SnowGolem, trail);
            (level.get(POS), seen(&sink), actors(&sink))
        };
        assert_eq!(run(0).0, BlockState(blocks::SNOW));
        assert_eq!(run(FORM), (BlockState::AIR, vec![FORM], vec![7]));
    }

    /// 骨粉的三条路径共用的场景：耕地上的小麦。 / Wheat on farmland for the bone meal paths.
    fn wheat_level(bits: Mask, keep: Option<usize>) -> (TestLevel, Arc<Veto>) {
        let mut level = TestLevel::new();
        level.set(POS.below(), BlockState(blocks::FARMLAND));
        level.set(POS, BlockState(blocks::WHEAT));
        let sink = listen(&mut level, bits, keep);
        (level, sink)
    }

    fn particles(effects: &[crate::Effect]) -> bool {
        effects
            .iter()
            .any(|e| matches!(e, crate::Effect::BoneMealUsed { .. }))
    }

    /// 玩家拿两个骨粉点小麦：拒绝或把列表删空时小麦写回、骨粉不扣、不出粒子、不算成功；
    /// 留下格时照常长、扣一个。
    /// A player's bone meal: a veto or an emptied list restores the wheat and spends nothing;
    /// keeping the cell grows it and spends one.
    #[test]
    fn refused_bone_meal_spends_nothing_for_players() {
        use crate::{
            Actor,
            context::BlockHit,
            durability::{ActiveHands, with_player_hands},
            interact::InteractionResult,
        };
        use mc_bamboo_core::Hand;
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits, keep| {
            let (mut level, sink) = wheat_level(bits, keep);
            let actor = Actor {
                uid: 7,
                uuid: [0; 16],
                position: Vec3::new(0.5, 65.0, 2.5),
                yaw: 0.0,
                head_yaw: 0.0,
                pitch: 0.0,
                secondary_use: false,
                main_hand: items::BONE_MEAL,
                off_hand: items::AIR,
                eye_height: 1.62,
                block_interaction_range: 5.0,
                may_build: true,
                prevents_block_drops: false,
                can_use_game_master_blocks: false,
                text_filtering: false,
                respawn: None,
            };
            let hit = BlockHit {
                pos: POS,
                face: Direction::Up,
                location: Vec3::new(0.5, 64.5, 0.5),
                inside: false,
            };
            let stack = ItemStack::new(items::BONE_MEAL, 2);
            let hands = ActiveHands {
                main: stack.clone(),
                off: ItemStack::empty(),
                infinite_materials: false,
                broken: Vec::new(),
                holder: None,
            };
            let mut ticks = BlockTicks::new();
            let (outcome, hands) = with_player_hands(hands, || {
                crate::interact::use_item_on_with_stack(
                    &mut level,
                    &mut ticks,
                    &actor,
                    Hand::Main,
                    &hit,
                    &stack,
                )
            });
            let used = outcome.result == InteractionResult::SuccessServer;
            let shown = particles(&outcome.effects);
            (used, shown, hands.main.count, level.get(POS), seen(&sink))
        };
        let wheat = BlockState(blocks::WHEAT);
        let (used, shown, left, grown, _) = run(0, None);
        assert_eq!((used, shown, left), (true, true, 1));
        assert_ne!(grown, wheat);
        let refused = (false, false, 2, wheat, vec![FERTILIZE]);
        assert_eq!(run(FERTILIZE, None), refused);
        assert_eq!(run(FERTILIZE, Some(0)), refused);
        assert_eq!(
            run(FERTILIZE, Some(1)),
            (true, true, 1, grown, vec![FERTILIZE])
        );
    }

    /// 发射器里的骨粉被拒绝时走官方失败的路：骨粉留在格子里，失败音效 1001，没有 1505。
    /// A refused dispenser bone meal fails like vanilla: the item stays, 1001, no 1505.
    #[test]
    fn refused_bone_meal_fails_the_dispenser() {
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits| {
            let (mut level, sink) = wheat_level(bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let dispenser = POS.west();
            let left = crate::dispense::dispense_at(
                &mut world,
                dispenser,
                Direction::East,
                ItemStack::new(items::BONE_MEAL, 1),
            );
            let events: Vec<i32> = world
                .drain_effects()
                .iter()
                .filter_map(|e| match *e {
                    crate::Effect::LevelEvent { event, .. } => Some(event),
                    _ => None,
                })
                .collect();
            drop(world);
            (left.count, events, level.get(POS), seen(&sink))
        };
        let (left, events, _, _) = run(0);
        assert_eq!(left, 0);
        assert!(events.contains(&1505) && events.contains(&1000));
        let (left, events, wheat, heard) = run(FERTILIZE);
        assert_eq!(
            (left, wheat, heard),
            (1, BlockState(blocks::WHEAT), vec![FERTILIZE])
        );
        assert!(events.contains(&1001) && !events.contains(&1505));
    }

    /// 村民撒骨粉被拒绝时把计算阶段扣掉的那个骨粉还回原格，也不出粒子。
    /// A refused villager bone meal returns the item compute took, without particles.
    #[test]
    fn refused_bone_meal_returns_the_villagers_item() {
        use mc_bamboo_data::items;
        let run = |bits| {
            let (mut level, sink) = wheat_level(bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut me = Entity::by_mob_type(MobType::Villager, Vec3::new(0.5, 65.0, 1.5));
            me.id = 7;
            let command = Command::GrowCrop { pos: POS, slot: 3 };
            crate::entity::ctx::apply(command, &mut me, &mut world);
            let shown = particles(&world.drain_effects());
            drop(world);
            let back = me.with_mob(|_, mob| mob.villager.inventory.get(3)).unwrap();
            (back.item, back.count, shown, level.get(POS), seen(&sink))
        };
        let (_, count, shown, grown, _) = run(0);
        assert_eq!((count, shown), (0, true));
        assert_ne!(grown, BlockState(blocks::WHEAT));
        assert_eq!(
            run(FERTILIZE),
            (
                items::BONE_MEAL,
                1,
                false,
                BlockState(blocks::WHEAT),
                vec![FERTILIZE]
            )
        );
    }

    /// 水边干耕地随机刻变湿：拒绝时湿度不变。
    /// Dry farmland by water keeps its moisture when the change is vetoed.
    #[test]
    fn vetoed_moisture_keeps_the_farmland_dry() {
        let run = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::FARMLAND));
            level.set(POS.east(), BlockState(blocks::WATER));
            let sink = listen(&mut level, bits, None);
            random_tick(&mut level, POS);
            (level.get(POS).get(MOISTURE), seen(&sink))
        };
        assert_eq!(run(0).0, 7);
        assert_eq!(run(MOISTURE_BIT), (0, vec![MOISTURE_BIT]));
    }

    /// 海绵放进三格水旁：拒绝时一格不吸、海绵不湿；每次只留一格时海绵变湿。
    /// A sponge beside three water cells: a veto drains none; keeping one wets the sponge.
    #[test]
    fn a_sponge_absorb_can_be_vetoed_or_trimmed() {
        let run = |bits, keep| {
            let mut level = TestLevel::new();
            for side in [Direction::East, Direction::West, Direction::North] {
                level.set(POS.relative(side), BlockState(blocks::WATER));
            }
            let sink = listen(&mut level, bits, keep);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_and_update(POS, BlockState(blocks::SPONGE));
            drop(world);
            let water = [Direction::East, Direction::West, Direction::North]
                .into_iter()
                .filter(|side| level.get(POS.relative(*side)).is(blocks::WATER))
                .count();
            (level.get(POS), water, seen(&sink))
        };
        assert_eq!(run(0, None), (BlockState(blocks::WET_SPONGE), 0, vec![]));
        let dry = BlockState(blocks::SPONGE);
        assert_eq!(run(SPONGE, None), (dry, 3, vec![SPONGE]));
        // 只留一格时：吸掉的那格通知还干着的海绵，`neighborChanged` 再搜一次、再问一次。
        // Keeping one: the drained cell notifies the still-dry sponge, which searches again.
        let wet = BlockState(blocks::WET_SPONGE);
        assert_eq!(run(SPONGE, Some(1)), (wet, 1, vec![SPONGE, SPONGE]));
    }

    /// 着火的实体进满水的炼药锅：拒绝时水位不降，事件带着实体。
    /// A burning entity in a full cauldron keeps the level when vetoed.
    #[test]
    fn vetoed_cauldron_change_keeps_the_level() {
        use crate::state::LEVEL_CAULDRON;
        let run = |bits| {
            let mut level = TestLevel::new();
            let full = BlockState(blocks::WATER_CAULDRON).with(LEVEL_CAULDRON, 3);
            level.set(POS, full);
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::behaviour::misc::handle_entity_on_fire_inside(&mut world, 7, POS, full);
            drop(world);
            (
                level.get(POS).get(LEVEL_CAULDRON),
                seen(&sink),
                actors(&sink),
            )
        };
        assert_eq!(run(0).0, 2);
        assert_eq!(run(CAULDRON), (3, vec![CAULDRON], vec![7]));
    }

    /// 龙蛋被点：没人听时传送走，拒绝时留在原地。
    /// A clicked dragon egg teleports away unless vetoed.
    #[test]
    fn a_vetoed_dragon_egg_stays_put() {
        let run = |bits| {
            let mut level = TestLevel::new();
            for x in -16..=16 {
                for z in -16..=16 {
                    level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                }
            }
            level.set(POS, BlockState(blocks::DRAGON_EGG));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let actor = crate::Actor {
                uid: 7,
                uuid: [0; 16],
                position: Vec3::new(2.5, 64.0, 0.5),
                yaw: 0.0,
                head_yaw: 0.0,
                pitch: 0.0,
                secondary_use: false,
                main_hand: mc_bamboo_data::items::AIR,
                off_hand: mc_bamboo_data::items::AIR,
                eye_height: 1.62,
                block_interaction_range: 5.0,
                may_build: true,
                prevents_block_drops: false,
                can_use_game_master_blocks: false,
                text_filtering: false,
                respawn: None,
            };
            BlockState(blocks::DRAGON_EGG).attack(&mut world, POS, &actor);
            drop(world);
            (level.get(POS).is(blocks::DRAGON_EGG), seen(&sink))
        };
        assert_eq!(run(0), (false, vec![]));
        assert_eq!(run(TELEPORT), (true, vec![TELEPORT]));
    }

    /// 末影龙撞碎方块走爆炸事件：拒绝时一格不碎，只留一格时碎一格。
    /// The dragon breaking blocks is an explosion event: vetoed keeps all, trimmed breaks one.
    #[test]
    fn dragon_breaks_go_through_the_explosion_event() {
        let run = |bits, keep| {
            let mut level = TestLevel::new();
            let cells = vec![POS, POS.east(), POS.west()];
            for &cell in &cells {
                level.set(cell, BlockState(blocks::STONE));
            }
            let sink = listen(&mut level, bits, keep);
            let smash = Command::DragonBreakBlocks {
                blocks: cells.clone(),
                event: POS,
            };
            apply(&mut level, MobType::EnderDragon, smash);
            let left = cells
                .iter()
                .filter(|&&c| level.get(c).is(blocks::STONE))
                .count();
            (left, seen(&sink))
        };
        assert_eq!(run(0, None), (0, vec![]));
        assert_eq!(run(EXPLODE, None), (3, vec![EXPLODE]));
        assert_eq!(run(EXPLODE, Some(1)), (2, vec![EXPLODE]));
    }

    /// 打火石点火、红石点 TNT、发射器的打火石：拒绝时什么都不变，物品也不扣。
    /// Flint and steel, a redstone-primed TNT and a dispenser's flint and steel all leave
    /// the world unchanged and spend nothing when refused.
    #[test]
    fn refused_ignitions_and_primes_change_nothing() {
        use crate::testing::{actor_holding, top_hit, use_item};
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        // 玩家的打火石点在石头顶上。 / A player's flint and steel on top of stone.
        let flint = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let actor = actor_holding(items::FLINT_AND_STEEL);
            let result = use_item(&mut level, &actor, top_hit(POS)).result;
            (result, level.get(POS.above()), seen(&sink), actors(&sink))
        };
        assert_eq!(flint(0).1, BlockState(blocks::FIRE));
        let (result, above, heard, _) = flint(IGNITE_SOURCE);
        assert_eq!(
            (result, above, heard),
            (
                crate::interact::InteractionResult::Fail,
                BlockState::AIR,
                vec![IGNITE_SOURCE]
            )
        );
        // 红石块放到 TNT 旁边。 / A redstone block placed beside TNT.
        let redstone = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::TNT));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block_and_update(POS.east(), BlockState(blocks::REDSTONE_BLOCK));
            drop(world);
            (level.get(POS), seen(&sink))
        };
        assert_eq!(redstone(0).0, BlockState::AIR);
        assert_eq!(redstone(PRIME), (BlockState(blocks::TNT), vec![PRIME]));
        // 发射器朝东对着空气，下面是石头。 / A dispenser facing open air over stone.
        let dispense = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.east().below(), BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let stack = ItemStack::new(items::FLINT_AND_STEEL, 1);
            let left = crate::dispense::dispense_at(&mut world, POS, Direction::East, stack);
            let failed = world
                .drain_effects()
                .iter()
                .any(|e| matches!(e, crate::Effect::LevelEvent { event: 1001, .. }));
            drop(world);
            let damage = crate::durability::damage_of(&left).unwrap_or(0);
            (damage, failed, level.get(POS.east()), seen(&sink))
        };
        let (damage, failed, fire, _) = dispense(0);
        assert_eq!((damage, failed, fire), (1, false, BlockState(blocks::FIRE)));
        assert_eq!(
            dispense(IGNITE_SOURCE),
            (0, true, BlockState::AIR, vec![IGNITE_SOURCE])
        );
    }

    /// 带火的方块爆炸：拒绝点火时一格火都不放；爆炸里的 TNT 拒绝点燃时只被炸掉。
    /// A fiery block explosion places no fire when ignitions are refused, and blasted TNT
    /// whose prime is refused is just removed.
    #[test]
    fn refused_explosion_fire_and_chained_tnt() {
        let blast = |bits| {
            let mut level = TestLevel::new();
            for dx in -3..=3 {
                for dz in -3..=3 {
                    level.set(BlockPos::new(dx, 62, dz), BlockState(blocks::OBSIDIAN));
                }
            }
            level.set(POS.east().below(), BlockState(blocks::TNT));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.explode_block(Vec3::new(0.5, 63.5, 0.5), 4.0, true);
            drop(world);
            let mut fire = 0;
            for dx in -3..=3 {
                for dz in -3..=3 {
                    for dy in 62..=66 {
                        fire += i32::from(level.get(BlockPos::new(dx, dy, dz)).is(blocks::FIRE));
                    }
                }
            }
            let tnt = level
                .entities_table()
                .iter()
                .filter(|e| matches!(e.kind, crate::entity::EntityKind::Tnt(_)))
                .count();
            let mut heard = seen(&sink);
            heard.sort_unstable();
            heard.dedup();
            let tnt_left = level.get(POS.east().below()).is(blocks::TNT);
            (fire, tnt, tnt_left, heard)
        };
        let (fire, tnt, tnt_left, _) = blast(0);
        assert!(fire > 0, "an unheard fiery blast lights something");
        assert_eq!((tnt, tnt_left), (1, false));
        assert_eq!(
            blast(IGNITE_SOURCE | PRIME),
            (0, 0, false, vec![IGNITE_SOURCE, PRIME])
        );
    }

    /// 树的事件：拒绝时写过的格全部写回、树苗回来；只留一格时只有第一次写的那格留下。
    /// 外面还在记骨粉的改动时，树写过的格也进骨粉的记录。
    ///
    /// The structure event: a veto writes everything back and the sapling returns; keeping one
    /// leaves only the first written cell. An enclosing bone meal capture also sees the cells.
    #[test]
    fn a_refused_or_trimmed_structure_is_written_back() {
        let sapling = BlockState(blocks::OAK_SAPLING);
        let grow = |bits, keep| {
            let mut level = TestLevel::new();
            level.set(POS, sapling);
            let sink = listen(&mut level, bits, keep);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let grown = world.grow_structure(POS, sapling, |world| {
                world.remove_block(POS);
                for dy in 0..3 {
                    world.set_block_and_update(POS.offset(0, dy, 0), BlockState(blocks::OAK_LOG));
                }
                true
            });
            drop(world);
            let column: Vec<_> = (0..4).map(|dy| level.get(POS.offset(0, dy, 0))).collect();
            (grown, column, seen(&sink))
        };
        let log = BlockState(blocks::OAK_LOG);
        let air = BlockState::AIR;
        assert_eq!(grow(0, None), (true, vec![log, log, log, air], vec![]));
        assert_eq!(
            grow(STRUCTURE, None),
            (true, vec![sapling, air, air, air], vec![STRUCTURE])
        );
        assert_eq!(
            grow(STRUCTURE, Some(1)),
            (true, vec![log, air, air, air], vec![STRUCTURE])
        );
        // 骨粉里长的树：树的事件先，骨粉的事件看到树剩下的格。
        // A tree grown by bone meal: the structure event first, then bone meal sees what is left.
        let mut level = TestLevel::new();
        level.set(POS, sapling);
        let sink = listen(&mut level, STRUCTURE | FERTILIZE, Some(2));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let used = world.fertilize(Some(9), POS, |world| {
            world.grow_structure(POS, sapling, |world| {
                for dy in 0..3 {
                    world.set_block_and_update(POS.offset(0, dy, 0), BlockState(blocks::OAK_LOG));
                }
            })
        });
        drop(world);
        assert!(used.is_some());
        assert_eq!(seen(&sink), vec![STRUCTURE, FERTILIZE]);
        assert_eq!(level.get(POS), log);
        assert_eq!(level.get(POS.above()), log);
        assert_eq!(level.get(POS.offset(0, 2, 0)), air);
    }

    /// 机器测试的世界：监听 `bits`，`burn` 有值时改燃烧刻数。时钟从 1 开始。
    /// A world for machine tests listening for `bits`; `burn` rewrites burn ticks.
    fn machine_level(bits: Mask, burn: Option<i32>) -> (TestLevel, Arc<Veto>) {
        let mut level = TestLevel::new();
        let sink = Arc::new(Veto {
            burn,
            ..Veto::default()
        });
        level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
        crate::block_entity::set_block_entity_clock(1);
        (level, sink)
    }

    /// 方块实体跑 `ticks` 刻。 / Run block entity tickers for `ticks` ticks.
    fn run_machines(level: &mut TestLevel, ticks: &mut BlockTicks, count: i64) {
        for now in 1..=count {
            ticks.set_time(now);
            crate::block_entity::set_block_entity_clock(now);
            World::new(level, ticks).tick_block_entities();
        }
    }

    /// 熔炉里一块粗铁和一块煤：没人听时 201 刻烧出铁锭；拒绝燃料事件时煤不动、炉子不亮；
    /// 拒绝冶炼事件时煤烧掉、粗铁留着；把燃烧刻数改成 50 时还没烧好就灭了。
    ///
    /// Raw iron and coal: unheard it smelts in 201 ticks; a vetoed burn keeps the coal; a
    /// vetoed smelt burns the coal but keeps the iron; 50 burn ticks go out before it smelts.
    #[test]
    fn furnace_fuel_and_smelt_events_can_refuse_or_shorten() {
        use crate::behaviour::machines::FurnaceEntity;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits, burn| {
            let (mut level, sink) = machine_level(bits, burn);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block(POS, BlockState(blocks::FURNACE), crate::world::UPDATE_ALL);
                world.with_block_entity::<FurnaceEntity, _>(POS, |entity, _| {
                    entity.set_item(0, ItemStack::new(mc_bamboo_data::items::RAW_IRON, 1));
                    entity.write_item(1, ItemStack::new(mc_bamboo_data::items::COAL, 1));
                });
            }
            run_machines(&mut level, &mut ticks, 201);
            let mut world = World::new(&mut level, &mut ticks);
            let slots = world
                .with_block_entity::<FurnaceEntity, _>(POS, |entity, _| {
                    [0, 1, 2].map(|slot| entity.item(slot).count)
                })
                .unwrap_or_default();
            let mut heard = seen(&sink);
            heard.dedup();
            (slots, heard)
        };
        assert_eq!(run(0, None), ([0, 0, 1], vec![]));
        assert_eq!(run(FUEL, None), ([1, 1, 0], vec![FUEL]));
        assert_eq!(run(COOK, None), ([1, 0, 0], vec![COOK]));
        assert_eq!(run(FUEL, Some(50)), ([1, 0, 0], vec![FUEL]));
    }

    /// 营火上一个快烤好的土豆：拒绝时土豆留在格子里，每刻再问一次。
    /// A nearly cooked potato on a campfire stays when refused, asking again each tick.
    #[test]
    fn a_refused_campfire_cook_keeps_the_food() {
        use crate::behaviour::machines::CampfireEntity;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block(
                    POS.below(),
                    BlockState(blocks::STONE),
                    crate::world::UPDATE_ALL,
                );
                world.set_block(POS, BlockState(blocks::CAMPFIRE), crate::world::UPDATE_ALL);
                world.with_block_entity::<CampfireEntity, _>(POS, |entity, _| {
                    entity.set_item(0, ItemStack::new(mc_bamboo_data::items::POTATO, 1));
                    entity.set_data(4, 600);
                    entity.set_data(0, 598);
                });
            }
            run_machines(&mut level, &mut ticks, 3);
            let mut world = World::new(&mut level, &mut ticks);
            let kept = world
                .with_block_entity::<CampfireEntity, _>(POS, |entity, _| entity.items()[0].item)
                .unwrap_or_default();
            (kept, seen(&sink))
        };
        assert_eq!(run(0), (ItemStack::empty().item, vec![]));
        assert_eq!(run(COOK), (mc_bamboo_data::items::POTATO, vec![COOK, COOK]));
    }

    /// 熔炉开始烧一件时把总刻数改成 20：一块煤 45 刻里烧出两块铁锭（没人听时一块都没有），
    /// 每件开始时各问一次，睡眠也不会跳过第二件的开头。
    ///
    /// Rewriting the start total to 20 smelts two raw iron within 45 ticks (none unheard);
    /// each item asks once at its start, and sleeping does not skip the second start.
    #[test]
    fn a_furnace_start_can_shorten_each_item() {
        use crate::behaviour::machines::FurnaceEntity;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits, total| {
            let (mut level, sink) = machine_level(bits, total);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block(POS, BlockState(blocks::FURNACE), crate::world::UPDATE_ALL);
                world.with_block_entity::<FurnaceEntity, _>(POS, |entity, _| {
                    entity.set_item(0, ItemStack::new(mc_bamboo_data::items::RAW_IRON, 2));
                    entity.write_item(1, ItemStack::new(mc_bamboo_data::items::COAL, 1));
                });
            }
            run_machines(&mut level, &mut ticks, 45);
            let mut world = World::new(&mut level, &mut ticks);
            let made = world
                .with_block_entity::<FurnaceEntity, _>(POS, |entity, _| entity.item(2).count)
                .unwrap_or_default();
            (made, seen(&sink))
        };
        assert_eq!(run(0, None), (0, vec![]));
        assert_eq!(run(COOK_START, Some(20)), (2, vec![COOK_START; 2]));
    }

    /// 取出熔炉成品时把经验改成 5：经验球加起来正好 5；不带玩家（方块被挖掉）时不问。
    /// Taking furnace output with experience rewritten to 5 spawns exactly 5; a broken
    /// furnace (no player) is not asked.
    #[test]
    fn furnace_extract_experience_can_be_rewritten() {
        use crate::behaviour::machines::FurnaceEntity;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits, player| {
            let (mut level, sink) = machine_level(bits, Some(5));
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block(POS, BlockState(blocks::FURNACE), crate::world::UPDATE_ALL);
                world.with_block_entity::<FurnaceEntity, _>(POS, |entity, _| {
                    entity.set_item(0, ItemStack::new(mc_bamboo_data::items::RAW_IRON, 1));
                    entity.write_item(1, ItemStack::new(mc_bamboo_data::items::COAL, 1));
                });
            }
            run_machines(&mut level, &mut ticks, 201);
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.with_block_entity::<FurnaceEntity, _>(POS, |entity, world| {
                    entity.award_experience(world, Vec3::new(0.5, 70.0, 0.5), player)
                });
            }
            let total: i32 = level
                .entities_table()
                .iter()
                .filter_map(|entity| match entity.kind {
                    crate::entity::EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
                    _ => None,
                })
                .sum();
            (total, seen(&sink))
        };
        assert_eq!(run(EXTRACT, Some(9)), (5, vec![EXTRACT]));
        let (vanilla, heard) = run(EXTRACT, None);
        assert!((0..=1).contains(&vanilla), "{vanilla}");
        assert!(heard.is_empty());
    }

    /// 酿造台吃烈焰粉：拒绝时烈焰粉留着、燃料仍是零；把次数改成 3 时燃料是 3。
    /// A vetoed refuel keeps the blaze powder at zero fuel; rewriting the uses to 3 gives 3.
    #[test]
    fn brewing_fuel_can_be_refused_or_rewritten() {
        use crate::behaviour::machines::BrewingStandEntity;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits, uses| {
            let (mut level, sink) = machine_level(bits, uses);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block(
                    POS,
                    BlockState(blocks::BREWING_STAND),
                    crate::world::UPDATE_ALL,
                );
                world.with_block_entity::<BrewingStandEntity, _>(POS, |entity, _| {
                    entity.set_item(4, ItemStack::new(mc_bamboo_data::items::BLAZE_POWDER, 1));
                });
            }
            run_machines(&mut level, &mut ticks, 2);
            let mut world = World::new(&mut level, &mut ticks);
            let (powder, fuel) = world
                .with_block_entity::<BrewingStandEntity, _>(POS, |entity, _| {
                    (entity.item(4).count, entity.data(1))
                })
                .unwrap_or_default();
            let mut heard = seen(&sink);
            heard.dedup();
            (powder, fuel, heard)
        };
        assert_eq!(run(0, None), (0, 20, vec![]));
        assert_eq!(run(BREW_FUEL, None), (1, 0, vec![BREW_FUEL]));
        assert_eq!(run(BREW_FUEL, Some(3)), (0, 3, vec![BREW_FUEL]));
    }

    #[test]
    fn brewing_start_sets_both_timers_after_spending_one_use() {
        use crate::behaviour::machines::BrewingStandEntity;
        use mc_bamboo_protocol::item::ItemStack;
        for (mask, duration, expected) in [(0, None, 400), (COOK_START, Some(23), 23)] {
            let (mut level, sink) = machine_level(mask, duration);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.set_block(
                POS,
                BlockState(blocks::BREWING_STAND),
                crate::world::UPDATE_ALL,
            );
            world.with_block_entity::<BrewingStandEntity, _>(POS, |stand, _| {
                stand.set_item(0, crate::block_entity_sleep::water_bottle());
                stand.set_item(3, ItemStack::new(mc_bamboo_data::items::NETHER_WART, 1));
                stand.set_data(1, 5);
            });
            run_machines(&mut level, &mut ticks, 1);
            let data = World::new(&mut level, &mut ticks)
                .with_block_entity::<BrewingStandEntity, _>(POS, |stand, _| {
                    (stand.data(0), stand.data(1), stand.data(2))
                });
            assert_eq!(data, Some((expected, 4, expected)));
            assert_eq!(
                seen(&sink),
                duration.map(|_| COOK_START).into_iter().collect::<Vec<_>>()
            );
        }
    }

    /// 酿造台倒计时还剩一刻：拒绝时三瓶水和地狱疣都不变。
    /// A brew one tick from done: a veto keeps the water bottles and the nether wart.
    #[test]
    fn a_refused_brew_keeps_bottles_and_ingredient() {
        use crate::behaviour::machines::BrewingStandEntity;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            let mut ticks = BlockTicks::new();
            let water = crate::block_entity_sleep::water_bottle();
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block(
                    POS,
                    BlockState(blocks::BREWING_STAND),
                    crate::world::UPDATE_ALL,
                );
                world.with_block_entity::<BrewingStandEntity, _>(POS, |entity, _| {
                    for slot in 0..3 {
                        entity.set_item(slot, water.clone());
                    }
                    entity.set_item(3, ItemStack::new(mc_bamboo_data::items::NETHER_WART, 2));
                    entity.set_item(4, ItemStack::new(mc_bamboo_data::items::BLAZE_POWDER, 1));
                    entity.set_data(1, 5);
                });
            }
            run_machines(&mut level, &mut ticks, 401);
            let mut world = World::new(&mut level, &mut ticks);
            let (wart, bottle) = world
                .with_block_entity::<BrewingStandEntity, _>(POS, |entity, _| {
                    (entity.item(3).count, entity.item(0) == &water)
                })
                .unwrap_or_default();
            (wart, bottle, seen(&sink))
        };
        assert_eq!(run(0), (1, false, vec![]));
        assert_eq!(run(BREW), (2, true, vec![BREW]));
    }

    /// 发射器扔泥土、投掷器往箱子里塞泥土、漏斗往下送泥土：拒绝时物品都留在原处，
    /// 漏斗冷却 8 刻。
    ///
    /// A dispenser throwing dirt, a dropper filling a chest and a hopper pushing down all
    /// keep the item when refused; the hopper cools down for eight ticks.
    #[test]
    fn refused_dispenses_and_moves_keep_the_item() {
        use crate::{HopperEntity, state::FACING_HOPPER};
        use mc_bamboo_core::Direction;
        use mc_bamboo_protocol::item::ItemStack;
        let dirt = || ItemStack::new(mc_bamboo_data::items::DIRT, 1);
        let count = |world: &mut World<'_>, pos| {
            let mut found = 0;
            world.with_container(pos, &mut |container| {
                found = (0..container.size()).map(|s| container.get(s).count).sum();
            });
            found
        };
        let dispenser = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            let state = BlockState(blocks::DISPENSER).with(FACING, Direction::East);
            level.set(POS, state);
            let mut slots = vec![ItemStack::empty(); 9];
            slots[0] = dirt();
            level.set_container(POS, slots);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::dispense::dispense_from(&mut world, POS, state);
            (count(&mut world, POS), seen(&sink))
        };
        assert_eq!(dispenser(0), (0, vec![]));
        assert_eq!(dispenser(DISPENSE), (1, vec![DISPENSE]));

        let dropper = |bits, chest| {
            let (mut level, sink) = machine_level(bits, None);
            let state = BlockState(blocks::DROPPER).with(FACING, Direction::East);
            level.set(POS, state);
            if chest {
                level.set(POS.east(), BlockState(blocks::CHEST));
            }
            let mut slots = vec![ItemStack::empty(); 9];
            slots[0] = dirt();
            level.set_container(POS, slots);
            if chest {
                level.set_container(POS.east(), vec![ItemStack::empty(); 27]);
            }
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::dispenser::dispense_from(&mut world, POS, state);
            (
                count(&mut world, POS),
                count(&mut world, POS.east()),
                seen(&sink),
            )
        };
        assert_eq!(dropper(0, true), (0, 1, vec![]));
        assert_eq!(dropper(MOVE, true), (1, 0, vec![MOVE]));

        assert_eq!(dropper(SEARCH | MOVE, true), (1, 0, vec![SEARCH]));
        assert_eq!(dropper(SEARCH | DISPENSE, false), (1, 0, vec![SEARCH]));
        let hopper = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            level.set_container(POS, vec![ItemStack::empty(); 5]);
            level.set_container(POS.below(), vec![ItemStack::empty(); 27]);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                let down = BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::Down);
                world.set_block(POS, down, crate::world::UPDATE_ALL);
                world.set_block(
                    POS.below(),
                    BlockState(blocks::CHEST),
                    crate::world::UPDATE_ALL,
                );
                world.set_block_entity(Box::new(HopperEntity::new(POS)));
                world.with_container(POS, &mut |container| container.set(0, dirt()));
            }
            run_machines(&mut level, &mut ticks, 1);
            let mut world = World::new(&mut level, &mut ticks);
            let cooldown = world
                .with_block_entity::<HopperEntity, _>(POS, |entity, _| entity.cooldown_time())
                .unwrap_or_default();
            (count(&mut world, POS.below()), cooldown, seen(&sink))
        };
        assert_eq!(hopper(0), (1, 8, vec![]));
        assert_eq!(hopper(MOVE), (0, 8, vec![MOVE]));
        assert_eq!(hopper(SEARCH | MOVE), (0, 8, vec![SEARCH, SEARCH]));
    }

    #[test]
    fn hopper_cart_search_precedes_transfer() {
        use crate::entity::{Entity, EntityKind, minecart::MinecartKind};
        use mc_bamboo_core::Vec3;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            level.set(POS.above(), BlockState(blocks::CHEST));
            level.set_container(
                POS.above(),
                vec![ItemStack::new(mc_bamboo_data::items::DIRT, 3)],
            );
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut cart = Entity::minecart(
                MinecartKind::Hopper,
                Vec3::new(0.5, f64::from(POS.y) + 0.0625, 0.5),
            );
            crate::hopper::suck_minecart(&mut world, &mut cart);
            let EntityKind::Minecart(cart) = cart.kind else {
                unreachable!()
            };
            (cart.items[0].count, seen(&sink))
        };
        assert_eq!(run(0), (1, vec![]));
        assert_eq!(run(MOVE), (0, vec![MOVE]));
        assert_eq!(run(SEARCH | MOVE), (0, vec![SEARCH]));
    }

    /// 漏斗上面一堆三个泥土：没人听时整堆吸进去；拒绝时泥土留在地上、漏斗是空的，
    /// 每次真跑都再问。
    ///
    /// Three dirt above a hopper: unheard the whole stack is absorbed; refused it stays on
    /// the ground with the hopper empty, asking again on every real tick.
    #[test]
    fn a_refused_pickup_leaves_the_item_on_the_ground() {
        use crate::{HopperEntity, state::FACING_HOPPER};
        use mc_bamboo_core::Direction;
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            level.set_container(POS, vec![ItemStack::empty(); 5]);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                let down = BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::Down);
                world.set_block(POS, down, crate::world::UPDATE_ALL);
                world.set_block_entity(Box::new(HopperEntity::new(POS)));
                world.spawn_entity(Entity::ground_item_with_delta(
                    Vec3::new(0.5, f64::from(POS.y) + 1.0, 0.5),
                    ItemStack::new(mc_bamboo_data::items::DIRT, 3),
                    Vec3::default(),
                ));
            }
            run_machines(&mut level, &mut ticks, 2);
            let ground: i32 = level
                .entities_table()
                .iter()
                .filter(|entity| !entity.removed)
                .filter_map(|entity| entity.ground().map(|ground| ground.stack.count))
                .sum();
            let mut world = World::new(&mut level, &mut ticks);
            let mut held = 0;
            world.with_container(POS, &mut |container| {
                held = (0..container.size()).map(|s| container.get(s).count).sum();
            });
            (ground, held, seen(&sink))
        };
        assert_eq!(run(0), (0, 3, vec![]));
        assert_eq!(run(PICKUP), (3, 0, vec![PICKUP, PICKUP]));

        // 漏斗矿车：拒绝时物品留在地上，矿车是空的。
        // A hopper minecart: refused, the item stays and the cart is empty.
        let cart = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            level.set(POS.below(), BlockState(blocks::STONE));
            level.set(POS, BlockState(blocks::RAIL));
            let mut ticks = BlockTicks::new();
            let id = {
                let mut world = World::new(&mut level, &mut ticks);
                world.spawn_entity(Entity::ground_item_with_delta(
                    Vec3::new(0.5, f64::from(POS.y) + 0.5, 0.5),
                    ItemStack::new(mc_bamboo_data::items::DIRT, 3),
                    Vec3::default(),
                ));
                world.spawn_entity(Entity::minecart(
                    crate::entity::minecart::MinecartKind::Hopper,
                    Vec3::new(0.5, f64::from(POS.y) + 0.0625, 0.5),
                ))
            };
            let mut world = World::new(&mut level, &mut ticks);
            world.tick_entities();
            let held: i32 = match world.entity(id).map(|found| found.kind) {
                Some(crate::entity::EntityKind::Minecart(cart)) => {
                    cart.items.iter().map(|stack| stack.count).sum()
                }
                _ => -1,
            };
            let mut heard = seen(&sink);
            heard.dedup();
            (held, heard)
        };
        assert_eq!(cart(0), (3, vec![]));
        assert_eq!(cart(PICKUP), (0, vec![PICKUP]));
    }

    /// 发射器给前面的玩家戴头盔：拒绝时当成穿不上，头盔被扔出去；剪羊被拒绝时羊不变、
    /// 剪刀不掉耐久。
    ///
    /// A dispenser putting a helmet on the player in front: refused it counts as a miss and
    /// the helmet is thrown out. A refused shear leaves the sheep and the shears untouched.
    #[test]
    fn refused_dispenser_equips_and_shears_change_nothing() {
        use mc_bamboo_core::Direction;
        use mc_bamboo_protocol::item::ItemStack;
        let target = POS.relative(Direction::East);
        let state = BlockState(blocks::DISPENSER).with(FACING, Direction::East);
        let equip = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            let mut equipment = std::array::from_fn(|_| Some(ItemStack::empty()));
            equipment[4] = Some(ItemStack::empty());
            level.living.push(crate::level::EquipTarget {
                entity_id: 7,
                bounds: crate::shape::Aabb::new(0., 0., 0., 1., 1., 1.).at(target),
                spectator: false,
                entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
                baby: false,
                equipment,
            });
            level.set(POS, state);
            let mut slots = vec![ItemStack::empty(); 9];
            slots[0] = ItemStack::new(mc_bamboo_data::items::LEATHER_HELMET, 1);
            level.set_container(POS, slots);
            let mut ticks = BlockTicks::new();
            {
                let mut world = World::new(&mut level, &mut ticks);
                crate::dispense::dispense_from(&mut world, POS, state);
            }
            let worn = level.living[0].equipment[4]
                .as_ref()
                .is_some_and(|stack| !stack.is_empty());
            let thrown = level
                .entities_table()
                .iter()
                .any(|entity| entity.ground().is_some());
            (worn, thrown, seen(&sink))
        };
        assert_eq!(equip(0), (true, false, vec![]));
        assert_eq!(equip(EQUIP), (false, true, vec![EQUIP]));

        let shear = |bits| {
            let (mut level, sink) = machine_level(bits, None);
            level.set(POS, state);
            let mut slots = vec![ItemStack::empty(); 9];
            slots[0] = ItemStack::new(mc_bamboo_data::items::SHEARS, 1);
            level.set_container(POS, slots);
            let mut ticks = BlockTicks::new();
            let sheep = {
                let mut world = World::new(&mut level, &mut ticks);
                let sheep = world.spawn_entity(Entity::by_mob_type(
                    MobType::Sheep,
                    Vec3::new(1.5, f64::from(POS.y), 0.5),
                ));
                crate::dispense::dispense_from(&mut world, POS, state);
                sheep
            };
            let sheared = level
                .entities_table()
                .get(sheep)
                .and_then(|entity| entity.kind.mob().map(crate::entity::mob::sheep::is_sheared))
                .unwrap_or(false);
            let mut world = World::new(&mut level, &mut ticks);
            let mut damage = 0;
            world.with_container(POS, &mut |container| {
                damage = crate::durability::damage_of(&container.get(0)).unwrap_or(0);
            });
            (sheared, damage, seen(&sink))
        };
        assert_eq!(shear(0), (true, 1, vec![]));
        assert_eq!(shear(SHEAR), (false, 0, vec![SHEAR]));
    }

    /// 剪羊的掉落可以改：发射器剪和玩家剪改成一颗钻石时羊照样剪了、只掉钻石；玩家剪被拒绝时
    /// 羊不变、这次右键是 `PASS`。
    ///
    /// Shear drops can be rewritten: a dispenser or a player cutting a sheep with the drops
    /// set to a diamond still shears it and drops only the diamond; a refused player cut
    /// leaves the sheep and passes.
    #[test]
    fn shear_drops_can_be_rewritten_and_player_shears_refused() {
        use crate::entity::mob::interact::MobInteractRequest;
        use mc_bamboo_core::Direction;
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        let diamond = || vec![ItemStack::new(items::DIAMOND, 1)];
        let ground = |level: &TestLevel| -> Vec<(i32, i32)> {
            level
                .entities_table()
                .iter()
                .filter_map(|e| e.ground().map(|g| (g.stack.item, g.stack.count)))
                .collect()
        };
        let sheared = |level: &TestLevel, sheep| {
            level
                .entities_table()
                .get(sheep)
                .and_then(|entity| entity.kind.mob().map(crate::entity::mob::sheep::is_sheared))
                .unwrap_or(false)
        };
        // 发射器。 / The dispenser.
        let state = BlockState(blocks::DISPENSER).with(FACING, Direction::East);
        let (mut level, sink) = machine_level(SHEAR, None);
        let sink = {
            drop(sink);
            let sink = Arc::new(Veto {
                drops: Some(diamond()),
                ..Veto::default()
            });
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(SHEAR);
            sink
        };
        level.set(POS, state);
        let mut slots = vec![ItemStack::empty(); 9];
        slots[0] = ItemStack::new(items::SHEARS, 1);
        level.set_container(POS, slots);
        let mut ticks = BlockTicks::new();
        let sheep = {
            let mut world = World::new(&mut level, &mut ticks);
            let sheep = world.spawn_entity(Entity::by_mob_type(
                MobType::Sheep,
                Vec3::new(1.5, f64::from(POS.y), 0.5),
            ));
            crate::dispense::dispense_from(&mut world, POS, state);
            sheep
        };
        assert!(sheared(&level, sheep));
        assert_eq!(ground(&level), vec![(items::DIAMOND, 1)]);
        assert_eq!(seen(&sink), vec![SHEAR]);

        // 玩家。 / A player.
        let cut = |drops: Option<Vec<ItemStack>>| {
            let mut level = TestLevel::new();
            let sink = Arc::new(Veto {
                drops,
                ..Veto::default()
            });
            level.entities_table_mut().hooks =
                EntityHooks::new(0, sink.clone()).with_blocks(PLAYER_SHEAR);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let sheep = world.spawn_entity(Entity::by_mob_type(
                MobType::Sheep,
                Vec3::new(0.5, 64.0, 0.5),
            ));
            let request = MobInteractRequest {
                player_uid: 7,
                player_uuid: [7; 16],
                hand: mc_bamboo_core::Hand::Main,
                held: ItemStack::new(items::SHEARS, 1),
                other_item: items::AIR,
                creative: false,
                player_height: 1.8,
                sneaking: false,
                difficulty: 2,
                hit_pos: None,
                spectator: false,
                position: Vec3::new(1.5, 64.0, 0.5),
            };
            let result = world.interact_mob(sheep, &request).result;
            drop(world);
            (result, sheared(&level, sheep), ground(&level), seen(&sink))
        };
        assert_eq!(
            cut(Some(diamond())),
            (
                crate::InteractionResult::SuccessServer,
                true,
                vec![(items::DIAMOND, 1)],
                vec![PLAYER_SHEAR]
            )
        );
        assert_eq!(
            cut(None),
            (
                crate::InteractionResult::Pass,
                false,
                vec![],
                vec![PLAYER_SHEAR]
            )
        );
    }

    /// 合成器里一块橡木原木：没人听时吐出四块木板、原木用掉；拒绝时原木留着、什么都不吐；
    /// 成品改成一颗钻石时吐出钻石；改成空时原木照样用掉、什么都不吐。
    ///
    /// An oak log in a crafter: unheard four planks come out and the log is spent; refused the
    /// log stays and nothing comes out; rewritten to a diamond the diamond comes out; cleared
    /// the log is spent and nothing comes out.
    #[test]
    fn crafter_results_can_be_refused_or_rewritten() {
        use mc_bamboo_protocol::item::ItemStack;
        let run = |bits, result: Option<Vec<ItemStack>>| {
            let mut level = TestLevel::new();
            let sink = Arc::new(Veto {
                drops: result,
                ..Veto::default()
            });
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
            let state = BlockState(blocks::CRAFTER);
            level.set(POS, state);
            let mut slots = vec![ItemStack::empty(); 9];
            slots[0] = ItemStack::new(mc_bamboo_data::items::OAK_LOG, 1);
            level.set_container(POS, slots);
            let mut ticks = BlockTicks::new();
            let grid = {
                let mut world = World::new(&mut level, &mut ticks);
                crate::crafter::dispense_from(&mut world, POS, state);
                let mut grid = 0;
                world.with_container(POS, &mut |container| {
                    grid = (0..container.size()).map(|s| container.get(s).count).sum();
                });
                grid
            };
            let out: Vec<(i32, i32)> = level
                .entities_table()
                .iter()
                .filter_map(|entity| entity.ground().map(|g| (g.stack.item, g.stack.count)))
                .collect();
            (grid, out, seen(&sink))
        };
        use mc_bamboo_data::items::{DIAMOND, OAK_PLANKS};
        assert_eq!(run(0, None), (0, vec![(OAK_PLANKS, 4)], vec![]));
        assert_eq!(run(CRAFT, None), (1, vec![], vec![CRAFT]));
        assert_eq!(
            run(CRAFT, Some(vec![ItemStack::new(DIAMOND, 1)])),
            (0, vec![(DIAMOND, 1)], vec![CRAFT])
        );
        assert_eq!(run(CRAFT, Some(vec![])), (0, vec![], vec![CRAFT]));
    }

    /// 玩家往空堆肥桶里放种子：没人听时加一层；拒绝时不加层、返回失败；层数改成 3 时是 3 层。
    /// A player composting seeds into an empty composter: unheard one layer; refused none and
    /// a failed use; rewritten to 3 layers it holds 3.
    #[test]
    fn composting_can_be_refused_or_rewritten() {
        use crate::testing::{actor_holding, top_hit, use_item};
        let run = |bits, layers| {
            let (mut level, sink) = machine_level(bits, layers);
            level.set(POS, BlockState(blocks::COMPOSTER));
            let outcome = use_item(
                &mut level,
                &actor_holding(mc_bamboo_data::items::WHEAT_SEEDS),
                top_hit(POS),
            );
            (
                level.get(POS).get(crate::state::LEVEL_COMPOSTER),
                outcome.result,
                seen(&sink),
            )
        };
        use crate::interact::InteractionResult::{Fail, Success};
        assert_eq!(run(0, None), (1, Success, vec![]));
        assert_eq!(run(COMPOST, None), (0, Fail, vec![COMPOST]));
        assert_eq!(run(COMPOST, Some(3)), (3, Success, vec![COMPOST]));
    }

    /// 刷怪笼刷猪或船：没人听时正常生成；拒绝时一只都不刷，倒计时不重置。
    /// A pig or boat spawner: unheard it spawns; refused nothing spawns and the delay stays.
    #[test]
    fn a_refused_spawner_spawns_nothing() {
        use crate::behaviour::machines::spawner::SpawnerBlockEntity;
        use crate::entity::mob::MobType;
        let run = |bits, boat| {
            let mut level = TestLevel::new();
            let sink = listen(&mut level, bits, None);
            for x in -4..=4 {
                for z in -4..=4 {
                    level.set(BlockPos::new(x, 63, z), BlockState(blocks::GRASS_BLOCK));
                }
            }
            level.set(POS, BlockState(blocks::SPAWNER));
            level.players.push(crate::entity::ctx::PlayerView {
                position: Vec3::new(2.5, 64.0, 2.5),
                ..crate::behaviour::misc::beacon::tests::test_player_view()
            });
            let mut ticks = BlockTicks::new();
            ticks.set_time(1000);
            let mut world = World::new(&mut level, &mut ticks);
            let mut spawner = SpawnerBlockEntity::new(POS);
            if boat {
                spawner.set_entity_name("minecraft:oak_boat", &world);
            } else {
                spawner.set_entity_id(MobType::Pig, &world);
            }
            spawner.set_delay_for_test(0);
            world.set_block_entity(Box::new(spawner));
            world.tick_block_entities();
            let delay = world
                .with_block_entity::<SpawnerBlockEntity, _>(POS, |spawner, _| {
                    spawner.delay_for_test()
                })
                .unwrap_or(-1);
            let spawned = world.level().entities_table().iter().count();
            (spawned > 0, delay == 0, seen(&sink).is_empty())
        };
        for boat in [false, true] {
            assert_eq!(run(0, boat), (true, false, true));
            assert_eq!(run(SPAWNER, boat), (false, true, false));
        }
    }

    #[test]
    fn a_trial_spawner_offers_the_non_mob_root_once_before_its_riders() {
        use crate::entity::mob::spawn::SpawnReason;
        let tag = mc_bamboo_nbt::parse_snbt(
            "{id:'minecraft:oak_boat',Passengers:[{id:'minecraft:cow'}]}",
        )
        .unwrap();
        for bits in [0, SPAWNER] {
            let mut level = TestLevel::new();
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let result = world.spawn_from_spawn_data(
                &tag,
                Vec3::new(1.5, 64.0, 1.5),
                90.0,
                0.0,
                SpawnReason::TrialSpawner,
                None,
                POS,
            );
            if bits == 0 {
                assert!(result.is_some());
                assert_eq!(world.live_entities().len(), 2);
                assert!(seen(&sink).is_empty());
            } else {
                assert!(result.is_none());
                assert!(world.live_entities().is_empty());
                assert_eq!(seen(&sink), [SPAWNER]);
            }
        }
    }

    /// 船压过睡莲：没人听时睡莲碎掉并掉一个睡莲；拒绝时睡莲留着。
    /// A boat over a lily pad: unheard it breaks and drops one; refused it stays.
    #[test]
    fn a_boat_crushes_a_lily_pad_unless_refused() {
        let run = |bits| {
            let mut level = TestLevel::new();
            let sink = listen(&mut level, bits, None);
            for x in -2..=3 {
                for z in -2..=2 {
                    level.set(BlockPos::new(x, 62, z), BlockState(blocks::STONE));
                    level.set(BlockPos::new(x, 63, z), BlockState::WATER);
                }
            }
            let lily = BlockPos::new(1, 64, 0);
            level.set(lily, BlockState(blocks::LILY_PAD));
            // 测试世界的掉落表只给这一项。 / The test level's loot is just this.
            level.loot = vec![mc_bamboo_protocol::item::ItemStack::new(
                mc_bamboo_data::items::LILY_PAD,
                1,
            )];
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let boat = world.spawn_entity(Entity::boat(
                mc_bamboo_data::registries::entity_type::OAK_BOAT,
                Vec3::new(1.5, 63.9, 0.5),
            ));
            let _ = world.tick_one_entity_kept(boat);
            drop(world);
            let drops: Vec<i32> = level
                .entities_table()
                .iter()
                .filter_map(|entity| entity.ground().map(|g| g.stack.item))
                .collect();
            (level.get(lily).is(blocks::LILY_PAD), drops, seen(&sink))
        };
        assert_eq!(
            run(0),
            (false, vec![mc_bamboo_data::items::LILY_PAD], vec![])
        );
        // 船一刻跑两次 `applyEffectsFromBlocks`，被拒绝的睡莲两次都问。
        // A boat applies block effects twice a tick, so a refused lily pad is asked twice.
        assert_eq!(
            run(ENTITY_CHANGE),
            (true, vec![], vec![ENTITY_CHANGE, ENTITY_CHANGE])
        );
    }

    /// 沙子下面空着：没人听时变成下落的沙子；拒绝时沙子留在原处，不生成实体。
    /// Sand over air: unheard it becomes a falling block; refused it stays with no entity.
    #[test]
    fn a_refused_fall_keeps_the_sand() {
        let run = |bits| {
            let mut level = TestLevel::new();
            let sink = listen(&mut level, bits, None);
            level.set(POS, BlockState(blocks::SAND));
            let mut ticks = BlockTicks::new();
            let id = {
                let mut world = World::new(&mut level, &mut ticks);
                crate::behaviour::misc::falling::fall_if_free(
                    BlockState(blocks::SAND),
                    &mut world,
                    POS,
                )
            };
            let falling = level.entities_table().iter().count();
            (
                level.get(POS).is(blocks::SAND),
                falling,
                id.is_some_and(|id| id >= 0),
                seen(&sink),
            )
        };
        assert_eq!(run(0), (false, 1, true, vec![]));
        assert_eq!(run(ENTITY_CHANGE), (true, 0, false, vec![ENTITY_CHANGE]));
    }

    /// 箭打中紫颂花：没人听时打碎；拒绝时花留着。
    /// An arrow hitting a chorus flower: unheard it shatters; refused it stays.
    #[test]
    fn a_refused_projectile_keeps_the_chorus_flower() {
        use crate::behaviour::misc::projectile_hit::{ProjectileHit, on_projectile_hit};
        let run = |bits| {
            let mut level = TestLevel::new();
            let sink = listen(&mut level, bits, None);
            level.set(POS, BlockState(blocks::CHORUS_FLOWER));
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let hit = ProjectileHit {
                entity: 8,
                can_break: None,
                pickup: None,
                entity_type: mc_bamboo_data::registries::entity_type::ARROW,
                on_fire: false,
                owner: None,
                owner_living: false,
                delta: Vec3::new(0.0, -1.0, 0.0),
                trident: false,
                arrow: true,
                face: mc_bamboo_core::Direction::Up,
                location: Vec3::new(0.5, 65.0, 0.5),
                position: Vec3::new(0.5, 65.0, 0.5),
            };
            on_projectile_hit(&mut world, POS, &hit);
            drop(world);
            (level.get(POS).is(blocks::CHORUS_FLOWER), seen(&sink))
        };
        assert_eq!(run(0), (false, vec![]));
        assert_eq!(run(ENTITY_CHANGE), (true, vec![ENTITY_CHANGE]));
    }

    /// 音符盒和钟：没人听时一个排下奏响、一个出声；拒绝时都没有动静，音符盒照样调高一格。
    /// A note block and a bell: unheard they play and ring; refused both stay silent, while the
    /// note block still steps its note.
    #[test]
    fn refused_notes_and_bells_stay_silent() {
        use crate::testing::{actor_holding, top_hit, use_item};
        let note = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::NOTE_BLOCK));
            let sink = listen(&mut level, bits, None);
            let _ = use_item(
                &mut level,
                &actor_holding(mc_bamboo_data::items::AIR),
                top_hit(POS),
            );
            let stepped = level.get(POS).get(crate::state::NOTE);
            let outcome = crate::run_scheduled_ticks(&mut level, &mut BlockTicks::new(), 1);
            let played = outcome
                .effects
                .iter()
                .any(|effect| matches!(effect, crate::Effect::NoteBlockPlayed { .. }));
            (stepped, played, seen(&sink))
        };
        assert_eq!(note(0), (1, true, vec![]));
        assert_eq!(note(NOTE), (1, false, vec![NOTE]));

        let bell = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::BELL));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::behaviour::attached::bell::ring(
                &mut world,
                POS,
                None,
                crate::behaviour::attached::bell::Ringer::default(),
            );
            (world.into_effects().is_empty(), seen(&sink))
        };
        assert_eq!(bell(0), (false, vec![]));
        assert_eq!(bell(BELL), (true, vec![BELL]));
    }

    /// 幽匿感测体收振动：没人听时记下候选；拒绝时不记。
    /// A sculk sensor records a vibration unheard and nothing when refused.
    #[test]
    fn a_refused_vibration_is_not_recorded() {
        use crate::behaviour::misc::sculk_entity::SculkSensorEntity;
        use crate::block_entity::BlockEntity as _;
        let receive = |bits| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::SCULK_SENSOR));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut sensor = SculkSensorEntity::new(POS, false);
            let source = mc_bamboo_core::Vec3::new(3.5, 64.5, 0.5);
            let center = mc_bamboo_core::Vec3::new(0.5, 64.5, 0.5);
            let accepted = sensor.receive_vibration(
                &mut world,
                crate::game_event::GameEvent::BlockPlace,
                source,
                center,
                crate::game_event::dispatch::EventContext::default(),
                0,
            );
            (accepted, sensor.candidate().is_some(), seen(&sink))
        };
        assert_eq!(receive(0), (true, true, vec![]));
        assert_eq!(receive(RECEIVE), (false, false, vec![RECEIVE]));
    }

    /// 剪刀剪满蜜的蜂巢：没人听时掉 3 个蜜脾、蜜清零；改成一颗钻石就只掉钻石；拒绝时什么都
    /// 不掉、蜜还是满的。
    ///
    /// Shearing a full beehive: unheard three honeycomb drop and the honey clears; rewritten
    /// to a diamond only that drops; refused nothing drops and the honey stays full.
    #[test]
    fn a_harvest_can_be_rewritten_or_refused() {
        use crate::testing::{actor_holding, use_item};
        use crate::{context::BlockHit, state::LEVEL_HONEY};
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        let shear = |bits, drops: Option<Vec<ItemStack>>| {
            let mut level = TestLevel::new();
            let full = BlockState(blocks::BEEHIVE).with(LEVEL_HONEY, 5);
            level.set(POS, full);
            let sink = Arc::new(Veto {
                drops,
                ..Veto::default()
            });
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
            let hit = BlockHit {
                pos: POS,
                face: Direction::South,
                location: Vec3::new(0.5, 64.5, 1.0),
                inside: false,
            };
            use_item(&mut level, &actor_holding(items::SHEARS), hit);
            let ground: Vec<(i32, i32)> = level
                .entities_table()
                .iter()
                .filter_map(|e| e.ground().map(|g| (g.stack.item, g.stack.count)))
                .collect();
            (ground, level.get(POS).get(LEVEL_HONEY), seen(&sink))
        };
        assert_eq!(shear(0, None), (vec![(items::HONEYCOMB, 3)], 0, vec![]));
        assert_eq!(
            shear(HARVEST, Some(vec![ItemStack::new(items::DIAMOND, 1)])),
            (vec![(items::DIAMOND, 1)], 0, vec![HARVEST])
        );
        assert_eq!(shear(HARVEST, None), (vec![], 5, vec![HARVEST]));
    }

    /// 方块物品放置：监听方可以让空着的格放不下去，也可以让被实体挡着的格照样放。
    /// Block placement: a listener can forbid a free cell or allow an obstructed one.
    #[test]
    fn block_placeability_can_be_overridden() {
        use crate::InteractionResult;
        use crate::testing::{actor_holding, top_hit, use_item};
        use mc_bamboo_data::items;
        // 地面是石头，玩家对着它的顶面放泥土。 / Stone floor; the player places dirt on top.
        let place = |bits, value: Option<i32>, obstructed: bool| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::STONE));
            level.obstructed = obstructed;
            let sink = Arc::new(Veto {
                burn: value,
                ..Veto::default()
            });
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
            let outcome = use_item(&mut level, &actor_holding(items::DIRT), top_hit(POS));
            (outcome.result, level.get(POS.above()), seen(&sink))
        };
        let dirt = BlockState(blocks::DIRT);
        // 没人听：没挡着就放，有实体挡着失败。 / Unheard: free places, obstructed fails.
        assert_eq!(
            place(0, None, false),
            (InteractionResult::Success, dirt, vec![])
        );
        assert_eq!(
            place(0, None, true),
            (InteractionResult::Fail, BlockState::AIR, vec![])
        );
        // 监听方说不能放：空着也失败。 / Listener says no: even a free cell fails.
        assert_eq!(
            place(CAN_BUILD, Some(0), false),
            (InteractionResult::Fail, BlockState::AIR, vec![CAN_BUILD])
        );
        // 监听方说能放：实体挡着也放下去。 / Listener says yes: placed despite the entity.
        assert_eq!(
            place(CAN_BUILD, Some(1), true),
            (InteractionResult::Success, dirt, vec![CAN_BUILD])
        );
    }

    /// 刷怪笼被破坏掉 15 点以上经验：监听方改成 7 时正好掉 7 点，改成 0 时一点不掉。
    /// A broken spawner drops 15+ experience; rewritten to 7 it drops exactly 7, to 0 none.
    #[test]
    fn block_experience_can_be_rewritten() {
        let drop = |bits, amount| {
            let mut level = TestLevel::new();
            let sink = Arc::new(Veto {
                burn: amount,
                ..Veto::default()
            });
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.spawn_after_break(
                BlockState(blocks::SPAWNER),
                POS,
                &mc_bamboo_protocol::item::ItemStack::empty(),
                true,
            );
            drop(world);
            let total: i32 = level
                .entities_table()
                .iter()
                .filter_map(|entity| match entity.kind {
                    crate::entity::EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
                    _ => None,
                })
                .sum();
            (total, seen(&sink))
        };
        let (vanilla, heard) = drop(0, None);
        assert!(vanilla >= 15, "{vanilla}");
        assert!(heard.is_empty());
        assert_eq!(drop(EXP, Some(7)), (7, vec![EXP]));
        assert_eq!(drop(EXP, Some(0)), (0, vec![EXP]));
    }

    /// `destroyBlock` 的掉落交给监听方：没人听时掉表里的两堆；改成一堆钻石时只掉钻石；
    /// 清空时什么都不掉，但三个位置 double 照样按改后的堆数取。实体破坏时原因是实体。
    ///
    /// `destroyBlock` drops go to the listener: unheard both loot stacks drop; rewritten to
    /// one diamond only that drops; cleared nothing drops. An entity breaker is an entity cause.
    #[test]
    fn block_drops_can_be_rewritten_or_cleared() {
        use mc_bamboo_protocol::item::ItemStack;
        let destroy = |bits, drops: Option<Vec<ItemStack>>, breaker: bool| {
            let mut level = TestLevel::new();
            level.set(POS, BlockState(blocks::DIRT));
            level.loot = vec![
                ItemStack::new(mc_bamboo_data::items::DIRT, 1),
                ItemStack::new(mc_bamboo_data::items::STONE, 2),
            ];
            let sink = Arc::new(Veto {
                drops,
                ..Veto::default()
            });
            level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut zombie = crate::entity::Entity::by_mob_type(
                crate::entity::mob::MobType::Zombie,
                Vec3::new(0.5, 70.0, 0.5),
            );
            zombie.id = 42;
            let zombie = breaker.then_some(&zombie);
            assert!(world.destroy_block_by(POS, true, 512, zombie));
            drop(world);
            let mut dropped: Vec<(i32, i32)> = level
                .entities_table()
                .iter()
                .filter_map(|entity| match &entity.kind {
                    crate::entity::EntityKind::Item(item) => {
                        Some((item.stack.item, item.stack.count))
                    }
                    _ => None,
                })
                .collect();
            dropped.sort_unstable();
            let causes = sink.drop_causes.lock().unwrap().clone();
            (dropped, causes)
        };
        let (dirt, stone) = (mc_bamboo_data::items::DIRT, mc_bamboo_data::items::STONE);
        let diamond = mc_bamboo_data::items::DIAMOND;
        let mut both = vec![(dirt, 1), (stone, 2)];
        both.sort_unstable();
        assert_eq!(destroy(0, None, false), (both.clone(), vec![]));
        assert_eq!(
            destroy(DROP, None, false),
            (both, vec![(DropCause::Block, None)])
        );
        assert_eq!(
            destroy(DROP, Some(vec![ItemStack::new(diamond, 1)]), false),
            (vec![(diamond, 1)], vec![(DropCause::Block, None)])
        );
        let (cleared, causes) = destroy(DROP, Some(Vec::new()), true);
        assert!(cleared.is_empty());
        assert_eq!(causes.len(), 1);
        assert_eq!(causes[0].0, DropCause::Entity);
        assert_eq!(causes[0].1, Some(42));
    }

    /// 黑曜石框架里放火：没人听时生成传送门；拒绝时只剩一团火。
    /// Fire inside an obsidian frame: unheard it lights a portal; refused it stays plain fire.
    #[test]
    fn a_refused_portal_leaves_plain_fire() {
        let light = |bits| {
            let mut level = TestLevel::new();
            let obsidian = BlockState(blocks::OBSIDIAN);
            for y in 65..=67 {
                level.set(BlockPos::new(-1, y, 0), obsidian);
                level.set(BlockPos::new(2, y, 0), obsidian);
            }
            for x in 0..=1 {
                level.set(BlockPos::new(x, 64, 0), obsidian);
                level.set(BlockPos::new(x, 68, 0), obsidian);
            }
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let fire = BlockPos::new(0, 65, 0);
            world.set_block_and_update(fire, BlockState(blocks::FIRE));
            drop(world);
            (level.get(fire).block_id(), seen(&sink))
        };
        let portal = BlockState(blocks::NETHER_PORTAL).block_id();
        assert_eq!(light(0), (portal, vec![]));
        let fire = BlockState(blocks::FIRE).block_id();
        assert_eq!(light(PORTAL), (fire, vec![PORTAL]));
    }

    /// 海龟蛋夜里裂开、蛙卵和嗅探兽蛋孵化：拒绝时蛋都留着，蛙卵和嗅探兽蛋重新排了计划刻。
    /// A turtle egg cracking at night and frogspawn and a sniffer egg hatching all keep their
    /// eggs when refused; frogspawn and the sniffer egg get a new scheduled tick.
    #[test]
    fn refused_hatching_keeps_the_eggs() {
        use crate::state::HATCH;
        let turtle = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.below(), BlockState(blocks::SAND));
            level.set(POS, BlockState(blocks::TURTLE_EGG));
            let sink = listen(&mut level, bits, None);
            // 孵化几率按世界时钟查时间线：夜里是 1.0。
            // The hatch chance reads the timeline at the world clock: 1.0 at night.
            level.clock_ticks = 21_100;
            let mut ticks = BlockTicks::new();
            crate::random_tick::random_tick(&mut level, &mut ticks, POS);
            (level.get(POS).get(HATCH), seen(&sink))
        };
        assert_eq!(turtle(0), (1, vec![]));
        assert_eq!(turtle(GROW), (0, vec![GROW]));

        let frogspawn = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.below(), BlockState(blocks::WATER));
            level.set(POS, BlockState(blocks::FROGSPAWN));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            BlockState(blocks::FROGSPAWN).tick(&mut world, POS);
            drop(world);
            let pending = ticks.has_scheduled_tick(POS, BlockState(blocks::FROGSPAWN).block_id());
            (level.get(POS).is(blocks::FROGSPAWN), pending, seen(&sink))
        };
        assert_eq!(frogspawn(0), (false, false, vec![]));
        assert_eq!(frogspawn(FADE), (true, true, vec![FADE]));

        let sniffer = |bits| {
            let mut level = TestLevel::new();
            let egg = BlockState(blocks::SNIFFER_EGG).with(HATCH, 2);
            level.set(POS, egg);
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            egg.tick(&mut world, POS);
            drop(world);
            let pending = ticks.has_scheduled_tick(POS, egg.block_id());
            (level.get(POS).is(blocks::SNIFFER_EGG), pending, seen(&sink))
        };
        assert_eq!(sniffer(0), (false, false, vec![]));
        assert_eq!(sniffer(FADE), (true, true, vec![FADE]));
    }

    /// 落下的沙子落地：没人听时放回沙子；拒绝时照 Paper 实体消失、不放方块也不掉物品。
    /// Falling sand lands unheard; refused it vanishes as in Paper, with no block and no drop.
    #[test]
    fn a_refused_landing_leaves_nothing() {
        let land = |bits| {
            let mut level = TestLevel::new();
            level.set(POS.below(), BlockState(blocks::STONE));
            let sink = listen(&mut level, bits, None);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut me = Entity::falling_block(POS, BlockState(blocks::SAND));
            let crate::entity::EntityKind::FallingBlock(data) = me.kind.clone() else {
                unreachable!("a falling block");
            };
            let command = Command::LandFallingBlock {
                data,
                entity_drops: true,
                land: crate::entity::ctx::LandFacts {
                    pos: POS,
                    current_state: BlockState::AIR,
                    is_concrete: false,
                    stuck_in_water: false,
                },
            };
            crate::entity::ctx::apply(command, &mut me, &mut world);
            drop(world);
            let items = level
                .entities_table()
                .iter()
                .filter(|entity| matches!(entity.kind, crate::entity::EntityKind::Item(_)))
                .count();
            (
                level.get(POS).is(blocks::SAND),
                me.removed,
                items,
                seen(&sink),
            )
        };
        assert_eq!(land(0), (true, true, 0, vec![]));
        assert_eq!(land(ENTITY_CHANGE), (false, true, 0, vec![ENTITY_CHANGE]));
    }
}
