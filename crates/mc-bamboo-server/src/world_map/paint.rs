//! 画一个区域：只读变过的区块，和上次画的拼起来，重新算明暗，存进缓存。
//! Draw one region: read only the chunks that changed, put them into the last drawing, shade it
//! again and store it in the cache.

use std::{
    fs, io, thread,
    time::{Duration, Instant},
};

use mc_bamboo_storage::{
    anvil::{AnvilError, ENTRIES, RegionPos, RegionReader, Stamp},
    surface::SurfaceReader,
};

use super::{
    KEEP_FREE, LEVELS, Task,
    cache::{self, CacheFile, Head, Part},
    file_state,
    image::{Edge, Plane, SIDE, STEPS, png},
    just_now, region_cache,
};
use crate::backup;

/// 解开的区块最大这么多字节，和服务器读存档时一样。 / The largest uncompressed chunk, as the
/// server itself reads them.
const CHUNK_LIMIT: usize = 1 << 24;
/// 服务器开着时，忙这么久就歇一样久，读盘不连成一片。
/// With the server running, work this long and rest as long, so that disk reads leave gaps.
const BURST: Duration = Duration::from_millis(5);
/// 每画这么多个看一眼磁盘还剩多少。 / Check the free disk space once in this many drawings.
const CHECK_DISK_EVERY: u32 = 32;

#[derive(Default)]
pub struct Painter {
    surfaces: SurfaceReader,
    drawn: u32,
}

pub struct Drawn {
    pub head: Head,
    /// 缓存变大了多少字节。 / How many bytes the cache grew by.
    pub grown: i64,
    /// 北边那个区域的缓存读不出来。 / The cached northern neighbour could not be read.
    pub north_lost: bool,
}

pub enum Failed {
    /// 中途叫停。 / Told to stop half way.
    Stopped,
    /// 区域文件打不开。 / The region file cannot be opened.
    Region,
    /// 画好的存不下来。 / The drawing cannot be stored.
    Cache(String),
}

impl From<AnvilError> for Failed {
    fn from(_: AnvilError) -> Self {
        Self::Region
    }
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Self {
        Self::Cache(error.to_string())
    }
}

/// 上次画的。 / The last drawing.
struct Last {
    head: Head,
    stamps: [Option<Stamp>; ENTRIES],
    file: CacheFile,
}

impl Last {
    fn open(task: &Task) -> Option<Self> {
        let path = region_cache(&task.cache, &task.dim, task.at);
        let mut file = CacheFile::open(&path, task.world)?;
        let stamps = cache::stamps_from_bytes(&file.read(Part::Stamps)?)?;
        let head = file.head;
        Some(Self { head, stamps, file })
    }

    fn plane(&mut self) -> Option<Plane> {
        if self.head.version == 0 {
            return Some(Plane::empty());
        }
        Plane::unpack(&self.file.read(Part::Plane)?)
    }
}

impl Painter {
    pub fn draw(
        &mut self,
        task: &Task,
        gentle: impl Fn() -> bool,
        stop: impl Fn() -> bool,
    ) -> Result<Drawn, Failed> {
        if stop() {
            return Err(Failed::Stopped);
        }
        let at = RegionPos {
            x: task.at.0,
            z: task.at.1,
        };
        // 先记文件的样子再读：之后写进来的下次看得出来。
        // Note the state of the file before reading it, so that later writes are noticed.
        let from = fs::metadata(task.folder.join(at.file_name())).map_err(|_| Failed::Region)?;
        let from = file_state(&from);
        let mut region = RegionReader::open(&task.folder, at)?;
        let stamps = region.stamps();
        let fresh = |stamp: &Stamp| just_now(Duration::from_secs(stamp.written as u32 as u64));
        // 头里的时间是排队等写时记的，存一大批时可能早就过了几秒。超大的区块不能只看它：文件刚动过，
        // `.mcc` 就可能还是旧的，而头不会再变，读错了就一直错下去。
        // The times in the header are from when the writes were queued, which can be long before
        // they happen in a large save. That is not enough for an oversized chunk: with the file
        // just touched its `.mcc` may still be the old one, and since the header will not change
        // again a wrong read would stay.
        let touched = fs::metadata(task.folder.join(at.file_name())).map_err(|_| Failed::Region)?;
        let touched = just_now(Duration::from_nanos(file_state(&touched).modified));

        let mut last = task.region.stored.then(|| Last::open(task)).flatten();
        let unchanged = last.as_ref().is_some_and(|last| {
            let same = last.stamps.iter().zip(&stamps);
            let same = same.filter(|(old, new)| old != new).count() == 0;
            let north = match &task.north {
                Some(north) if north.stored => north.south == last.head.north,
                Some(_) => true,
                None => last.head.north == 0,
            };
            same && north
        });
        if let Some(last) = last.as_ref().filter(|_| unchanged) {
            let again = just_now(Duration::from_nanos(from.modified));
            return Ok(Drawn {
                head: Head {
                    from,
                    again,
                    ..last.head
                },
                grown: 0,
                north_lost: false,
            });
        }

        let plane = last.as_mut().and_then(Last::plane);
        let mut done = match &last {
            Some(last) if plane.is_some() => last.stamps,
            _ => [None; ENTRIES],
        };
        let mut plane = plane.unwrap_or_else(Plane::empty);
        let mut again = just_now(Duration::from_nanos(from.modified));
        let mut changed: Vec<usize> = (0..ENTRIES).filter(|&i| stamps[i] != done[i]).collect();
        // 按在文件里的先后读。 / Read in the order of the file.
        changed.sort_by_key(|&i| stamps[i].map(|stamp| stamp.offset as u32));
        let mut pace = Pace::new(gentle);
        for i in changed {
            if stop() {
                return Err(Failed::Stopped);
            }
            match &stamps[i] {
                None => plane.put(i, None),
                Some(stamp) if fresh(stamp) || touched && region.is_external(at.chunk(i)) => {
                    again = true;
                    continue;
                }
                // 读不出来的留着上次的样子。要是正好撞上在写，头也变了，下次会再读。
                // What cannot be read keeps its last look. If it was being written just now, the
                // header has changed too and it is read again next time.
                Some(_) => {
                    let pos = at.chunk(i);
                    if let Ok(Some(bytes)) = region.read(pos, CHUNK_LIMIT)
                        && let Ok(surface) = self.surfaces.read(&bytes, pos, task.roof)
                    {
                        plane.put(i, surface.as_ref());
                    }
                }
            }
            done[i] = stamps[i];
            pace.rest();
        }
        drop(region);

        let (north, north_lost) = self.north(task);
        let north_hash = north
            .as_ref()
            .map_or(0, |edge| cache::hash(&edge.to_bytes()));
        let mut pictures: [Vec<u8>; LEVELS] = Default::default();
        let mut packed = Vec::new();
        let south = plane.south().to_bytes();
        let mut version = 0;
        if !plane.is_empty() {
            for (level, picture) in pictures.iter_mut().enumerate() {
                let pixels = plane.shade(level, north.as_ref());
                *picture = png(&pixels, SIDE / STEPS[level])?;
            }
            packed = plane.pack()?;
            // JS 的数存得下 53 位。 / JS numbers hold 53 bits.
            version = (cache::hash(&pictures.concat()) >> 12).max(1);
        }
        let head = Head {
            world: task.world,
            version,
            from,
            again,
            south: cache::hash(&south),
            north: north_hash,
        };
        if self.drawn.is_multiple_of(CHECK_DISK_EVERY)
            && backup::free_space(&task.server_dir).is_some_and(|free| free < KEEP_FREE)
        {
            return Err(Failed::Cache("the disk is almost full".to_owned()));
        }
        self.drawn = self.drawn.wrapping_add(1);
        let path = region_cache(&task.cache, &task.dim, task.at);
        let before = fs::metadata(&path).map_or(0, |meta| meta.len());
        let [near, middle, far] = &pictures;
        let stamps = cache::stamps_to_bytes(&done);
        let size = cache::write(&path, &head, [near, middle, far, &south, &stamps, &packed])?;
        pace.rest();
        Ok(Drawn {
            head,
            grown: size as i64 - before as i64,
            north_lost,
        })
    }

    /// 北边那个区域最南边的一排。它还没画过就只读它那一排区块，画的先后不影响结果。
    ///
    /// The southernmost row of the region to the north. If that is not drawn yet, only its row of
    /// chunks is read, so the order of drawing makes no difference.
    fn north(&mut self, task: &Task) -> (Option<Edge>, bool) {
        let Some(north) = &task.north else {
            return (None, false);
        };
        let at = (task.at.0, task.at.1 - 1);
        if north.stored {
            let file = CacheFile::open(&region_cache(&task.cache, &task.dim, at), task.world);
            if let Some(edge) = file.and_then(|mut file| Edge::from_bytes(&file.read(Part::South)?))
            {
                return (Some(edge), false);
            }
        }
        let at = RegionPos { x: at.0, z: at.1 };
        let Ok(mut region) = RegionReader::open(&task.folder, at) else {
            return (None, north.stored);
        };
        let edge = Edge::of((ENTRIES - 32..ENTRIES).map(|i| {
            let pos = at.chunk(i);
            let bytes = region.read(pos, CHUNK_LIMIT).ok()??;
            self.surfaces.read(&bytes, pos, task.roof).ok()?
        }));
        (Some(edge), north.stored)
    }
}

/// 干一阵歇一阵。 / Works in bursts with rests between them.
struct Pace<F> {
    gentle: F,
    since: Instant,
}

impl<F: Fn() -> bool> Pace<F> {
    fn new(gentle: F) -> Self {
        Self {
            gentle,
            since: Instant::now(),
        }
    }

    fn rest(&mut self) {
        let worked = self.since.elapsed();
        if worked < BURST {
            return;
        }
        if (self.gentle)() {
            thread::sleep(worked);
        }
        self.since = Instant::now();
    }
}
