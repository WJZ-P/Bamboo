use std::{fs::OpenOptions, io::Read, io::Write};

use flate2::read::ZlibDecoder;
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::{block_by_name, blocks};
use mc_bamboo_game::{
    PlayerId,
    map::{MapItemSavedData, update_colors},
};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile},
    chunk_nbt::{ChunkEncodeExtra, encode_bytes},
};
use mc_bamboo_world::{store::ChunkStore, ticket::ChunkStatus};
use tempfile::TempDir;

use super::*;

const OVERWORLD: &str = "minecraft:overworld";
/// 早就写好了的。 / Written long ago.
const LONG_AGO: i32 = 1_700_000_000;

/// 一个服务器目录，里面有一个世界。 / A server directory with one world in it.
struct Server {
    dir: TempDir,
    world: PathBuf,
    map: WorldMap,
}

impl Server {
    fn new(world: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let world = dir.path().join(world);
        fs::create_dir_all(region_folder(&world, OVERWORLD)).unwrap();
        Self {
            dir,
            world,
            map: WorldMap::default(),
        }
    }

    fn place(&self) -> Place<'_> {
        Place {
            server_dir: self.dir.path(),
            world_dir: &self.world,
            running: false,
        }
    }

    fn region(&self, dim: &str, at: ChunkPos) -> RegionFile {
        let folder = region_folder(&self.world, dim);
        let path = folder.join(RegionPos::of(at).file_name());
        RegionFile::open(path, folder, RegionCompression::Zlib).unwrap()
    }

    fn write(&self, at: ChunkPos, bytes: &[u8], written: i32) {
        self.region(OVERWORLD, at)
            .write(at, Some(bytes), written)
            .unwrap();
        self.settled(OVERWORLD, at);
    }

    /// 文件时间改成早就写好了的，不用真的等。 / Backdate the file instead of waiting.
    fn settled(&self, dim: &str, at: ChunkPos) {
        let path = region_folder(&self.world, dim).join(RegionPos::of(at).file_name());
        let file = OpenOptions::new().write(true).open(path).unwrap();
        let written = SystemTime::now() - Duration::from_secs(60);
        file.set_modified(written).unwrap();
    }

    /// 重新看一遍文件，不等那一秒。 / Look at the files again without waiting out the second.
    fn index(&self) -> Index {
        self.index_of(OVERWORLD)
    }

    fn index_of(&self, dim: &str) -> Index {
        if let Some(open) = &mut lock(&self.map.0.state).open {
            open.dims.values_mut().for_each(|known| known.looked = None);
        }
        self.map.index(self.place(), dim).unwrap()
    }

    /// 一直到全画完。 / Until everything is drawn.
    fn drawn(&self) -> Index {
        self.drawn_of(OVERWORLD)
    }

    fn drawn_of(&self, dim: &str) -> Index {
        for _ in 0..2000 {
            let index = self.index_of(dim);
            if index.pending == 0 {
                return index;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let state = lock(&self.map.0.state);
        let known = &state.open.as_ref().unwrap().dims[dim].regions;
        panic!("the map never finished: {:?} {known:?}", state.resting);
    }

    fn tile(&self, level: usize, x: i32, z: i32) -> Option<Vec<u8>> {
        self.map
            .tile(self.place(), OVERWORLD, level, x, z)
            .unwrap()
            .map(|png| pixels(&png))
    }

    fn cached(&self) -> Vec<PathBuf> {
        let all = files(&cache_root(self.dir.path()), usize::MAX);
        all.into_iter().map(|(path, _)| path).collect()
    }
}

/// PNG 里的调色板下标，也就是地图物品存的那种颜色字节。
/// The palette indices of a PNG, which are the colour bytes a map item stores.
fn pixels(png: &[u8]) -> Vec<u8> {
    let mut rest = &png[8..];
    let mut packed = Vec::new();
    while let Some((len, after)) = rest.split_first_chunk() {
        let len = u32::from_be_bytes(*len) as usize;
        if &after[..4] == b"IDAT" {
            packed.extend_from_slice(&after[4..4 + len]);
        }
        rest = &after[len + 8..];
    }
    let side = u32::from_be_bytes(png[16..20].try_into().unwrap()) as usize;
    let mut rows = Vec::new();
    ZlibDecoder::new(&packed[..])
        .read_to_end(&mut rows)
        .unwrap();
    assert_eq!(rows.len(), (side + 1) * side);
    let rows = rows.chunks_exact(side + 1);
    rows.flat_map(|row| row[1..].iter().copied()).collect()
}

fn block(name: &str) -> u32 {
    block_by_name(name).unwrap().default_state
}

/// 一个区块，铺着同一种方块。 / A chunk covered in one kind of block.
fn paved(at: ChunkPos, state: u32) -> Vec<u8> {
    let mut store = ChunkStore::flat();
    for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
        store.set_block(BlockPos::new(x, -60, z), state);
    }
    encoded(&mut store, ChunkPos::new(0, 0), at, ChunkStatus::Full)
}

fn encoded(store: &mut ChunkStore, from: ChunkPos, at: ChunkPos, status: ChunkStatus) -> Vec<u8> {
    store.finish_light_updates();
    let column = store.take_column(from).unwrap();
    let extra = ChunkEncodeExtra {
        chunk_pos: at,
        status: Some(status),
        ..Default::default()
    };
    encode_bytes(&column, &extra).unwrap()
}

const STONE: u8 = 11;
const WATER: u8 = 12;

fn origin(pixels: Option<Vec<u8>>) -> Option<u8> {
    pixels.map(|pixels| pixels[0] >> 2)
}

/// 和游戏里的地图物品在同一个世界里逐像素一样，三种比例都是，跨区域的边也是。
/// Pixel for pixel the same as the map item in the same world, at all three scales and across the
/// borders between regions.
#[test]
fn every_pixel_matches_the_map_item() {
    let server = Server::new("world");
    let mut store = ChunkStore::flat();
    let tops = [
        blocks::STONE,
        blocks::WATER,
        block("minecraft:oak_leaves"),
        block("minecraft:sand"),
        block("minecraft:seagrass"),
        block("minecraft:glass"),
    ];
    let mut seed = 77u64;
    let mut random = |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below) as i32
    };
    for (x, z) in (-64..64).flat_map(|x| (-80..64).map(move |z| (x, z))) {
        if random(3) != 0 {
            let height = 1 + random(4) * random(3);
            let top = tops[((x >> 3) + (z >> 3) * 5 + random(2)).rem_euclid(6) as usize];
            for y in 0..height {
                store.set_block(BlockPos::new(x, -60 + y, z), top);
            }
        }
    }
    let maps = [0, 2, 4].map(|scale| {
        let mut map = MapItemSavedData::create_fresh(0.0, 0.0, scale, true, false, OVERWORLD);
        for _ in 0..16 {
            update_colors(&mut map, PlayerId(1), 0.5, 0.5, OVERWORLD, &store);
        }
        map
    });
    for (x, z) in (-4..4).flat_map(|x| (-5..4).map(move |z| (x, z))) {
        let at = ChunkPos::new(x, z);
        let bytes = encoded(&mut store, at, at, ChunkStatus::Full);
        server.write(at, &bytes, LONG_AGO);
    }
    let index = server.drawn();
    assert_eq!(index.dims, [OVERWORLD]);
    let places: Vec<_> = index.regions.iter().map(|&(x, z, _)| (x, z)).collect();
    assert_eq!(places, [(-1, -1), (-1, 0), (0, -1), (0, 0)]);

    for (level, map) in maps.iter().enumerate() {
        let step = image::STEPS[level] as i32;
        let side = image::SIDE as i32 / step;
        let tiles: BTreeMap<_, _> = places
            .iter()
            .map(|&(x, z)| ((x, z), server.tile(level, x, z).unwrap()))
            .collect();
        let mut compared = 0;
        for (px, pz) in (0..128).flat_map(|x| (0..128).map(move |z| (x, z))) {
            let x = map.center_x / step + px - 64;
            let z = map.center_z / step + pz - 64;
            // 只比存过的区块里的，北边也要存过。 / Only within saved chunks, north ones included.
            let saved =
                |x: i32, z: i32| (-64..64).contains(&(x * step)) && (-80..64).contains(&(z * step));
            let item = map.colors[(pz * 128 + px) as usize];
            if item == 0 || !saved(x, z) || !saved(x, z - 1) {
                continue;
            }
            let tile = &tiles[&(x.div_euclid(side), z.div_euclid(side))];
            let at = z.rem_euclid(side) * side + x.rem_euclid(side);
            assert_eq!(tile[at as usize], item, "level {level} at {x}, {z}");
            compared += 1;
        }
        assert!(compared > [10_000, 600, 20][level], "{level}: {compared}");
    }
}

/// 只有变了的那几块换版本，没变的不重画；重新打开直接用上次画的。
/// Only what changed gets a new version, the rest is left alone, and opening it again uses the
/// last drawings.
#[test]
fn only_changed_chunks_are_drawn_again() {
    let server = Server::new("world");
    let (here, far) = (ChunkPos::new(0, 0), ChunkPos::new(100, 100));
    server.write(here, &paved(here, blocks::STONE), LONG_AGO);
    server.write(far, &paved(far, blocks::STONE), LONG_AGO);
    let before = server.drawn().regions;
    assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE));

    server.write(here, &paved(here, blocks::WATER), LONG_AGO + 60);
    let after = server.drawn().regions;
    assert_ne!(before[0].2, after[0].2);
    assert_eq!(before[1], after[1]);
    assert_eq!(origin(server.tile(0, 0, 0)), Some(WATER));

    let again = WorldMap::default()
        .index(server.place(), OVERWORLD)
        .unwrap();
    assert_eq!((again.regions, again.pending), (after, 0));

    server
        .region(OVERWORLD, here)
        .write(here, None, LONG_AGO + 90)
        .unwrap();
    server.settled(OVERWORLD, here);
    assert_eq!(server.drawn().regions, before[1..]);
    fs::remove_file(region_folder(&server.world, OVERWORLD).join("r.3.3.mca")).unwrap();
    assert_eq!(server.drawn().regions, []);
    assert_eq!(server.cached().len(), 1);
}

/// 北边一变，南边那块最上面一排的明暗跟着变。
/// The shading of the top row follows a change to the north.
#[test]
fn a_change_reaches_the_region_to_the_south() {
    let server = Server::new("world");
    let (north, south) = (ChunkPos::new(0, -1), ChunkPos::new(0, 0));
    server.write(south, &paved(south, blocks::STONE), LONG_AGO);
    server.write(north, &paved(north, blocks::STONE), LONG_AGO);
    server.drawn();
    let level = server.tile(0, 0, 0).unwrap();
    assert_eq!(level[1], STONE << 2 | 1);

    let mut store = ChunkStore::flat();
    for (x, y) in (0..16).flat_map(|x| (-60..-50).map(move |y| (x, y))) {
        store.set_block(BlockPos::new(x, y, 15), blocks::STONE);
    }
    let bytes = encoded(&mut store, ChunkPos::new(0, 0), north, ChunkStatus::Full);
    server.write(north, &bytes, LONG_AGO + 60);
    server.drawn();
    let shaded = server.tile(0, 0, 0).unwrap();
    assert_eq!(shaded[1], STONE << 2);
    assert_eq!(shaded[512..], level[512..]);
}

/// 刚写的先不读，过几秒再读，这期间旧图照给。
/// Freshly written chunks wait a few seconds, with the old picture shown until then.
#[test]
fn fresh_chunks_wait_until_they_settle() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    server.write(at, &paved(at, blocks::STONE), LONG_AGO);
    server.drawn();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    server.write(at, &paved(at, blocks::WATER), now.as_secs() as i32);
    server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE));
    // 关了再开也记得还有没读的。 / Opening it again still knows that something was left.
    let mut server = server;
    server.map = WorldMap::default();
    thread::sleep(SETTLE + Duration::from_millis(1100));
    server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(WATER));
}

/// 坏文件、写到一半的文件、怪名字、管道、边界外的，都不影响别的。
/// Damaged and half-written files, odd names, pipes and places beyond the border harm nothing.
#[test]
fn damaged_files_do_not_get_in_the_way() {
    let server = Server::new("world");
    let folder = region_folder(&server.world, OVERWORLD);
    let good = ChunkPos::new(0, 0);
    server.write(good, &paved(good, blocks::STONE), LONG_AGO);
    // 同一个文件里还有一块坏的，和一块写着别处坐标的，和一块没生成完的。
    // In the same file: garbage, a chunk that says it is elsewhere, and an unfinished one.
    server.write(ChunkPos::new(1, 0), b"garbage", LONG_AGO);
    server.write(ChunkPos::new(2, 0), &paved(good, blocks::STONE), LONG_AGO);
    let half = ChunkPos::new(3, 0);
    let mut store = ChunkStore::flat();
    let bytes = encoded(&mut store, good, half, ChunkStatus::Features);
    server.write(half, &bytes, LONG_AGO);

    let whole = fs::read(folder.join("r.0.0.mca")).unwrap();
    fs::write(folder.join("r.1.0.mca"), &whole[..5000]).unwrap();
    fs::write(folder.join("r.2.0.mca"), vec![0xff; 20_000]).unwrap();
    fs::write(folder.join("r.3.0.mca"), []).unwrap();
    for name in [
        "r.2147483647.0.mca",
        "r.-2147483648.-2147483648.mca",
        "r.99999.0.mca",
        "r.99999999999.0.mca",
        "r.+4.0.mca",
        "r.04.0.mca",
        "r.4.mca",
        "r.4.0.mca.bak",
    ] {
        fs::write(folder.join(name), &whole).unwrap();
    }
    fs::create_dir(folder.join("r.5.0.mca")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = folder.join("r.6.0.mca");
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: 路径是以零结尾的字符串。 / SAFETY: the path is a NUL-terminated string.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
    let regions = server.drawn().regions;
    let places: Vec<_> = regions.iter().map(|&(x, z, _)| (x, z)).collect();
    assert_eq!(places, [(0, 0)]);
    let tile = server.tile(0, 0, 0).unwrap();
    assert_eq!(tile[..16].iter().filter(|&&p| p != 0).count(), 16);
    assert_eq!(tile[16..512], [0; 496]);
    for (x, z) in [(i32::MIN, i32::MAX), (1, 0), (-1, 0)] {
        assert_eq!(server.tile(2, x, z), None);
    }
    assert_eq!(server.tile(LEVELS, 0, 0), None);

    // 原来好好的一块坏了：留着上次的样子。 / A chunk that breaks keeps its last look.
    server.write(good, b"garbage", LONG_AGO + 60);
    server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE));
}

/// 一边不停地写一边画：不出错，写完以后和最后写的一样。
/// Drawing during constant writes never fails, and ends up showing the last write.
#[test]
fn a_file_being_written_settles_on_the_last_write() {
    let server = Server::new("world");
    let kinds = [blocks::STONE, blocks::WATER];
    let chunks: Vec<_> = (0..12).map(|x| ChunkPos::new(x, 0)).collect();
    let bytes: Vec<_> = chunks
        .iter()
        .map(|&at| kinds.map(|kind| paved(at, kind)))
        .collect();
    let mut region = server.region(OVERWORLD, chunks[0]);
    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            for round in 0..150 {
                for (&at, bytes) in chunks.iter().zip(&bytes) {
                    let written = LONG_AGO + round as i32;
                    region.write(at, Some(&bytes[round % 2]), written).unwrap();
                }
            }
        });
        while !writer.is_finished() {
            server.index();
            if let Some(tile) = server.tile(0, 0, 0) {
                let seen = |p: &u8| [0, STONE, WATER].contains(&(p >> 2));
                assert!(tile.iter().all(seen));
            }
        }
    });
    server.settled(OVERWORLD, chunks[0]);
    server.drawn();
    let tile = server.tile(0, 0, 0).unwrap();
    assert!(tile[..12 * 16].iter().all(|p| p >> 2 == WATER));
}

/// 换进来另一个世界：旧世界的图一张都不再给，编号也变。
/// With another world swapped in, no picture of the old one is given out, and the id changes.
#[test]
fn a_replaced_world_never_shows_the_old_one() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    server.write(at, &paved(at, blocks::STONE), LONG_AGO);
    let old = server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE));

    let paused = server.map.pause();
    assert_eq!(server.index().regions, []);
    assert_eq!(server.tile(0, 0, 0), None);
    fs::rename(&server.world, server.dir.path().join("world.old")).unwrap();
    fs::create_dir_all(region_folder(&server.world, OVERWORLD)).unwrap();
    // 同一秒、同一个位置写的，只有内容不同。 / Same second and place, only the content differs.
    server.write(at, &paved(at, blocks::WATER), LONG_AGO);
    drop(paused);

    let first = server.tile(0, 0, 0);
    assert!(matches!(origin(first), None | Some(WATER)));
    let new = server.drawn();
    assert_ne!(old.world, new.world);
    assert_eq!(origin(server.tile(0, 0, 0)), Some(WATER));

    fs::remove_dir_all(&server.world).unwrap();
    let none = server.index();
    assert_eq!((none.world.as_str(), none.regions), ("", Vec::new()));
    assert_eq!(server.tile(0, 0, 0), None);
}

/// 来要的维度名只能是列出来的；世界名里有什么都写不到缓存目录外面。
/// A request can only name a listed dimension, and no world name writes outside the cache.
#[test]
fn names_never_lead_outside() {
    for name in [
        "World of Ünicode 竹子 (1)",
        "a%2F..b",
        "~x",
        "nested/world",
        "..",
    ] {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("server");
        fs::create_dir_all(&root).unwrap();
        let world = root.join(name);
        let place = Place {
            server_dir: &root,
            world_dir: &world,
            running: false,
        };
        let folder = region_folder(&world, OVERWORLD);
        fs::create_dir_all(&folder).unwrap();
        let at = ChunkPos::new(0, 0);
        let mut region =
            RegionFile::open(folder.join("r.0.0.mca"), &folder, RegionCompression::Zlib).unwrap();
        let bytes = paved(at, blocks::STONE);
        region.write(at, Some(&bytes), LONG_AGO).unwrap();
        let map = WorldMap::default();
        let mut tile = None;
        for _ in 0..500 {
            tile = map.tile(place, OVERWORLD, 0, 0, 0).unwrap();
            if tile.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(tile.is_some(), "{name}");
        let cached = files(&cache_root(&root), usize::MAX);
        assert_eq!(cached.len(), 1, "{name}");
        // 服务器目录外面、世界里面都没有多出东西。 / Nothing new outside or in the world.
        let entries = |dir: &Path| fs::read_dir(dir).unwrap().count();
        assert_eq!(entries(&folder), 1);
        assert_eq!(entries(outer.path()), if name == ".." { 2 } else { 1 });

        for dim in [
            "",
            ":",
            "minecraft:..",
            "minecraft:../overworld",
            "..:..",
            "minecraft:overworld/../overworld",
            "minecraft:overworld/",
            "/etc:passwd",
            "MINECRAFT:overworld",
            "minecraft:\0",
        ] {
            let index = map.index(place, dim).unwrap();
            assert_eq!((index.regions, index.pending), (Vec::new(), 0), "{dim}");
            assert_eq!(map.tile(place, dim, 0, 0, 0).unwrap(), None, "{dim}");
        }
    }
}

/// 数据包加的维度也列得出来，原版的在前；没存过区块的不列。
/// Dimensions from data packs are listed after the vanilla ones; those without chunks are not.
#[test]
fn dimensions_from_data_packs_are_listed() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    let bytes = paved(at, blocks::STONE);
    for dim in ["pack:deep/er", "pack:deep", "minecraft:the_end", OVERWORLD] {
        let mut region = server.region(dim, at);
        region.write(at, Some(&bytes), LONG_AGO).unwrap();
        server.settled(dim, at);
    }
    fs::create_dir_all(region_folder(&server.world, "minecraft:the_nether")).unwrap();
    let index = server.drawn_of("pack:deep/er");
    assert_eq!(
        index.dims,
        [OVERWORLD, "minecraft:the_end", "pack:deep", "pack:deep/er"]
    );
    assert_eq!(index.regions.len(), 1);
    // 两个维度的缓存一层套一层，互相不删。 / The nested caches leave each other alone.
    server.drawn_of("pack:deep");
    let cache = server.cached();
    assert_eq!(cache.len(), 2);
}

/// 缓存坏了、被删了、是旧格式的，都重画，不把坏图给出去。
/// Damaged, deleted or outdated cache files are drawn again and never handed out.
#[test]
fn a_damaged_cache_is_drawn_again() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    server.write(at, &paved(at, blocks::STONE), LONG_AGO);
    let version = server.drawn().regions[0].2;
    let path = server.cached().remove(0);
    let good = fs::read(&path).unwrap();
    type Damage<'a> = &'a dyn Fn(&mut Vec<u8>);
    let damage: [Damage<'_>; 5] = [
        &|bytes| bytes.clear(),
        &|bytes| bytes.truncate(good.len() / 2),
        &|bytes| bytes[9] ^= 1,
        &|bytes| bytes[400] ^= 1,
        &|bytes| *bytes.last_mut().unwrap() ^= 1,
    ];
    for (round, damage) in damage.iter().enumerate() {
        let mut bytes = good.clone();
        damage(&mut bytes);
        fs::write(&path, &bytes).unwrap();
        if round % 2 == 0 {
            fs::remove_file(&path).unwrap();
        }
        let tile = server.tile(0, 0, 0);
        assert!(matches!(origin(tile), None | Some(STONE)), "{round}");
        let written = LONG_AGO + 60 + round as i32;
        server.write(at, &paved(at, blocks::STONE), written);
        assert_eq!(server.drawn().regions[0].2, version, "{round}");
        assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE), "{round}");
    }
}

/// 没人看了线程就没了；世界没了，它的缓存也收走。
/// The thread is gone once nobody looks, and the cache of a deleted world goes with it.
#[test]
fn nothing_is_left_running_or_lying_around() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    server.write(at, &paved(at, blocks::STONE), LONG_AGO);
    server.drawn();
    assert!(!lock(&server.map.0.state).working);
    let root = cache_root(server.dir.path());
    for name in ["gone", "~0123456789abcdef", "kept"] {
        fs::create_dir_all(root.join(name).join("minecraft")).unwrap();
        fs::write(root.join(name).join("minecraft/r.0.0.map"), b"x").unwrap();
    }
    fs::create_dir(server.dir.path().join("kept")).unwrap();
    let mut file = fs::File::create(root.join("world/minecraft/overworld/r.9.9.map")).unwrap();
    file.write_all(b"left over").unwrap();
    let map = WorldMap::default();
    map.index(server.place(), OVERWORLD).unwrap();
    let left = server.cached();
    assert_eq!(left.len(), 2, "{left:?}");
}

/// 缓存有上限：到了就不再自己画，有人要看的照画，挤掉最早的；挤掉的再要也还给。
/// The cache is bounded: drawing ahead stops there, what is asked for is still drawn in place of
/// the oldest, and what was pushed out comes back when asked for.
#[test]
fn the_cache_stays_within_its_limit() {
    let mut server = Server::new("world");
    for x in 0..12 {
        let at = ChunkPos::new(x * 64, 0);
        server.write(at, &paved(at, blocks::STONE), LONG_AGO);
    }
    server.drawn();
    let used = |server: &Server| -> u64 {
        let all = files(&cache_root(server.dir.path()), usize::MAX);
        all.iter().map(|(_, meta)| meta.len()).sum()
    };
    let limit = used(&server) / 3;
    fs::remove_dir_all(cache_root(server.dir.path())).unwrap();
    server.map = WorldMap::with_limit(limit);
    let index = server.drawn();
    assert_eq!(index.regions.len(), 12);
    let undrawn = index.regions.iter().filter(|region| region.2 == 0).count();
    assert!((6..12).contains(&undrawn), "{undrawn}");
    for _ in 0..2 {
        for &(x, z, _) in &index.regions {
            let shown = (0..1000).any(|_| {
                thread::sleep(Duration::from_millis(5));
                server.tile(0, x, z).is_some()
            });
            assert!(shown, "{x}");
        }
    }
    let regions = server.drawn().regions;
    assert!(regions.iter().all(|region| region.2 != 0));
    assert!(used(&server) <= limit);

    // 被挤掉以后又变了的，不能还报旧版本，不然手里有旧图的窗口不会再来要。
    // One that changed after it was pushed out must not go by its old version, or a window with
    // the old picture never asks again.
    let cached = server.cached();
    let gone = |x: i32| {
        let name = format!("r.{x}.0.map");
        !cached.iter().any(|path| path.ends_with(&name))
    };
    let gone: Vec<_> = regions.iter().filter(|region| gone(region.0)).collect();
    assert!(gone.len() > 4);
    for (x, ..) in &gone {
        let at = ChunkPos::new(x * 32, 0);
        server.write(at, &paved(at, blocks::WATER), LONG_AGO + 60);
    }
    let now = server.drawn().regions;
    assert!(
        gone.iter().all(|old| !now.contains(old)),
        "{gone:?} {now:?}"
    );
}

/// 一个维度的区块全被删掉（重置下界就是这么做的），开着的地图跟着变空。
/// With every chunk of a dimension deleted, as when resetting the Nether, an open map empties.
#[test]
fn a_deleted_dimension_goes_away() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    for whole in [false, true] {
        server.write(at, &paved(at, blocks::STONE), LONG_AGO);
        assert_eq!(server.drawn().regions.len(), 1);
        let folder = region_folder(&server.world, OVERWORLD);
        if whole {
            fs::remove_dir_all(folder.parent().unwrap()).unwrap();
        } else {
            fs::remove_file(folder.join("r.0.0.mca")).unwrap();
        }
        let index = server.index();
        assert_eq!((index.dims, index.regions), (Vec::new(), Vec::new()));
        assert_eq!(server.tile(0, 0, 0), None);
        assert_eq!(server.cached(), [] as [PathBuf; 0]);
    }
}

/// 收拾缓存只动自己画的：别人放进来的、链接指着的、连世界本身都在缓存目录里时，一样都不少。
/// Tidying only touches its own drawings: files others put there, whatever links point to, and
/// even a world inside the cache folder all stay.
#[test]
fn tidying_never_deletes_what_is_not_a_drawing() {
    for name in ["world", "cache/map", "cache/map/inner"] {
        let server = Server::new(name);
        let at = ChunkPos::new(0, 0);
        server.write(at, &paved(at, blocks::STONE), LONG_AGO);
        let root = cache_root(server.dir.path());
        let outside = server.dir.path().join("outside");
        for folder in [&outside, &root.join("gone/minecraft/overworld")] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("r.0.0.map"), b"x").unwrap();
            fs::write(folder.join("notes.txt"), b"mine").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        server.drawn();
        assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE), "{name}");
        assert!(
            region_folder(&server.world, OVERWORLD)
                .join("r.0.0.mca")
                .is_file()
        );
        assert!(outside.join("r.0.0.map").is_file());
        #[cfg(unix)]
        assert!(root.join("linked").is_dir());
        let gone = root.join("gone/minecraft/overworld");
        assert!(gone.join("notes.txt").is_file());
        assert!(!gone.join("r.0.0.map").exists(), "{name}");
        make_room(&root, Path::new(""), 0);
        assert!(gone.join("notes.txt").is_file());
        assert!(
            region_folder(&server.world, OVERWORLD)
                .join("r.0.0.mca")
                .is_file()
        );
    }
}

/// 超大的区块先换头、后换 `.mcc`，头里的时间还可能是好几秒前排队时记的：这时读到的旧内容不能算数。
/// An oversized chunk gets its header first and its `.mcc` after, and the time in the header may be
/// from when it was queued seconds before. Old content read in between must not count.
#[test]
fn an_oversized_chunk_waits_for_its_other_half() {
    let server = Server::new("world");
    let at = ChunkPos::new(0, 0);
    let folder = region_folder(&server.world, OVERWORLD);
    let write = |state, written| {
        let mut bytes = paved(at, state);
        // 根标签结束之前塞一大串，不压缩，就放不进区域文件。
        // A large array before the end of the root, stored uncompressed, does not fit the region.
        assert_eq!(bytes.pop(), Some(0));
        bytes.extend_from_slice(b"\x07\x00\x03pad");
        bytes.extend_from_slice(&(2i32 << 20).to_be_bytes());
        bytes.resize(bytes.len() + (2 << 20) + 1, 0);
        let path = folder.join("r.0.0.mca");
        let mut region = RegionFile::open(path, &folder, RegionCompression::None).unwrap();
        region.write(at, Some(&bytes), written).unwrap();
    };
    let other = folder.join("c.0.0.mcc");
    write(blocks::STONE, LONG_AGO);
    server.settled(OVERWORLD, at);
    server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE));

    let old = fs::read(&other).unwrap();
    write(blocks::WATER, LONG_AGO + 60);
    let new = fs::read(&other).unwrap();
    fs::write(&other, old).unwrap();
    server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(STONE));
    fs::write(&other, new).unwrap();
    server.settled(OVERWORLD, at);
    server.drawn();
    assert_eq!(origin(server.tile(0, 0, 0)), Some(WATER));
}
