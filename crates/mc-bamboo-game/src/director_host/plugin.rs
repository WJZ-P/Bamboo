//! 插件在后台读区块、丢掉区块要宿主办的那几件。
//! What reading and discarding chunks for plugins needs from the host.
use super::*;
use crate::{chunk_jobs::WholeChunk, save_session::PlayerSaves};
use mc_bamboo_storage::{chunk_io::StoredChunk, player_data::PlayerData};
use mc_bamboo_world::ticket::{FULL_CHUNK_LEVEL, generation_status};
use std::sync::mpsc::Receiver;

/// 一块现在能不能丢。 / Whether a chunk can be discarded now.
pub(crate) enum Discard {
    /// 有人看着或有票，或者这个世界不许。 / Watched or ticketed, or not allowed in this world.
    Refused,
    /// 还没收拾完：卸载、写盘在路上，或者 `/save-off`、备份正拦着写盘。
    /// Not settled yet: an unload or a write is under way, or `/save-off` or a backup holds writes.
    Later,
    /// 这个世界不存盘，已经丢掉了。 / This world is not saved, and the chunk is gone.
    Done,
    /// 交给 IO 线程了。 / Handed to the IO thread.
    Sent(Receiver<Result<(), String>>),
}

/// 不在岛上的一块在哪里。 / Where a chunk that is on no island is.
pub(crate) enum Whereabouts<'a> {
    /// 正在进出岛，过一刻再看。 / Entering or leaving an island; look again next tick.
    Moving,
    Parked(&'a RegionColumn),
    /// 只可能在盘上。 / On disk if anywhere.
    Away,
}

impl DirectorHost {
    /// 插件改过的玩家存档：写盘，也放进 `saves`，好让正要进服的人直接用。
    /// A player save edited by a plugin: write it, and put it into `saves` for someone about to
    /// join.
    pub(crate) fn replace_player_save(
        &mut self,
        person: uuid::Uuid,
        data: Box<PlayerData>,
        saves: &mut PlayerSaves,
    ) {
        self.assert_real_host();
        if let Some(io) = &self.io {
            let uuid = mc_bamboo_storage::world_dir::player_uuid_string(person.as_bytes());
            let copy = data.clone();
            let bytes = FileBytes::encoded_later(move || copy.to_gzip());
            let seq = io.submit_player_write(&uuid, bytes.clone());
            self.player_files
                .hold(&uuid, PlayerFile::Save, seq, bytes, true);
            saves.seen[PlayerFile::Save.slot()] = Some(seq);
        }
        saves.data = Some(data);
    }

    /// 丢掉一块：内存里的、盘上三份文件里的都不要了，下次加载从头生成。只在它已经卸载干净、没有写
    /// 在路上时才动手，所以失败时盘上的原样就是全部，什么都没少。
    ///
    /// Discard a chunk from memory and from all three files, so the next load generates it. It only
    /// acts once the chunk is fully unloaded with no write under way; on failure the disk still
    /// holds everything there was.
    pub(crate) fn discard_chunk(&mut self, pos: ChunkPos) -> Discard {
        self.assert_real_host();
        let level = self.director.tickets().loading_level(pos);
        if self.infinite_flat || level <= FULL_CHUNK_LEVEL || self.protected_chunks.contains(&pos) {
            return Discard::Refused;
        }
        match self.director.owner_at(pos) {
            // 旁边有人，它就一直留在岛上，等不到。
            // With someone nearby it stays on the island for as long as they do.
            Some(Owner::Region(_)) if generation_status(level).is_some() => {
                return Discard::Refused;
            }
            // 只替邻居记着阶段的记录手里什么也没有。
            // A record that only tracks a stage for its neighbours holds nothing.
            Some(Owner::Pipeline) if self.director.is_idle(pos) => {}
            None => {}
            Some(_) => return Discard::Later,
        }
        let Some(io) = &self.io else {
            self.parking.take(pos);
            self.forget_unloaded(pos);
            self.forget_discarded(pos);
            return Discard::Done;
        };
        if self.parking.contains(pos)
            || self.pending_writes.contains_key(&pos)
            || self.save_queue.get(pos).is_some()
            || io.has_in_flight_write(pos, 0)
            || !self.saves_enabled
        {
            return Discard::Later;
        }
        let result = io.discard_chunk(pos);
        self.forget_unloaded(pos);
        Discard::Sent(result)
    }

    /// 盘上的已经丢掉了。 / The one on disk is gone.
    pub(crate) fn forget_discarded(&mut self, pos: ChunkPos) {
        self.portal_index.record_positions(pos, Vec::new());
    }

    /// 盘上是哪一版，和生成到一半留下的。只能在它没有任务时清：交出去以后它可能又加载了，那时记的是新
    /// 的一块。没丢成也不要紧，少了这些只会多存一次。
    /// What the disk holds and leftovers of generation. Only while it has no task: once the discard
    /// is handed over the chunk may load again, and these are then about the new one. Losing them
    /// when the discard fails only costs one more save.
    fn forget_unloaded(&mut self, pos: ChunkPos) {
        self.saved_entities.remove(&pos);
        // 「盘上就是这一份」连同还没回执的都不算了：之后同一格的是新生成的一块。
        // What the disk is known to hold goes too, acknowledged or not: whatever sits here next is
        // generated anew.
        self.saved_revisions.remove(&pos);
        self.acked_revisions.retain(|_, (at, ..)| *at != pos);
        self.entity_writes.remove(&pos);
        self.stale_reads.remove(&pos);
        self.loaded_save_tick.remove(&pos);
        self.dirty_pending.remove(&pos);
        self.retry_dirty.remove(&pos);
        self.forget_generated(pos);
    }

    /// 生成到一半留下的，和盘上读来的半成品。 / Leftovers of generation and of half-built chunks read
    /// from disk.
    pub(super) fn forget_generated(&mut self, pos: ChunkPos) {
        self.partials.remove(&pos);
        self.feature_deltas.remove(&pos);
        self.generated_light.remove(&pos);
        self.generated_structures.remove(&pos);
        self.disk_upper_bytes.remove(&pos);
        self.disk_saved_after_features.remove(&pos);
        self.resumed_after_spawn.remove(&pos);
    }

    pub(crate) fn whereabouts(&self, pos: ChunkPos) -> Whereabouts<'_> {
        self.assert_real_host();
        if let Some(column) = self.parking.get(pos) {
            return Whereabouts::Parked(column);
        }
        // 哪儿都算加载着，这会儿找不到只是岛还没回来。
        // Everything counts as loaded there; not finding it only means its island is out.
        if self.infinite_flat {
            return Whereabouts::Moving;
        }
        match self.director.owner_at(pos) {
            Some(Owner::Region(_) | Owner::Delivering | Owner::Reclaiming | Owner::Saving) => {
                Whereabouts::Moving
            }
            _ => Whereabouts::Away,
        }
    }

    /// 抄盘上的一块，见 [`ChunkIo::copy_chunk`]。没接盘时把 `done` 还回来。
    /// Copy a stored chunk, see [`ChunkIo::copy_chunk`]. Gives `done` back without a disk.
    pub(crate) fn copy_stored<F>(&self, pos: ChunkPos, done: F) -> Option<F>
    where
        F: FnOnce(Result<StoredChunk, String>) + Send + 'static,
    {
        self.assert_real_host();
        let Some(io) = &self.io else {
            return Some(done);
        };
        io.copy_chunk(pos, done);
        None
    }

    /// 在别的线程上从头生成一块要的东西。 / What generating a chunk on another thread needs.
    pub(crate) fn whole_chunk(&self) -> WholeChunk {
        self.assert_real_host();
        WholeChunk {
            generator: self.generator.clone(),
            config: self.world_gen_config.clone(),
            spawn_mobs: self.spawn_mobs,
            spawn_monsters: self.spawn_monsters,
            time: self.generation_time,
        }
    }
}
