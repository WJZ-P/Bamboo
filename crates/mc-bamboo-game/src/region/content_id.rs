//! 盘上是不是已经有这个区块现在的内容，对应官方 `ChunkAccess.isUnsaved`。
//!
//! 官方卸载和全量存盘都先问 `isUnsaved`，没改过的不写。Bamboo 的改动标记分散在岛、主控的积压和
//! 在途的写里，逐处去查漏一处就丢东西，所以换个问法：给每一份内容一个编号（[`ContentId`]）。
//!
//! - 岛上拍整柱快照时，把那一刻的编号记在区块上，也跟着快照走；写成功的回执把它记成「盘上的是
//!   这一份」（主控的 `saved_revisions`）。
//! - 之后方块版本号变了、上层有任何标记，编号就作废，下一次拍快照或者卸载时换新的。
//! - 卸载时编号跟着盒子走。和盘上的那一份相同才不用写；别的情况，包括说不准的，一律整柱写。
//!
//! 编号全进程唯一、不重复使用，所以岛拆合、换岛、重新加载以后也不会认错。
//!
//! Does the disk already hold what this chunk holds now (vanilla `ChunkAccess.isUnsaved`)?
//! Change marks live on islands, in the master's backlog and in writes under way; checking every
//! one of those would lose data at the first one forgotten. Instead every distinct content gets
//! an id: a whole snapshot records the chunk's current id and carries it, and the ack of its write
//! makes that the content on disk. A new block revision or any upper-layer mark voids the id.
//! An unloading box carries its id, and only a match with the disk skips the write; anything
//! else, doubt included, writes the whole chunk. Ids are never reused within the process, so
//! splits, merges and reloads cannot confuse them.

use std::sync::atomic::{AtomicU64, Ordering};

use mc_bamboo_core::ChunkPos;

use super::Region;

/// 区块某一份内容的编号，只比较相不相等。 / The id of one content of a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContentId(u64);

impl ContentId {
    /// 就是盘上那一份：刚读出来，或者刚核实过。
    /// Exactly what the disk holds: just read from it, or just found to match.
    pub(crate) const ON_DISK: Self = Self(0);

    /// 一份新内容。 / A new content.
    pub(crate) fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// 改坏确认用：测试按位挑几种来源故意漏掉（`Dirty::missed`）。
/// Break-it checks: a test drops some of these sources on purpose (`Dirty::missed`).
pub(crate) mod miss {
    /// 方块、光照版本号。 / Block and light revisions.
    pub(crate) const BLOCKS: u16 = 1;
    /// 上层内容的标记。 / Upper-layer marks.
    pub(crate) const CONTENT: u16 = 1 << 1;
    /// 表自己记的兜底。 / The tables' own backstop.
    pub(crate) const TOUCHED: u16 = 1 << 2;
    pub(crate) const BLOCK_TICKS: u16 = 1 << 3;
    pub(crate) const BLOCK_ENTITIES: u16 = 1 << 4;
    pub(crate) const POI: u16 = 1 << 5;
    pub(crate) const ENTITIES: u16 = 1 << 6;
    pub(crate) const GROWTH: u16 = 1 << 7;
}

impl Region {
    /// 刚给这个区块拍了整柱快照：那一份内容的编号。
    /// The chunk was just snapshot whole: the id of that content.
    pub(crate) fn snapshot_content(&mut self, pos: ChunkPos) -> ContentId {
        let grown = self.dirty.encoded_whole(pos);
        if self.take_touched(pos) || grown {
            self.dirty.forget_content(pos);
        }
        let revision = self.chunks.revision(pos);
        self.dirty.content(pos, revision).unwrap_or_else(|| {
            let id = ContentId::fresh();
            self.dirty.set_content(pos, revision, id);
            id
        })
    }

    /// 区块要卸载了，各表还没搬空：它现在的内容是哪一份。有一点改过、说不准的都是新的一份。
    /// The chunk is about to unload, its tables still full: the id of its content, a fresh one if
    /// anything changed or is in doubt.
    pub(crate) fn unload_content(&mut self, pos: ChunkPos) -> ContentId {
        let counts = |source| !self.dirty.misses(source);
        let changed = (self.dirty.pending_contains(pos) && counts(miss::CONTENT))
            || (self.dirty.owes_growth(pos) && counts(miss::GROWTH))
            || (self.block_ticks.dirty_contains(pos) && counts(miss::BLOCK_TICKS))
            || (self.block_entities.owes_save(pos) && counts(miss::BLOCK_ENTITIES))
            || (self.poi.dirty_chunks().contains(&pos) && counts(miss::POI))
            || (self.redstone.touched(pos) && counts(miss::TOUCHED));
        let touched = self.take_touched(pos);
        if changed || touched {
            return ContentId::fresh();
        }
        self.dirty
            .content(pos, self.chunks.revision(pos))
            .unwrap_or_else(ContentId::fresh)
    }

    /// 几张上层的表自己记的「写过没有」，取走。 / Take what the upper-layer tables noted themselves.
    pub(super) fn take_touched(&mut self, pos: ChunkPos) -> bool {
        let touched = self.containers.take_touched(pos)
            | self.block_items.take_touched(pos)
            | self.command_blocks.take_touched(pos)
            | self.lecterns.take_touched(pos)
            | self.redstone.take_touched(pos);
        touched && !self.dirty.misses(miss::TOUCHED)
    }
}
