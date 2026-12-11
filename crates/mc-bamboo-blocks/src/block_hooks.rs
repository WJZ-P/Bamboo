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
pub const EXPLODE: u16 = 1;
/// 活塞推拉。 / Piston moving blocks.
pub const PISTON: u16 = 2;
/// 流体流动。 / Fluid flowing into a cell.
pub const FLOW: u16 = 4;
/// 火烧毁方块。 / Fire burning a block.
pub const BURN: u16 = 8;
/// 火蔓延。 / Fire spreading.
pub const IGNITE: u16 = 16;
/// 原地生长。 / Growth in place or onto the plant's own column.
pub const GROW: u16 = 32;
/// 蔓延到别的格。 / Spread to another cell.
pub const SPREAD: u16 = 64;
/// 树叶消失。 / Leaves decaying.
pub const DECAY: u16 = 128;
/// 形成。 / A block forming.
pub const FORM: u16 = 256;
/// 消退。 / A block fading.
pub const FADE: u16 = 512;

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
    /// 天气、流体或环境让方块形成。 / A block forming from weather, fluids or surroundings.
    Form {
        /// 变化的格 / Cell.
        pos: BlockPos,
        /// 原状态 / Previous state.
        previous: BlockState,
        /// 拟写状态 / Proposed state.
        proposed: BlockState,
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
}

impl BlockChange<'_> {
    /// 这次变化对应的监听位。 / The subscription bit for this change.
    pub const fn bit(&self) -> u16 {
        match self {
            Self::Explode { .. } => EXPLODE,
            Self::Piston { .. } => PISTON,
            Self::Flow { .. } => FLOW,
            Self::Burn { .. } => BURN,
            Self::Ignite { .. } => IGNITE,
            Self::Grow { .. } => GROW,
            Self::Spread { .. } => SPREAD,
            Self::Decay { .. } => DECAY,
            Self::Form { .. } => FORM,
            Self::Fade { .. } => FADE,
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
            | Self::Fade { pos, .. } => *pos,
        }
    }
}

impl crate::world::World<'_> {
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

#[cfg(test)]
mod tests {
    use super::*;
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
    #[derive(Default)]
    struct Veto {
        seen: Mutex<Vec<u16>>,
        keep: Option<usize>,
    }
    impl BlockHooks for Veto {
        fn entity_event(&self, _: Subject, _: EntityEvent<'_>) -> bool {
            false
        }
        fn block_change(&self, _: &World<'_>, change: BlockChange<'_>) -> bool {
            self.seen.lock().unwrap().push(change.bit());
            match (change, self.keep) {
                (BlockChange::Explode { blocks, .. }, Some(keep)) => {
                    blocks.truncate(keep);
                    false
                }
                _ => true,
            }
        }
    }

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn listen(level: &mut TestLevel, bits: u16, keep: Option<usize>) -> Arc<Veto> {
        let sink = Arc::new(Veto {
            keep,
            ..Veto::default()
        });
        level.entities_table_mut().hooks = EntityHooks::new(0, sink.clone()).with_blocks(bits);
        sink
    }

    fn seen(sink: &Veto) -> Vec<u16> {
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
    fn blast(listener: Option<(u16, Option<usize>)>) -> (usize, Vec<u16>) {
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
}
