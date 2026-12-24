//! 只给一个人看的方块。每个人自己记着，区块重发、真方块更新以后补上；点到时照真方块处理，那一格
//! 从此露出真的。
//!
//! Blocks only one player sees. Each player keeps their own; they go out again after the chunk is
//! resent or the real block updates. A click treats the real block, which that cell shows from then on.
use std::{collections::BTreeMap, sync::Arc};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_protocol::packet::play::BlockUpdate;

use super::super::*;
use crate::{links::encode_frames, player::Player};

/// 一个人最多看见多少格假方块。 / Most false blocks one player can see.
const MOST: usize = 65_536;

/// 一格假方块：谁放的、什么状态。 / A false block: whose it is and its state.
type Ghost = (usize, u32);

/// 一个人的假方块，没有时这一项整个是空的。
/// One player's false blocks; the whole entry is absent when there are none.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ghosts {
    dim: usize,
    chunks: BTreeMap<ChunkPos, BTreeMap<(i32, i32, i32), Ghost>>,
    count: usize,
}

fn key(pos: BlockPos) -> (i32, i32, i32) {
    (pos.y, pos.z, pos.x)
}

fn at((y, z, x): (i32, i32, i32)) -> BlockPos {
    BlockPos::new(x, y, z)
}

fn update(frames: &mut Vec<u8>, pos: BlockPos, state: u32) {
    frames.extend(encode_frames(&BlockUpdate {
        pos,
        state: state as i32,
    }));
}

impl Ghosts {
    fn set(&mut self, pos: BlockPos, ghost: Ghost) -> bool {
        let cells = self.chunks.entry(pos.chunk()).or_default();
        if self.count >= MOST && !cells.contains_key(&key(pos)) {
            return false;
        }
        self.count += usize::from(cells.insert(key(pos), ghost).is_none());
        true
    }

    /// 只撤这个插件放的，`None` 是不管谁放的。 / Takes away only this plugin's, or anyone's for `None`.
    fn unset(&mut self, pos: BlockPos, owner: Option<usize>) -> bool {
        let Some(cells) = self.chunks.get_mut(&pos.chunk()) else {
            return false;
        };
        let mine = |&(whose, _): &Ghost| owner.is_none_or(|owner| owner == whose);
        if !cells.get(&key(pos)).is_some_and(mine) {
            return false;
        }
        cells.remove(&key(pos));
        self.count -= 1;
        if cells.is_empty() {
            self.chunks.remove(&pos.chunk());
        }
        true
    }

    /// 这一块里的假方块编成帧。 / The false blocks of a chunk as frames.
    fn frames(&self, chunk: ChunkPos, only: impl Fn(BlockPos) -> bool) -> Vec<u8> {
        let mut frames = Vec::new();
        for (&pos, &(_, state)) in self.chunks.get(&chunk).into_iter().flatten() {
            if only(at(pos)) {
                update(&mut frames, at(pos), state);
            }
        }
        frames
    }
}

/// 真的这一格，带方块实体的内容。 / The real block with its block entity data.
fn real(r: &Region, frames: &mut Vec<u8>, pos: BlockPos) {
    let Some(state) = r.chunks.block(pos) else {
        return;
    };
    update(frames, pos, state);
    let data =
        crate::chunk_broadcast::block_entity_data_frames(&r.chunks, &r.block_entities, pos, state);
    frames.extend(data.into_iter().flatten());
}

/// 真方块要单独发给他了（点到、踩着站不住）：这一格不再是假的。没有假方块的人只多这一次判断。
/// The real block is about to be sent to one player, after a click or a missing foothold: the cell
/// is false no longer. Players without any pay this one check.
#[inline]
pub(crate) fn reveal(player: &mut Player, dim: DimId, pos: BlockPos) {
    if let Some(ghosts) = &mut player.ghosts
        && ghosts.dim == dim.index()
        && ghosts.unset(pos, None)
        && ghosts.count == 0
    {
        player.ghosts = None;
    }
}

/// 这一格他看到的是不是假的。没有假方块的人只多这一次判断。
/// Whether this cell is false to the player. Players without any pay this one check.
#[inline]
pub(crate) fn covers(player: &Player, dim: DimId, pos: BlockPos) -> bool {
    player.ghosts.as_ref().is_some_and(|ghosts| {
        let cells = ghosts.chunks.get(&pos.chunk());
        ghosts.dim == dim.index() && cells.is_some_and(|cells| cells.contains_key(&key(pos)))
    })
}

/// 整块重发、段更新以后补上假方块。没有假方块的人只多这一次判断。
/// Put the false blocks back after a chunk or a section update. Players without any pay this one
/// check.
#[inline]
pub(crate) fn again(
    player: &Player,
    links: &mut crate::links::Links,
    dim: DimId,
    chunk: ChunkPos,
    only: impl Fn(BlockPos) -> bool,
) {
    if let Some(ghosts) = &player.ghosts
        && ghosts.dim == dim.index()
    {
        let frames = ghosts.frames(chunk, only);
        if !frames.is_empty() {
            links.send_frames(player.id, &frames);
        }
    }
}

fn show(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    cells: &[(BlockPos, Option<u32>)],
) -> Result<(), Status> {
    let dim = r.dim.index();
    let mut ghosts = {
        let player = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        let mut ghosts = player.ghosts.take().unwrap_or_default();
        if ghosts.dim != dim {
            *ghosts = Ghosts {
                dim,
                ..Ghosts::default()
            };
        }
        ghosts
    };
    let (mut frames, mut result) = (Vec::new(), Ok(()));
    let player = &r.players[&id];
    for &(pos, state) in cells {
        let changed = match state {
            Some(state) => ghosts.set(pos, (owner, state)),
            None => ghosts.unset(pos, Some(owner)),
        };
        if !changed {
            if state.is_some() {
                result = Err(Status::REFUSED);
            }
            continue;
        }
        // 还没发给他的区块不用管，发的时候会带上。 / A chunk yet to be sent brings them along.
        if player.chunks.is_chunk_tracked(pos.chunk()) {
            match state {
                Some(state) => update(&mut frames, pos, state),
                None => real(r, &mut frames, pos),
            }
        }
    }
    r.links.send_frames(id, &frames);
    if ghosts.count != 0
        && let Some(player) = r.players.get_mut(&id)
    {
        player.ghosts = Some(ghosts);
    }
    result
}

/// 停用的插件留下的都撤掉，露出真方块。 / Take away what disabled plugins left, showing the real blocks.
pub(crate) fn reclaim(r: &mut Region, gone: &[usize]) {
    let mut left = Vec::new();
    for (&id, player) in &r.players {
        let Some(ghosts) = &player.ghosts else {
            continue;
        };
        for (owner, pos) in ghosts
            .chunks
            .values()
            .flatten()
            .map(|(&pos, &(owner, _))| (owner, at(pos)))
            .filter(|(owner, _)| gone.contains(owner))
        {
            left.push((id, owner, (pos, None)));
        }
    }
    for run in left.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let cells: Vec<_> = run.iter().map(|&(.., cell)| cell).collect();
        let _ = show(r, run[0].0, run[0].1, &cells);
    }
}

impl Call<'_, '_> {
    pub(super) fn show_ghosts(
        &mut self,
        owner: usize,
        player: Handle,
        dim: Handle,
        cells: &[abi::BlockWrite],
    ) -> Result<(), Status> {
        let viewer =
            player_id(player).ok_or_else(|| fail!(INVALID, "{player} is no player handle"))?;
        let dim = dimension(dim)?;
        let cells: Vec<_> = cells
            .iter()
            .filter_map(|cell| {
                let pos = checked_pos(cell.pos).ok()?;
                let state = (cell.state != abi::BLOCK_UNCHANGED).then_some(cell.state as u32);
                Some((pos, state))
            })
            .collect();
        let shared = self.shared()?;
        shared.note_ghosts();
        if let Ok((region, id)) = self.owned_region(player) {
            // 不在这个维度的人看不见，换维度时假方块也都忘了。
            // Someone in another dimension cannot see them; changing dimension forgets them all.
            return if region.dim == dim {
                show(region, id, owner, &cells).map_err(|status| match status {
                    Status::REFUSED => {
                        fail!(
                            REFUSED,
                            "player {player} sees too many false blocks already"
                        )
                    }
                    status => status,
                })
            } else {
                Ok(())
            };
        }
        if !shared.online(viewer) {
            return Err(fail!(GONE, "player {player} is not online"));
        }
        shared.deliver(Arc::new(move |r| {
            if r.dim == dim && r.players.contains_key(&viewer) {
                let _ = show(r, viewer, owner, &cells);
            }
        }))
    }
}
