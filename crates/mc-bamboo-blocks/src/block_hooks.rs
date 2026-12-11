//! 世界自己发起的方块变化：爆炸、活塞、流体、火、生长、蔓延、树叶消失、形成和消退。
//!
//! 持岛的游戏层经 [`crate::entity::hooks::BlockHooks::block_change`] 裁定，拒绝时变化不落地。
//! 监听位在 `World::new` 时从 [`crate::entity::hooks::EntityHooks::blocks`] 抄进 `World`，
//! 事件点只测这一位；没人听时不构造事件、不改取数顺序。
//!
//! World-driven block changes, vetoed by the island owner through
//! [`crate::entity::hooks::BlockHooks::block_change`]. `World::new` copies the subscription
//! bits once; an event point only tests its bit and builds nothing when nobody listens.

use mc_bamboo_core::{BlockPos, Direction, Vec3};

use crate::{entity::EntityUid, state::BlockState};

/// 爆炸毁方块。 / Explosion destroying blocks.
pub const EXPLODE: u32 = 1;
/// 活塞推拉。 / Piston moving blocks.
pub const PISTON: u32 = 2;
/// 流体流动。 / Fluid flowing into a cell.
pub const FLOW: u32 = 4;
/// 火烧毁方块。 / Fire burning a block.
pub const BURN: u32 = 8;
/// 火蔓延。 / Fire spreading.
pub const IGNITE: u32 = 16;
/// 原地生长。 / Growth in place or onto the plant's own column.
pub const GROW: u32 = 32;
/// 蔓延到别的格。 / Spread to another cell.
pub const SPREAD: u32 = 64;
/// 树叶消失。 / Leaves decaying.
pub const DECAY: u32 = 128;
/// 形成。 / A block forming.
pub const FORM: u32 = 256;
/// 消退。 / A block fading.
pub const FADE: u32 = 512;
/// 生物或玩家改方块。 / A mob or player changing a block.
pub const ENTITY_CHANGE: u32 = 1 << 10;
/// 骨粉催熟。 / Bone meal growth.
pub const FERTILIZE: u32 = 1 << 11;
/// 耕地湿度。 / Farmland moisture.
pub const MOISTURE: u32 = 1 << 12;
/// 海绵吸水。 / Sponge absorbing water.
pub const SPONGE: u32 = 1 << 13;
/// 炼药锅变化。 / Cauldron changes.
pub const CAULDRON: u32 = 1 << 14;
/// 方块传送（龙蛋）。 / A block teleporting (dragon egg).
pub const TELEPORT: u32 = 1 << 15;
/// 蔓延以外的点火。 / Ignition from sources other than spreading fire.
pub const IGNITE_SOURCE: u32 = 1 << 16;
/// TNT 被点燃。 / TNT priming.
pub const PRIME: u32 = 1 << 17;
/// 树和大型蘑菇长成。 / Trees and huge mushrooms growing.
pub const STRUCTURE: u32 = 1 << 18;
/// 流体原地变高变低或干涸。 / Fluid changing level in place or drying up.
pub const LEVEL: u32 = 1 << 19;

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

/// 一次待定的方块变化。返回拒绝时调用方不写方块。 / A pending block change.
pub enum BlockChange<'a> {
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
    /// 龙蛋传送之前。 / Before a dragon egg teleports.
    Teleport {
        /// 原位置 / Origin.
        from: BlockPos,
        /// 目标位置 / Destination.
        to: BlockPos,
        /// 方块状态 / Block state.
        state: BlockState,
    },
}

impl BlockChange<'_> {
    /// 这次变化对应的监听位。 / The subscription bit for this change.
    pub const fn bit(&self) -> u32 {
        match self {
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
        }
    }

    /// 决定归属的那一格。 / The cell that decides ownership.
    pub fn anchor(&self) -> BlockPos {
        match self {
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
            | Self::Prime { pos, .. } => *pos,
            Self::Teleport { from, .. } => *from,
        }
    }
}

impl crate::world::World<'_> {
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

    /// 倒着写回被拒绝或删掉的格，不再触发连锁。 / Write back refused or dropped cells.
    fn restore(&mut self, changed: &[(BlockPos, BlockState)], all: bool, kept: &[BlockPos]) {
        for &(at, old) in changed.iter().rev() {
            if all || !kept.contains(&at) {
                self.set_block(
                    at,
                    old,
                    crate::world::UPDATE_CLIENTS | crate::world::UPDATE_SKIP_ALL_SIDEEFFECTS,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
    struct Veto {
        seen: Mutex<Vec<u32>>,
        actors: Mutex<Vec<EntityUid>>,
        keep: Option<usize>,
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
                _ => true,
            }
        }
    }

    const POS: BlockPos = BlockPos::new(0, 64, 0);
    /// 湿度事件位；`MOISTURE` 在这里是方块属性。 / The moisture bit; `MOISTURE` is the property here.
    const MOISTURE_BIT: u32 = super::MOISTURE;

    fn listen(level: &mut TestLevel, bits: u32, keep: Option<usize>) -> Arc<Veto> {
        let sink = Arc::new(Veto {
            keep,
            ..Veto::default()
        });
        level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
        sink
    }

    fn seen(sink: &Veto) -> Vec<u32> {
        sink.seen.lock().unwrap().clone()
    }

    fn random_tick(level: &mut TestLevel, pos: BlockPos) {
        crate::random_tick::random_tick(level, &mut BlockTicks::new(), pos);
    }

    /// 一块泥土，`explode_respawn_pillar` 在中间炸：没人听时炸掉一片，拒绝时一格不少，
    /// 只留一格时正好少一格。
    ///
    /// A dirt cube blown up in the middle: a veto keeps every block, trimming to one
    /// position breaks exactly one.
    fn blast(listener: Option<(u32, Option<usize>)>) -> (usize, Vec<u32>) {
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
    fn wheat_level(bits: u32, keep: Option<usize>) -> (TestLevel, Arc<Veto>) {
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
}
