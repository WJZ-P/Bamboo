//! 插件要的两样：抄一份盘上的区块，丢掉盘上的区块。都排在写的那条队里，之前交来的写全落了盘才轮到。
//!
//! What plugins ask of the disk: a copy of a stored chunk, and discarding one. Both go into the
//! queue of the writes, so everything handed over earlier has landed by their turn.
use super::{Cache, ChunkIo, READ_LIMIT, Request, kind_dir, unix_seconds};
use crate::{
    anvil::{AnvilError, CompressedCell, RegionPos, Unlisted},
    world_dir::WorldDir,
};
use mc_bamboo_core::ChunkPos;
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};

pub(super) type OnCopy = Box<dyn FnOnce(Result<StoredChunk, String>) + Send>;

/// 解开的区块和实体两份 NBT。 / The inflated chunk and entity NBT.
pub type Parts = (Option<Vec<u8>>, Option<Vec<u8>>);

/// 盘上的一块，还压着；解压留给要它的线程。
/// A stored chunk, still compressed; inflating is left to the thread that wants it.
#[derive(Default)]
pub struct StoredChunk {
    chunk: Option<CompressedCell>,
    entities: Option<CompressedCell>,
}

impl StoredChunk {
    /// 解出区块和实体两份 NBT。实体那份坏了当没有，和正常加载一样。
    /// Inflate the chunk and entity NBT. Damaged entities count as none, as when loading.
    pub fn unpack(self) -> Result<Parts, String> {
        let inflate = |cell: CompressedCell| cell.decompress(READ_LIMIT);
        let chunk = self.chunk.map(inflate).transpose();
        Ok((
            chunk.map_err(|error| error.to_string())?,
            self.entities.and_then(|cell| inflate(cell).ok()),
        ))
    }
}

impl ChunkIo {
    /// 抄一份盘上的区块。之前交来的写都先落盘，所以抄到的是最新存下的；`done` 在 IO 线程上调，
    /// 不要在里面干活。IO 线程没了时 `done` 直接丢掉。
    ///
    /// Copy a stored chunk. Writes handed over earlier land first, so the copy is what was saved
    /// last. `done` runs on the IO thread and must not do any work there; it is dropped uncalled
    /// when the thread is gone.
    pub fn copy_chunk(
        &self,
        pos: ChunkPos,
        done: impl FnOnce(Result<StoredChunk, String>) + Send + 'static,
    ) {
        let done = Box::new(done);
        self.send_request(Request::CopyChunk { pos, done });
    }

    /// 从 `region/`、`entities/`、`poi/` 里丢掉这个区块。三份要么都丢了，要么一份不动；
    /// 之后交来的读和写都排在它后面。
    ///
    /// Drop a chunk from `region/`, `entities/` and `poi/`, all three or none. Reads and writes
    /// handed over later come after it.
    pub fn discard_chunk(&self, pos: ChunkPos) -> Receiver<Result<(), String>> {
        let (done, result) = mpsc::channel();
        self.send_request(Request::Discard {
            pos,
            known: Arc::clone(&self.known),
            done,
        });
        result
    }
}

pub(super) fn read_stored(
    cache: &mut Cache,
    dir: &WorldDir,
    pos: ChunkPos,
) -> Result<StoredChunk, String> {
    let mut cell = |kind| -> Result<Option<CompressedCell>, String> {
        let folder = kind_dir(dir, cache.dim, kind);
        if !folder.join(RegionPos::of(pos).file_name()).exists() {
            return Ok(None);
        }
        let region = cache.file(dir, kind, pos).map_err(|e| e.to_string())?;
        match region.read_compressed(pos) {
            Err(AnvilError::MissingExternal) => Ok(None),
            result => result.map_err(|error| error.to_string()),
        }
    };
    Ok(StoredChunk {
        chunk: cell(0)?,
        entities: cell(1).unwrap_or_default(),
    })
}

/// 先把三份都从表头里去掉，都成了才放掉数据；有一份不成就把前面的放回去。区块本体最后去掉，
/// 中途断电留下的是没有实体的老区块，不会是配着老实体的新区块。
///
/// Take all three out of their headers first and let the data go only once that worked; on a
/// failure the earlier ones are put back. The chunk itself goes last, so losing power half way
/// leaves the old chunk without entities rather than a new one with the old entities.
pub(super) fn discard(cache: &mut Cache, dir: &WorldDir, pos: ChunkPos) -> Result<(), String> {
    let now = unix_seconds();
    let mut gone: Vec<(u8, Unlisted)> = Vec::with_capacity(3);
    for kind in [1, 2, 0] {
        let folder = kind_dir(dir, cache.dim, kind);
        if !folder.join(RegionPos::of(pos).file_name()).exists() {
            continue;
        }
        let file = cache.file(dir, kind, pos).map_err(|e| e.to_string());
        match file.and_then(|region| region.unlist(pos, now).map_err(|e| e.to_string())) {
            Ok(unlisted) => gone.push((kind, unlisted)),
            Err(error) => {
                for (kind, unlisted) in gone {
                    let file = cache.file(dir, kind, pos).map_err(|e| e.to_string());
                    let back = file
                        .and_then(|region| region.relist(pos, unlisted).map_err(|e| e.to_string()));
                    if let Err(error) = back {
                        tracing::error!(?pos, kind, %error, "could not put part of a chunk back after discarding it failed");
                    }
                }
                return Err(error);
            }
        }
    }
    for (kind, unlisted) in gone {
        if let Ok(region) = cache.file(dir, kind, pos) {
            region.release(pos, unlisted);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{CellWrite, tests::TempDir};
    use super::*;
    use std::fs;

    const POS: ChunkPos = ChunkPos { x: 3, z: -2 };

    fn world(name: &str) -> (TempDir, WorldDir) {
        let tmp = TempDir::new(name);
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        (tmp, dir)
    }

    fn write(io: &ChunkIo, seq: u64, chunk: Vec<u8>) {
        let cells = [chunk, b"entities".to_vec(), b"poi".to_vec()];
        io.submit_cells(POS, seq, cells.map(CellWrite::Write));
    }

    fn copy(io: &ChunkIo) -> Result<Parts, String> {
        let (send, copy) = mpsc::channel();
        io.copy_chunk(POS, move |stored| send.send(stored).unwrap());
        copy.recv().unwrap().and_then(StoredChunk::unpack)
    }

    /// 盘上的一份原样取出来，连 `poi/` 一起。 / Every stored part as it is, `poi/` included.
    fn stored(dir: &WorldDir) -> [Option<Vec<u8>>; 3] {
        let mut io = ChunkIo::open(dir).unwrap();
        io.submit_read(POS, 1, 1);
        io.flush().unwrap();
        let reply = io.try_recv();
        io.close();
        let Some(super::super::Reply::Read {
            chunk,
            entities,
            poi,
            ..
        }) = reply
        else {
            panic!("no read")
        };
        [chunk, entities, poi]
    }

    #[test]
    fn a_copy_holds_what_was_handed_over_before_it() {
        let (_tmp, dir) = world("copy");
        let mut io = ChunkIo::open(&dir).unwrap();
        assert_eq!(copy(&io), Ok((None, None)));
        write(&io, 1, b"old".to_vec());
        // 停着的时候再排一份新的，抄到的得是新的。
        // Another write queued while the thread is held: the copy must be the new one.
        let (ready, release) = io.pause_for_test();
        ready.recv().unwrap();
        write(&io, 2, b"new".to_vec());
        let (send, result) = mpsc::channel();
        io.copy_chunk(POS, move |stored| send.send(stored).unwrap());
        release.send(()).unwrap();
        let (chunk, entities) = result.recv().unwrap().unwrap().unpack().unwrap();
        assert_eq!(chunk.as_deref(), Some(&b"new"[..]));
        assert_eq!(entities.as_deref(), Some(&b"entities"[..]));
        io.close();
    }

    #[test]
    fn a_discarded_chunk_is_gone_from_all_three_files() {
        let (tmp, dir) = world("discard");
        let mut io = ChunkIo::open(&dir).unwrap();
        // 压不下去的一大块，外置成 `.mcc`。 / Incompressible, so it goes to an `.mcc` file.
        let mut seed = 1u64;
        let large = (0..3 << 20).map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 56) as u8
        });
        write(&io, 1, large.collect());
        let gone = io.discard_chunk(POS);
        assert_eq!(gone.recv().unwrap(), Ok(()));
        assert!(!io.known.lock().unwrap().contains(&POS));
        assert_eq!(copy(&io), Ok((None, None)));
        io.close();
        assert_eq!(stored(&dir), [None, None, None]);
        let left = fs::read_dir(tmp.0.join("region")).into_iter().flatten();
        assert!(
            left.flatten()
                .all(|f| f.path().extension().unwrap() == "mca")
        );

        // 丢完以后写的不受影响，再丢一次也算成。
        // What is written afterwards stays, and discarding nothing is fine.
        let mut io = ChunkIo::open(&dir).unwrap();
        assert_eq!(io.discard_chunk(POS).recv().unwrap(), Ok(()));
        let gone = io.discard_chunk(POS);
        write(&io, 9, b"again".to_vec());
        assert_eq!(gone.recv().unwrap(), Ok(()));
        io.submit_read(POS, 1, 1);
        io.close();
        assert_eq!(stored(&dir)[0].as_deref(), Some(&b"again"[..]));
    }

    /// 先抄一份再丢，这时有人走近、读插了队：抄到的还是丢之前的。
    /// Copy first, then discard, and someone walking up makes the read jump the queue: the copy is
    /// still of what was there before.
    #[test]
    fn a_copy_asked_for_before_a_discard_is_not_overtaken_by_it() {
        let (_tmp, dir) = world("copy-then-discard");
        let mut io = ChunkIo::open(&dir).unwrap();
        write(&io, 1, b"old".to_vec());
        io.flush().unwrap();
        let (ready, release) = io.pause_for_test();
        ready.recv().unwrap();
        let (send, copied) = mpsc::channel();
        io.copy_chunk(POS, move |stored| send.send(stored).unwrap());
        let gone = io.discard_chunk(POS);
        io.submit_read(POS, 1, 1);
        release.send(()).unwrap();
        let (chunk, _) = copied.recv().unwrap().unwrap().unpack().unwrap();
        assert_eq!(chunk.as_deref(), Some(&b"old"[..]));
        assert_eq!(gone.recv().unwrap(), Ok(()));
        io.close();
        assert_eq!(stored(&dir), [None, None, None]);
    }

    #[test]
    fn a_failed_discard_leaves_every_part() {
        let (_tmp, dir) = world("discard-fails");
        let mut io = ChunkIo::open(&dir).unwrap();
        write(&io, 1, b"chunk".to_vec());
        io.close();
        let before = stored(&dir);
        assert!(before.iter().all(Option::is_some));
        // 区块那份打不开。 / The chunk's file cannot be opened.
        let file = kind_dir(&dir, Default::default(), 0).join("r.0.-1.mca");
        let aside = file.with_extension("aside");
        fs::rename(&file, &aside).unwrap();
        fs::create_dir(&file).unwrap();
        let mut io = ChunkIo::open(&dir).unwrap();
        assert!(io.discard_chunk(POS).recv().unwrap().is_err());
        io.close();
        fs::remove_dir(&file).unwrap();
        fs::rename(&aside, &file).unwrap();
        assert_eq!(stored(&dir), before);

        // 保护着的不丢。 / A protected chunk is kept.
        let mut io = ChunkIo::open(&dir).unwrap();
        io.protect_chunk(POS);
        assert!(io.discard_chunk(POS).recv().unwrap().is_err());
        io.close();
        assert_eq!(stored(&dir), before);
    }
}
