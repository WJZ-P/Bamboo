//! 世界发起的方块事件：在持岛线程的串行落地处分发，回调只读方块。
//! World-driven block events, dispatched where the owning island writes serially; read-only.
use super::*;
use mc_bamboo_blocks::block_hooks::BlockChange;

/// 方块事件回调能看到的世界：只读方块，爆炸时带着可收窄的格列表。
/// The world a block event callback sees: read-only blocks, plus the explosion list.
pub(super) struct BlockAccess<'a, 'w> {
    pub(super) world: &'a BlockWorld<'w>,
    pub(super) dim: DimId,
    pub(super) blast: Option<Blast<'a>>,
}

/// 爆炸要破坏的格和本监听器尚未提交的修改。
/// The explosion's cells and this listener's pending edit.
pub(super) struct Blast<'a> {
    cells: &'a mut Vec<BlockPos>,
    pending: Option<Vec<BlockPos>>,
}

impl Blast<'_> {
    fn current(&self) -> &[BlockPos] {
        self.pending.as_deref().unwrap_or(self.cells)
    }
}

impl BlockAccess<'_, '_> {
    pub(super) fn exploded_count(&self) -> Result<usize, Status> {
        self.blast
            .as_ref()
            .map(|b| b.current().len())
            .ok_or(Status::UNAVAILABLE)
    }
    pub(super) fn exploded_block(&self, index: usize) -> Option<abi::BlockPos> {
        self.blast
            .as_ref()
            .and_then(|b| b.current().get(index))
            .map(|&p| position(p))
    }
    /// 只允许收窄：每格都在当前列表里且不重复。 / Only narrowing: listed and unique cells.
    pub(super) fn set_exploded_blocks(&mut self, kept: &[abi::BlockPos]) -> Status {
        let Some(blast) = &mut self.blast else {
            return Status::UNAVAILABLE;
        };
        let current = blast.current();
        let mut taken = vec![false; current.len()];
        let mut next = Vec::with_capacity(kept.len());
        for cell in kept {
            let pos = BlockPos::new(cell.x, cell.y, cell.z);
            let Some(index) = current.iter().position(|&p| p == pos) else {
                return Status::INVALID;
            };
            if std::mem::replace(&mut taken[index], true) {
                return Status::INVALID;
            }
            next.push(pos);
        }
        blast.pending = Some(next);
        Status::OK
    }
    pub(super) fn finish_listener(&mut self, accept: bool) {
        if let Some(blast) = &mut self.blast
            && let Some(kept) = blast.pending.take()
            && accept
        {
            *blast.cells = kept;
        }
    }
    pub(super) fn read_block(&self, dim: Handle, pos: BlockPos) -> Option<Handle> {
        (self.dim.index() as u64 == dim
            && self.world.level().chunk_is_loaded(pos.chunk())
            && self.world.is_inside_build_height(pos.y))
        .then(|| u64::from(self.world.block_state(pos).0))
    }
}

fn state(state: BlockState) -> Handle {
    u64::from(state.0)
}

fn cells(cells: &[BlockPos]) -> Vec<abi::BlockPos> {
    cells.iter().map(|&p| position(p)).collect()
}

fn bytes(cells: &[abi::BlockPos]) -> abi::Bytes {
    abi::Bytes {
        ptr: cells.as_ptr().cast(),
        len: size_of_val(cells),
    }
}

impl EntityBridge {
    /// 把一次方块变化交给 `owner` 所在岛的监听器，返回是否拒绝。
    /// Hand one block change to `owner`'s listeners; returns whether it is vetoed.
    pub(super) fn block_change(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        change: BlockChange<'_>,
    ) -> bool {
        let d = dim.index() as u64;
        match change {
            BlockChange::Explode {
                center,
                power,
                source,
                source_type,
                blocks,
            } => {
                let mut e = abi::BlockExplode {
                    header: header::<abi::BlockExplode>(),
                    location: abi::Location {
                        dimension: d,
                        x: center.x,
                        y: center.y,
                        z: center.z,
                    },
                    power,
                    source_type: source_type.unwrap_or(-1),
                    source: source.map_or(0, |uid| handle(PlayerId(uid))),
                };
                let blast = Blast {
                    cells: blocks,
                    pending: None,
                };
                self.run(owner, world, dim, Some(blast), |hooks, ctx, lease| unsafe {
                    hooks.dispatch_explode(&mut e, ctx, lease);
                    e.header.flags
                })
            }
            BlockChange::Piston {
                pos,
                direction,
                extending,
                moved,
                destroyed,
            } => {
                let (moved, destroyed) = (cells(moved), cells(destroyed));
                self.event(
                    owner,
                    world,
                    dim,
                    abi::PistonMove {
                        header: header::<abi::PistonMove>(),
                        dimension: d,
                        pos: position(pos),
                        direction: direction.id() as u8,
                        extending: u8::from(extending),
                        moved: bytes(&moved),
                        destroyed: bytes(&destroyed),
                    },
                )
            }
            BlockChange::Flow {
                from,
                to,
                direction,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::FluidFlow {
                    header: header::<abi::FluidFlow>(),
                    dimension: d,
                    from: position(from),
                    to: position(to),
                    direction: direction.id() as u8,
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Burn {
                fire,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockBurn {
                    header: header::<abi::BlockBurn>(),
                    dimension: d,
                    fire: position(fire),
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Ignite {
                fire,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::FireSpread {
                    header: header::<abi::FireSpread>(),
                    dimension: d,
                    fire: position(fire),
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Grow {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockGrow {
                    header: header::<abi::BlockGrow>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Spread {
                source,
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockSpread {
                    header: header::<abi::BlockSpread>(),
                    dimension: d,
                    source: position(source),
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Decay { pos, state: leaves } => self.event(
                owner,
                world,
                dim,
                abi::LeavesDecay {
                    header: header::<abi::LeavesDecay>(),
                    dimension: d,
                    pos: position(pos),
                    state: state(leaves),
                },
            ),
            BlockChange::Form {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockForm {
                    header: header::<abi::BlockForm>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
            BlockChange::Fade {
                pos,
                previous,
                proposed,
            } => self.event(
                owner,
                world,
                dim,
                abi::BlockFade {
                    header: header::<abi::BlockFade>(),
                    dimension: d,
                    pos: position(pos),
                    previous: state(previous),
                    proposed: state(proposed),
                },
            ),
        }
    }

    fn event<E: Event>(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        mut e: E,
    ) -> bool {
        self.run(owner, world, dim, None, |hooks, ctx, lease| unsafe {
            hooks.dispatch(&mut e, ctx, lease);
            e.header().flags
        })
    }

    fn run(
        &self,
        owner: &EntityBridge,
        world: &BlockWorld<'_>,
        dim: DimId,
        blast: Option<Blast<'_>>,
        dispatch: impl FnOnce(&HookTable, &mut Call<'_, '_>, Option<&Lease>) -> u16,
    ) -> bool {
        let lease = owner.lease();
        let mut ctx = Call {
            local: Some(owner),
            access: Access::Blocks(BlockAccess { world, dim, blast }),
            now: owner.now(),
            chat: None,
            effects: Vec::new(),
        };
        let flags = dispatch(&self.session().hooks, &mut ctx, lease.as_deref());
        self.append(ctx.effects);
        flags & abi::CANCELLED != 0
    }
}
