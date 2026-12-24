//! 一次存档会话：启动加载、按官方顺序保存、关服释放锁。
//!
//! `SaveSession` 由世界线程在启动时创建，启动阶段同步读 `level.dat` 和 `data/`
//! （官方 `MinecraftServer` 构造时也是同步读），之后一直在世界线程手里。
//! 区块和玩家的读写由别的模块经 `dir()` 和 `level` 完成，本结构只负责生命周期顺序。
//!
//! 关服顺序照官方 `stopServer` / `saveAllChunks`：调用方先存所有在线玩家、再存所有
//! 区块，然后 [`SaveSession::save_all`] 写 `level.dat` 和 `data/`，等 IO 落盘、
//! `sync_all`，最后 [`SaveSession::close`] 释放 `session.lock`。
//!
//! A save session: startup load, saving in the official order, and releasing the
//! lock at shutdown. `SaveSession` is created by the world thread at startup. It
//! reads `level.dat` and `data/` synchronously during startup (official
//! `MinecraftServer` does the same), then stays owned by the world thread. Chunk
//! and player IO is done by other modules via `dir()` and `level`; this struct only
//! owns the lifecycle order.

use std::{io, path::PathBuf};

use mc_bamboo_advancements::progress_file::ProgressFile;
use mc_bamboo_data::version::DATA_VERSION;
use mc_bamboo_nbt::Tag;
use mc_bamboo_storage::{
    data_versions::{self, Checked, Chunks},
    level_dat::LevelData,
    player_data::PlayerData,
    world_dir::{
        LevelSource, LoadedLevel, PlayerTextFile, SessionLock, WorldDir, encode_level_data,
        encode_saved_data, load_level_data, read_saved_data, read_saved_data_at,
        restore_level_from_old, try_read_saved_data_at,
    },
};
use tracing::{info, warn};

use mc_bamboo_core::DimId;

use crate::{
    global::Global,
    inbound::PlayerId,
    player_files::{PlayerFile, PlayerFiles, Seen},
    save_data::StartupData,
    stats::StatsCounter,
};

/// 一份交给 IO 线程写的独立文件：世界线程只编出字节，不碰磁盘（R5）。
/// A standalone file handed to the IO thread: the world thread only encodes
/// bytes and never touches the disk (R5).
#[derive(Debug, Clone)]
pub(crate) struct EncodedFile {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
    pub bytes: Vec<u8>,
}

/// 命令发给世界线程的存档请求。命令动作不能直接碰 IO，压进 `Global`，由 `World` 消费。
/// `SaveAll.source` 记下发起命令的玩家：成功消息要等保存完成（flush 还要等 IO 回执）
/// 才发，所以世界线程得知道发给谁。
/// A save request from a command. Command actions cannot touch IO, so they push
/// one of these into `Global` for the world thread to consume. `SaveAll.source`
/// is the requesting player: the success message is sent only after the save
/// completes (and after the IO ack for `flush`), so the world thread needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveCommand {
    SaveAll { flush: bool, source: PlayerId },
    SaveOn,
    SaveOff,
}

/// 在线备份和世界线程共用的开关：备份读文件期间停住运行中的写盘。
///
/// Shared by an online backup and the world thread: pauses run-time writes while the
/// backup reads the files.
#[derive(Debug, Default)]
pub struct BackupHold {
    released: std::sync::atomic::AtomicBool,
    broken: std::sync::atomic::AtomicBool,
}

impl BackupHold {
    /// 备份读完了，恢复写盘。 / The backup finished reading; writes resume.
    pub fn release(&self) {
        self.released
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// 期间有人强制保存或关服，读到的文件前后不一，这一份不能用。
    ///
    /// A forced save or shutdown happened meanwhile, so the copy is not consistent.
    pub fn broken(&self) -> bool {
        self.broken.load(std::sync::atomic::Ordering::Acquire)
    }

    /// 让这一份作废。要在动文件之前说。 / Void this copy; say so before touching a file.
    pub fn void(&self) {
        self.broken
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn released(&self) -> bool {
        self.released.load(std::sync::atomic::Ordering::Acquire)
    }

    fn active(&self) -> bool {
        !self.released.load(std::sync::atomic::Ordering::Acquire) && !self.broken()
    }
}

/// 开始一次在线备份的请求。`ready` 在世界落盘之后收到成败。
///
/// Starts an online backup. `ready` gets the outcome once the world is on disk.
pub struct BackupRequest {
    pub hold: std::sync::Arc<BackupHold>,
    pub ready: Box<dyn FnOnce(bool) + Send>,
}

/// 一次运行期间的存档状态。`None` 的 `world_dir` 表示不存档（测试、oracle）。
#[derive(Debug)]
pub struct SaveSession {
    dir: WorldDir,
    lock: Option<SessionLock>,
    level: LevelData,
    auto_save: bool,
    /// 在读这个世界的在线备份。 / The online backup reading this world.
    backup: Option<std::sync::Arc<BackupHold>>,
    /// 启动时从 `data/` 读到的游戏规则 / 世界边界 / 世界时钟，供 `World::build` 采用。
    /// Game rules, world border and world clocks loaded from `data/` at startup.
    startup: StartupData,
    /// `level.dat` 是不是真的从盘上读到（全新世界没有，运行时默认值才是权威）。
    /// Whether `level.dat` was actually read from disk (a fresh world has none,
    /// so the runtime defaults are authoritative).
    loaded_level: bool,
    /// 启动时从 `world_gen_settings.dat` 读到的种子 / 世界类型（旧世界可能没有）。
    /// Seed / level type read from `world_gen_settings.dat` at startup (older
    /// worlds may not have the file).
    stored_world_gen: Option<crate::world_options::WorldGenConfig>,
    /// 读得懂的 `world_gen_settings.dat` 的原始 `data` 标签。官方开服后不再改它，
    /// 存盘时原样写回，Bamboo 没建模的部分（`bonus_chest`、下界和末地的维度、
    /// 别的生物群系源）都留着。
    /// The raw `data` tag of a `world_gen_settings.dat` that decoded. Vanilla never
    /// changes it after start, so it is written back verbatim and the parts Bamboo
    /// does not model (`bonus_chest`, the nether and end stems, other biome sources)
    /// survive.
    stored_world_gen_tag: Option<mc_bamboo_nbt::Tag>,
    /// 这一局实际用的世界生成参数，写 `world_gen_settings.dat` 时用。
    /// The world-gen config actually used this session, written to
    /// `world_gen_settings.dat` on save.
    world_gen: crate::world_options::WorldGenConfig,
    /// 读进来的 `game_rules.dat` 里默认特性没开的规则，存盘时原样接在后面。
    /// Rules from the loaded `game_rules.dat` that the default feature set disables,
    /// appended verbatim on save.
    unmodelled_game_rules: Vec<(String, mc_bamboo_nbt::Tag)>,
    /// 下界、末地开服时读回的 `raids.dat`（下标 `DimId::index() - 1`）。那个维度一个岛都没有
    /// 时存盘原样写回它。
    ///
    /// The nether's and end's `raids.dat` read at start-up (indexed by
    /// `DimId::index() - 1`), written back as is while the dimension has no island.
    elsewhere_raids: [mc_bamboo_blocks::entity::raid::Raids; 2],
    /// 末地 `data/minecraft/ender_dragon_fight.dat` 的 `data`：开服时读到的那份，存盘前由世界线程
    /// 换成当前的龙战（`World::stage_dragon_fight_save`）。
    ///
    /// The `data` of the end's `ender_dragon_fight.dat`: as read at start-up,
    /// replaced with the live fight before each save.
    dragon_fight: Option<Tag>,
}

/// 末地的 `ender_dragon_fight.dat`（`EnderDragonFight.TYPE`，id `minecraft:ender_dragon_fight`）。
///
/// The end's `ender_dragon_fight.dat`.
fn dragon_fight_dat(dir: &WorldDir) -> PathBuf {
    dir.dimension_data_dir(DimId::End)
        .join("ender_dragon_fight.dat")
}

/// 开服时读回所有 `data/<命名空间>/command_storage.dat`。
/// 文件名由 `Identifier(ns, "command_storage").withSuffix(".dat").resolveAgainst(data)`
/// 得到；实测 26.3 写的是 `<ns>/command_storage.dat`，不是
/// `command_storage_<ns>.dat`。坏文件整份跳过，和官方 `readSavedData` 一致。
///
/// Read every `data/<namespace>/command_storage.dat` at startup.
fn read_command_storage(dir: &WorldDir) -> Vec<(String, Tag)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir.root().join("data")) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(namespace) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let file = path.join("command_storage.dat");
        if let Some(tag) = read_saved_data_at(&file) {
            out.push((namespace, tag));
        }
    }
    out
}

/// 开服时读回 `data/minecraft/maps/last_id.dat` 与全部 `data/minecraft/maps/<id>.dat`。
/// 坏文件按官方 `SavedDataStorage.readSavedData` 跳过，不影响其余地图。
///
/// Read `data/minecraft/maps/last_id.dat` and all `data/minecraft/maps/<id>.dat` at startup.
fn read_maps(dir: &WorldDir) -> crate::map::MapStore {
    let mut store = crate::map::MapStore::new();
    if let Some(tag) = read_saved_data(dir, "minecraft:maps/last_id") {
        store.index = crate::map::MapIndex::from_tag(&tag);
    }
    let maps_dir = dir.root().join("data/minecraft/maps");
    let Ok(entries) = std::fs::read_dir(maps_dir) else {
        return store;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".dat") else {
            continue;
        };
        let Ok(id) = stem.parse::<i32>() else {
            continue;
        };
        if let Some(tag) = read_saved_data_at(&path)
            && let Some(data) = crate::map::MapItemSavedData::from_tag(&tag)
        {
            store.maps.insert(id, std::sync::Arc::new(data));
        }
    }
    store
}

/// 旧存档怎么搬过来。必须带 `--forceUpgrade`：官方只打开一次的话，没加载过的区块还是旧格式，
/// Bamboo 读不出来，也不会打开这样的存档。
///
/// How to bring an older world over. `--forceUpgrade` is required: merely opening the world
/// once in vanilla leaves unvisited chunks in the old format, which Bamboo cannot read, so it
/// does not open such a save either.
const UPGRADE_STEPS: &str = "Bamboo 只能打开 26.3 的存档，服务器没有启动，存档没有改动。请先备份整个世界文件夹，\
     再把副本放进官方 26.3 服务端的目录，用 java -jar server.jar --forceUpgrade nogui 启动一次，\
     等所有区块升级完、开服完成后输入 stop，最后把升级好的世界搬过来。\
     别省掉 --forceUpgrade，否则没去过的区块还是旧格式";

fn legacy_layout_error(dir: &WorldDir) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "这是旧版 Minecraft 的存档（世界文件夹里直接有 region、DIM-1 或 DIM1）：{}。{UPGRADE_STEPS}",
            dir.root().display()
        ),
    )
}

/// 存档是别的版本存的。旧的给出升级步骤；新的退不回来。
///
/// The world was saved by another version: an older one gets the upgrade steps, a newer one
/// cannot be taken back.
fn other_version_error(dir: &WorldDir, saved: i32, expected: i32) -> io::Error {
    let root = dir.root().display();
    io::Error::new(
        io::ErrorKind::InvalidData,
        if saved < expected {
            format!(
                "这个存档是旧版 Minecraft 存的（DataVersion {saved}，26.3 是 {expected}）：{root}。{UPGRADE_STEPS}"
            )
        } else {
            format!(
                "这个存档是比 26.3 更新的 Minecraft 存的（DataVersion {saved}，26.3 是 {expected}）：{root}。\
                 存档不能降级，服务器没有启动，存档没有改动。请换回升级之前的备份，或者等支持那个版本的 Bamboo"
            )
        },
    )
}

/// 存档本身是 26.3 的，里面却有别的版本存的区块，或者用了读不了的压缩方式。
///
/// The save itself is 26.3 but holds chunks of another version, or in a compression that cannot
/// be read.
fn other_version_chunks_error(dir: &WorldDir, checked: &Checked) -> io::Error {
    let root = dir.root().display();
    let text = if checked.newer.total() > 0 {
        format!(
            "这个存档里有{}是比 26.3 更新的 Minecraft 存的：{root}。\
             区块不能降级，服务器没有启动，存档没有改动。请换回升级之前的备份，或者等支持那个版本的 Bamboo",
            describe(&checked.newer)
        )
    } else if checked.unreadable.total() > 0 {
        format!(
            "这个存档里有{}用了 Bamboo 读不了的压缩方式（多半是官方服务端开过 region-file-compression=lz4）：{root}。\
             服务器没有启动，存档没有改动。请先备份整个世界文件夹，再把副本放进官方 26.3 服务端的目录，\
             把那里 server.properties 的 region-file-compression 改成 deflate，\
             用 java -jar server.jar --forceUpgrade --recreateRegionFiles nogui 启动一次，\
             等所有区块处理完、开服完成后输入 stop，最后把处理好的世界搬过来",
            describe(&checked.unreadable)
        )
    } else {
        format!(
            "这个存档里还有{}是旧版 Minecraft 存的，没有升级（多半是用官方 26.3 打开过，但没加 --forceUpgrade）：{root}。{UPGRADE_STEPS}",
            describe(&checked.older)
        )
    };
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// 「 12 个区块（主世界 10 个、下界 2 个，例如主世界 [3, -2]）」。区块坐标，不是方块坐标。
///
/// The number of chunks in all and per dimension, with a few chunk (not block) positions.
fn describe(chunks: &Chunks) -> String {
    let name = |dim| match dim {
        DimId::Overworld => "主世界",
        DimId::Nether => "下界",
        DimId::End => "末地",
    };
    let counts: Vec<_> = DimId::ALL
        .into_iter()
        .filter(|dim| chunks.count[dim.index()] > 0)
        .map(|dim| format!("{} {} 个", name(dim), chunks.count[dim.index()]))
        .collect();
    let examples: Vec<_> = chunks
        .examples
        .iter()
        .map(|&(dim, pos)| format!("{} [{}, {}]", name(dim), pos.x, pos.z))
        .collect();
    format!(
        " {} 个区块（{}；区块坐标例如{}）",
        chunks.total(),
        counts.join("、"),
        examples.join("、")
    )
}

/// `level.dat` 根部的记号，值是 [`DATA_VERSION`]：每个区块都查过是这个版本存的，以后开服不用
/// 再查。官方存 `level.dat` 只写 `Data`，存档拿去官方服务端开过，记号就没了，下次再查一遍。
///
/// A mark in the root of `level.dat` holding [`DATA_VERSION`]: every chunk was checked to be
/// from this version, so later starts skip the check. Vanilla writes nothing but `Data` there, so
/// opening the save in vanilla drops the mark and the next start checks again.
const CHUNKS_CHECKED: &str = "BambooChunksChecked";

/// 能不能打开这个存档：目录布局、`level.dat` 的版本，还有每个区块是哪个版本存的（查过一遍就
/// 记在 `level.dat` 里）。只读，不拿锁。返回区块是不是都查过了，交给 [`WorldConfig::chunks_checked`]，
/// 同一次开服不用查两遍。
///
/// Whether this save can be opened: its layout, the version of `level.dat`, and the version that
/// saved each chunk (checked once, then noted in `level.dat`). Read-only and without the lock.
/// Returns whether every chunk has been checked, for [`WorldConfig::chunks_checked`], so that one
/// start does not check twice.
///
/// [`WorldConfig::chunks_checked`]: crate::WorldConfig::chunks_checked
pub fn check_world(root: &std::path::Path) -> io::Result<bool> {
    let dir = WorldDir::new(root);
    check_loaded(&dir, &load_level_data(&dir), false)
}

fn check_loaded(dir: &WorldDir, loaded: &LoadedLevel, chunks_checked: bool) -> io::Result<bool> {
    match loaded.source {
        LevelSource::Legacy => return Err(legacy_layout_error(dir)),
        LevelSource::Damaged => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} 里的关卡文件读不出来（{}）。服务器没有启动，存档没有改动；请从备份里放回 level.dat。The level files cannot be read, so the server did not start and the save is unchanged; put level.dat back from a backup",
                    dir.root().display(),
                    loaded.problems.join("；")
                ),
            ));
        }
        LevelSource::Primary | LevelSource::Fallback
            if loaded.data.data_version != DATA_VERSION =>
        {
            return Err(other_version_error(
                dir,
                loaded.data.data_version,
                DATA_VERSION,
            ));
        }
        LevelSource::Primary | LevelSource::Fallback => {
            // 种子在这个文件里。读坏了要是当成没有，就会换一个新种子再把它盖掉。
            // The seed is in this file. Treating an unreadable one as missing would pick a new seed
            // and then write over it.
            let path = dir.saved_data("minecraft:world_gen_settings");
            try_read_saved_data_at(&path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "{} 读不出来（{error}）。世界的种子存在这个文件里，所以服务器没有启动，存档没有改动；请从备份里放回这个文件。The world's seed is in this file and it cannot be read, so the server did not start and the save is unchanged; put the file back from a backup",
                        path.display()
                    ),
                )
            })?;
        }
        LevelSource::Fresh => {}
    }
    let mark = (CHUNKS_CHECKED.to_owned(), Tag::Int(DATA_VERSION));
    if chunks_checked || loaded.data.root_preserved.contains(&mark) {
        return Ok(true);
    }
    let checked = data_versions::check(dir);
    if checked.all_current() {
        Ok(!checked.incomplete)
    } else {
        Err(other_version_chunks_error(dir, &checked))
    }
}

impl SaveSession {
    /// 建目录、拿独占锁、读关卡数据、写出默认的 `data/` 文件。
    /// 拿不到锁时返回错误，调用方应拒绝启动。
    pub fn open(root: &std::path::Path) -> io::Result<(Self, LevelSource)> {
        Self::open_checked(root, false, |_, loaded| Ok(loaded.source), |_| None)
    }

    /// `chunks_checked` 见 [`check_world`]。 / See [`check_world`] for `chunks_checked`.
    pub(crate) fn open_with(
        root: &std::path::Path,
        chunks_checked: bool,
        validate: impl FnMut(&WorldDir, &LoadedLevel) -> io::Result<crate::datapack::PackState>,
    ) -> io::Result<(Self, crate::datapack::PackState)> {
        Self::open_checked(root, chunks_checked, validate, |packs| {
            packs.data.generation.as_deref()
        })
    }

    fn open_checked<T>(
        root: &std::path::Path,
        chunks_checked: bool,
        mut validate: impl FnMut(&WorldDir, &LoadedLevel) -> io::Result<T>,
        generation: impl Fn(&T) -> Option<&crate::worldgen::GenerationContext>,
    ) -> io::Result<(Self, T)> {
        let dir = WorldDir::new(root);
        let (lock, (loaded, chunks_checked, validated)) = SessionLock::acquire_validated(
            &dir,
            || {
                let loaded = load_level_data(&dir);
                let chunks_checked = check_loaded(&dir, &loaded, chunks_checked)?;
                let validated = validate(&dir, &loaded)?;
                // 旧档的生成设置引用了本次解不开的键（多半是缺了当初的数据包）：报出文件和键，
                // 不建目录、不写任何文件。官方个别情况会退回新的随机设置，这里有意不那样做。
                // Saved generation settings referencing keys this run cannot resolve (usually a pack
                // from back then is missing): report the file and keys without creating directories or
                // writing anything. The official server falls back to fresh settings in some cases;
                // this deliberately does not.
                if matches!(loaded.source, LevelSource::Primary | LevelSource::Fallback) {
                    let path = dir.saved_data("minecraft:world_gen_settings");
                    let missing = read_saved_data_at(&path)
                        .map(|data| {
                            crate::world_gen_settings::unresolved_references(
                                &data,
                                generation(&validated),
                            )
                        })
                        .unwrap_or_default();
                    if !missing.is_empty() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "{}: unresolved registry references: {}; the world was not opened and the save is unchanged",
                                path.display(),
                                missing.join(", ")
                            ),
                        ));
                    }
                }
                Ok((loaded, chunks_checked, validated))
            },
        )?;
        dir.create_layout()?;
        // 三个维度一直存在（多维度设计稿第 14 节）：官方每个 `ServerLevel` 开服就建自己的
        // 维度目录和 `data/`，下界和末地也一样。
        // All three dimensions always exist (dimension design section 14):
        // vanilla builds every `ServerLevel`'s dimension folder and `data/` at
        // start-up, the nether's and end's too.
        for dim in [DimId::Nether, DimId::End] {
            dir.create_dimension_layout(dim)?;
        }
        match loaded.source {
            LevelSource::Legacy | LevelSource::Damaged => {
                unreachable!("rejected before acquiring the session")
            }
            LevelSource::Fallback => {
                warn!(
                    problem = %loaded.problems.join("; "),
                    "level.dat failed to load; restored from level.dat_old"
                );
                if let Err(error) = restore_level_from_old(&dir) {
                    warn!(%error, "could not put level.dat_old in the place of level.dat");
                }
            }
            LevelSource::Fresh => info!(
                path = %dir.root().display(),
                "creating a new world"
            ),
            LevelSource::Primary => {}
        }
        // 补 10：不写未建模的 saved data 空文件；文件不存在时官方 codec 会自己造默认值。
        // Item 10: no empty default files for unmodelled saved data; official
        // codecs construct defaults when a file is absent.
        // 启动时读回游戏规则 / 世界时钟（全局 data/）和世界边界（维度 data/）；
        // 文件不存在时用默认，和官方 `computeIfAbsent` 一样。
        // Read back game rules / world clocks (global data/) and world border
        // (dimension data/) at startup; a missing file means defaults, like
        // official `computeIfAbsent`.
        let startup = StartupData {
            game_rules: read_saved_data(&dir, "minecraft:game_rules"),
            world_border: read_saved_data_at(
                &dir.world_border_dat(mc_bamboo_core::DimId::Overworld),
            ),
            world_clocks: read_saved_data(&dir, "minecraft:world_clocks"),
            // 先读维度 `data/` 下的新位置；没有再读旧版误写的全局位置，下次存盘写到新位置。
            // Prefer the per-dimension file; fall back to the old global location
            // older builds wrote, and the next save writes the new location.
            raids: read_saved_data_at(&dir.raids_dat(mc_bamboo_core::DimId::Overworld))
                .or_else(|| read_saved_data_at(&dir.legacy_raids_dat()))
                .map(|tag| mc_bamboo_blocks::entity::raid::Raids::from_tag(&tag))
                .unwrap_or_default(),
            maps: read_maps(&dir),
            wandering_trader: read_saved_data(&dir, "minecraft:wandering_trader"),
            weather: read_saved_data(&dir, "minecraft:weather"),
            command_storage: read_command_storage(&dir),
            stopwatches: read_saved_data(&dir, "minecraft:stopwatches"),
            scoreboard: read_saved_data(&dir, "minecraft:scoreboard"),
            boss_bars: read_saved_data(&dir, "minecraft:custom_boss_events"),
            random_sequences: read_saved_data(&dir, "minecraft:random_sequences"),
            scheduled_events: read_saved_data(&dir, "minecraft:scheduled_events"),
            chunk_tickets: read_saved_data_at(&dir.chunk_tickets(mc_bamboo_core::DimId::Overworld)),
            elsewhere: [DimId::Nether, DimId::End].map(|dim| crate::save_data::DimensionStartup {
                world_border: read_saved_data_at(&dir.world_border_dat(dim)),
                chunk_tickets: read_saved_data_at(&dir.chunk_tickets(dim)),
            }),
        };
        // 下界、末地的 `raids.dat`：那两个维度的岛（有的话）存盘时汇总自己的；一个岛都没有
        // 时原样写回读到的这一份，不会因为维度空着把它清掉。
        // The nether's and end's `raids.dat`: their islands (if any) roll up
        // their own at save time; with no island the loaded copy is written
        // back as is, so an empty dimension never wipes it.
        let elsewhere_raids = [DimId::Nether, DimId::End].map(|dim| {
            read_saved_data_at(&dir.raids_dat(dim))
                .map(|tag| mc_bamboo_blocks::entity::raid::Raids::from_tag(&tag))
                .unwrap_or_default()
        });
        let dragon_fight = read_saved_data_at(&dragon_fight_dat(&dir));
        let loaded_level = matches!(loaded.source, LevelSource::Primary | LevelSource::Fallback);
        // 世界生成设置（种子 + 维度生成器）存在 `data/` 里；有存档就以存档为准，
        // 这样空 `level-seed` 的随机种子在重启后仍指向同一个世界（官方行为）。
        // World-gen settings (seed + dimension generator) live in `data/`; a
        // saved world wins over config, so an empty `level-seed`'s random value
        // still addresses the same world after a restart (vanilla behaviour).
        let stored_world_gen_tag = read_saved_data(&dir, "minecraft:world_gen_settings");
        let stored_world_gen = stored_world_gen_tag
            .as_ref()
            .and_then(|tag| crate::world_gen_settings::decode_in(tag, generation(&validated)));
        // 老存档只写了主世界的 `LevelStem`：写回时补上下界和末地（三个维度一直存在）。
        // Older saves only wrote the overworld stem: add the nether and end on
        // write-back (all three dimensions always exist).
        let stored_world_gen_tag = stored_world_gen_tag
            .filter(|_| stored_world_gen.is_some())
            .map(crate::world_gen_settings::with_all_stems);
        let unmodelled_game_rules = startup
            .game_rules
            .as_ref()
            .map_or_else(Vec::new, crate::save_data::unmodelled_game_rules);
        let mut level = loaded.data;
        if !loaded_level {
            // 新世界：`createNewWorldData` 的 `LevelSettings(properties.levelName, ...)`，
            // 也就是世界目录名。读进来的世界保留自己的 `LevelName`。
            // A fresh world: `createNewWorldData` uses `properties.levelName`, the
            // world directory's name. A loaded world keeps its own `LevelName`.
            if let Some(name) = dir.root().file_name().and_then(|name| name.to_str()) {
                level.level_name = name.to_owned();
            }
        }
        level
            .root_preserved
            .retain(|(key, _)| key != CHUNKS_CHECKED);
        if chunks_checked {
            level
                .root_preserved
                .push((CHUNKS_CHECKED.to_owned(), Tag::Int(DATA_VERSION)));
        }
        Ok((
            Self {
                dir,
                lock: Some(lock),
                level,
                auto_save: true,
                backup: None,
                startup,
                loaded_level,
                stored_world_gen,
                stored_world_gen_tag,
                world_gen: crate::world_options::WorldGenConfig::default(),
                unmodelled_game_rules,
                elsewhere_raids,
                dragon_fight,
            },
            validated,
        ))
    }

    /// 运行中碰到了读不了的区块：去掉「查过了」的记号，下次开服重查一遍，把这样的区块一次说全。
    ///
    /// The run met a chunk it cannot read: drop the mark, so the next start checks again and
    /// names all such chunks at once.
    pub(crate) fn check_chunks_again(&mut self) {
        self.level
            .root_preserved
            .retain(|(key, _)| key != CHUNKS_CHECKED);
    }

    /// 开服时读到的 `ender_dragon_fight.dat` 的 `data`（没有或读坏了是 `None`）。
    ///
    /// The `data` of `ender_dragon_fight.dat` read at start-up.
    pub(crate) fn dragon_fight_tag(&self) -> Option<&Tag> {
        self.dragon_fight.as_ref()
    }

    /// 存盘前换上当前的龙战。
    ///
    /// Replace the fight with the live one before a save.
    pub(crate) fn set_dragon_fight(&mut self, tag: Tag) {
        self.dragon_fight = Some(tag);
    }

    /// 启动时从存档读到的世界生成参数；没有就是 `None`，调用方用配置。
    /// World-gen config read from the save at startup; `None` means use config.
    pub(crate) fn loaded_world_gen(&self) -> Option<&crate::world_options::WorldGenConfig> {
        self.stored_world_gen.as_ref()
    }

    /// 要写的 `world_gen_settings.dat`：读档读到的原样写回，新世界按这一局的参数编。
    /// The `world_gen_settings.dat` to write: the loaded one verbatim, or this
    /// session's config encoded for a fresh world.
    fn world_gen_tag(&self) -> mc_bamboo_nbt::Tag {
        self.stored_world_gen_tag
            .clone()
            .unwrap_or_else(|| crate::world_gen_settings::encode(&self.world_gen))
    }

    /// 记下这一局实际用的参数，供 `encode_saves` 写回 `world_gen_settings.dat`。
    /// Record the config used this session for `encode_saves` to persist.
    pub(crate) fn set_world_gen(&mut self, world_gen: crate::world_options::WorldGenConfig) {
        self.world_gen = world_gen;
    }

    /// 官方 `SavedDataStorage.getDataFile`：`data/<命名空间>/command_storage.dat`。
    /// Official `SavedDataStorage.getDataFile`: `data/<namespace>/command_storage.dat`.
    pub(crate) fn command_storage_path(&self, namespace: &str) -> PathBuf {
        self.dir.saved_data(&format!("{namespace}:command_storage"))
    }

    pub fn dir(&self) -> &WorldDir {
        &self.dir
    }

    /// `region-file-compression`：之后起的 IO 线程按它写区域文件。
    ///
    /// `region-file-compression`: IO threads started afterwards write region files with it.
    pub fn set_region_compression(
        &mut self,
        compression: mc_bamboo_storage::anvil::RegionCompression,
    ) {
        self.dir.set_region_compression(compression);
    }

    pub fn level(&self) -> &LevelData {
        &self.level
    }

    pub fn level_mut(&mut self) -> &mut LevelData {
        &mut self.level
    }

    /// 启动时读到的游戏规则 / 世界边界 / 世界时钟。
    /// Game rules / world border / world clocks loaded at startup.
    pub(crate) fn startup(&self) -> &StartupData {
        &self.startup
    }

    /// 盘上是不是真的有 `level.dat`（全新世界为假，运行时默认值才是权威）。
    /// Whether a `level.dat` was read from disk (false for a fresh world, where
    /// the runtime defaults are authoritative).
    pub(crate) fn has_loaded_level(&self) -> bool {
        self.loaded_level
    }

    pub fn auto_save(&self) -> bool {
        self.auto_save && !self.backing_up()
    }

    pub(crate) fn set_backup_hold(&mut self, hold: std::sync::Arc<BackupHold>) {
        self.backup = Some(hold);
    }

    /// 有备份正在读这些文件。 / A backup is reading the files.
    pub(crate) fn backing_up(&self) -> bool {
        self.backup.as_ref().is_some_and(|hold| hold.active())
    }

    /// 让正在读文件的备份作废，写盘随即恢复。 / Invalidate a running backup; writes resume.
    pub(crate) fn break_backup(&mut self) {
        if let Some(hold) = self.backup.take()
            && hold.active()
        {
            hold.void();
        }
    }

    pub fn set_auto_save(&mut self, enabled: bool) {
        self.auto_save = enabled;
    }

    /// 按官方 `saveAllChunks` 顺序**编出** `level.dat` → `data/` →
    /// `chunk_tickets.dat` 的字节，交给 IO 线程写。世界线程不碰磁盘（R5 / F3）。
    /// 先把运行时的世界设置（出生点、默认游戏模式、难度）同步进 `LevelData`。
    /// 玩家和区块由调用方在此之前存好。
    /// Encode, in the official `saveAllChunks` order, the bytes for `level.dat`,
    /// `data/` and `chunk_tickets.dat` for the IO thread to write. The world
    /// thread never touches the disk (R5 / F3). Runtime world settings are first
    /// synced into `LevelData`. Players and chunks are handled by the caller.
    pub(crate) fn encode_saves(
        &mut self,
        global: &Global,
        islands: &[(u32, mc_bamboo_blocks::entity::raid::Raids)],
        last_played: i64,
        tickets: Option<(&crate::hosts::Hosts, bool)>,
    ) -> io::Result<Vec<EncodedFile>> {
        crate::save_data::sync_level_data(
            &mut self.level,
            global.state(),
            global.time().0,
            last_played,
        );
        // `WorldDataConfiguration.dataPacks`：等于 `DataPackConfig.DEFAULT` 时不写这个键。
        // `WorldDataConfiguration.dataPacks`: the key is omitted when it equals
        // `DataPackConfig.DEFAULT`.
        let packs = global.packs.config();
        self.level.data_packs = (packs != mc_bamboo_datapack::PackConfig::default()).then_some(
            mc_bamboo_storage::level_dat::DataPacks {
                enabled: packs.enabled,
                disabled: packs.disabled,
            },
        );
        let mut files = vec![EncodedFile {
            path: self.dir.level_dat(),
            backup: Some(self.dir.level_dat_old()),
            bytes: encode_level_data(&self.level)?,
        }];
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:game_rules"),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::game_rules_tag(
                global.rules(),
                &self.unmodelled_game_rules,
            ))?,
        });
        files.push(EncodedFile {
            path: self.dir.world_border_dat(mc_bamboo_core::DimId::Overworld),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::world_border_tag(
                &global.world_border().export_settings(),
            ))?,
        });
        // 两份世界时钟按 `PackedClockStates.CODEC` 写进全服的 `world_clocks.dat`；
        // 官方开服时由 `ServerClockManager.init` 读回，昼夜时间接着上次存盘的值走。
        // Both clocks go to the server-wide `world_clocks.dat` per
        // `PackedClockStates.CODEC`; `ServerClockManager.init` reads them back
        // so day time continues from the last save.
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:world_clocks"),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::world_clocks_tag(global))?,
        });
        // 按官方 `WorldGenSettings.CODEC` 写出这一局的种子和维度生成器：
        // flat 写 `minecraft:flat` + 地层，噪声世界写 `minecraft:noise` + settings 注册名。
        // 官方服务端再打开这个世界时按同样的生成器继续，种子也固定下来。
        // Write this session's seed and dimension generator per vanilla's
        // `WorldGenSettings.CODEC`: flat writes `minecraft:flat` + layers, noise
        // worlds write `minecraft:noise` + a settings id. An official server
        // reopening the world uses the same generator and the fixed seed.
        // `TimerQueue.TYPE`：全局一份 `data/minecraft/scheduled_events.dat`，官方 `/schedule`
        // 排的事件重启后接着等。
        // `TimerQueue.TYPE`: one global `data/minecraft/scheduled_events.dat`, so events
        // queued by `/schedule` keep waiting across a restart.
        if global.packs.schedule.touched() {
            files.push(EncodedFile {
                path: self.dir.saved_data("minecraft:scheduled_events"),
                backup: None,
                bytes: encode_saved_data(&global.packs.schedule.to_tag())?,
            });
        }
        // `WanderingTraderData.TYPE`：全局一份 `data/minecraft/wandering_trader.dat`。
        // `WanderingTraderData.TYPE`: one global `data/minecraft/wandering_trader.dat`.
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:wandering_trader"),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::wandering_trader_tag(
                global.wandering_trader_data(),
            ))?,
        });
        // `WeatherData.TYPE`：全局一份 `data/minecraft/weather.dat`。官方开服时
        // `computeIfAbsent` 建出来就标脏，之后天气每刻推进都写它，所以每次存盘都写。
        // `WeatherData.TYPE`: one global `data/minecraft/weather.dat`. Vanilla marks it
        // dirty when `computeIfAbsent` creates it and every weather tick writes it, so
        // every save writes it.
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:weather"),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::weather_tag(&global.state().weather))?,
        });
        // `ScoreboardSaveData.TYPE`：全局一份 `data/minecraft/scoreboard.dat`。官方开服时
        // `computeIfAbsent` 出来就标脏，所以每次存盘都写。
        // `ScoreboardSaveData.TYPE`: one global `data/minecraft/scoreboard.dat`. Vanilla's
        // `computeIfAbsent` marks it dirty at start-up, so every save writes it.
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:scoreboard"),
            backup: None,
            bytes: encode_saved_data(&global.scoreboard().to_saved_tag())?,
        });
        // `CustomBossEvents.TYPE`：全局一份 `data/minecraft/custom_boss_events.dat`，同样在开服时
        // `computeIfAbsent`，每次存盘都写。
        // `CustomBossEvents.TYPE`: one global `data/minecraft/custom_boss_events.dat`, also
        // `computeIfAbsent` at start-up, written on every save.
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:custom_boss_events"),
            backup: None,
            bytes: encode_saved_data(&global.boss_bars().to_saved_tag())?,
        });
        // `RandomSequences.TYPE`：全局一份 `data/minecraft/random_sequences.dat`，脏了才写（开服
        // 新建时脏，读档后要等有序列被取数）。
        // `RandomSequences.TYPE`: one global `data/minecraft/random_sequences.dat`, written only
        // when dirty (dirty when created at start-up; after a load, once a sequence is drawn).
        if global.random_sequences.take_dirty() {
            files.push(EncodedFile {
                path: self.dir.saved_data("minecraft:random_sequences"),
                backup: None,
                bytes: encode_saved_data(&crate::save_data::random_sequences_tag(
                    &global.random_sequences,
                ))?,
            });
        }
        // `Stopwatches.TYPE`：全局一份 `data/minecraft/stopwatches.dat`，读数按此刻算。
        // `Stopwatches.TYPE`: one global `data/minecraft/stopwatches.dat`, read now.
        if global.stopwatches.needs_saving() {
            files.push(EncodedFile {
                path: self.dir.saved_data("minecraft:stopwatches"),
                backup: None,
                bytes: encode_saved_data(
                    &global
                        .stopwatches
                        .to_tag(crate::command::stopwatch::current_time()),
                )?,
            });
        }
        files.push(EncodedFile {
            path: self.dir.saved_data("minecraft:world_gen_settings"),
            backup: None,
            bytes: encode_saved_data(&self.world_gen_tag())?,
        });
        // `Raids.TYPE` 存在维度的 `data/minecraft/raids.dat`，每岛的袭击汇总成一份。
        // `Raids.TYPE` lives in the dimension's `data/minecraft/raids.dat`; every
        // island's raids are rolled up.
        let overworld_raids: Vec<(u32, mc_bamboo_blocks::entity::raid::Raids)> = islands
            .iter()
            .filter(|(id, _)| crate::island::dim_of(*id) == DimId::Overworld)
            .cloned()
            .collect();
        files.push(EncodedFile {
            path: self.dir.raids_dat(mc_bamboo_core::DimId::Overworld),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::raids_tag(&overworld_raids))?,
        });
        files.push(EncodedFile {
            path: self.dir.chunk_tickets(mc_bamboo_core::DimId::Overworld),
            backup: None,
            bytes: encode_saved_data(&crate::save_data::saved_tickets(
                global,
                DimId::Overworld,
                tickets,
            ))?,
        });
        // 下界、末地各自的 `data/minecraft/`（多维度设计稿第 4 节）：官方每个维度的
        // `SavedDataStorage` 开服时 `computeIfAbsent` 出边界、袭击和票表并标脏，所以第一次存盘
        // 三个维度都写这三份。主世界的三份在上面，顺序不变。
        // The nether's and end's own `data/minecraft/` (dimension design
        // section 4): each dimension's `SavedDataStorage` creates the border,
        // raids and tickets through `computeIfAbsent` at start-up and marks
        // them dirty, so the first save writes all three for every dimension.
        // The overworld's three are above, in their old order.
        for (dim, loaded_raids) in [DimId::Nether, DimId::End]
            .into_iter()
            .zip(&self.elsewhere_raids)
        {
            files.push(EncodedFile {
                path: self.dir.world_border_dat(dim),
                backup: None,
                bytes: encode_saved_data(&crate::save_data::world_border_tag(
                    &global.world_border_of(dim).export_settings(),
                ))?,
            });
            let mut raids: Vec<(u32, mc_bamboo_blocks::entity::raid::Raids)> = islands
                .iter()
                .filter(|(id, _)| crate::island::dim_of(*id) == dim)
                .cloned()
                .collect();
            if raids.is_empty() {
                raids.push((crate::island::home_of(dim), loaded_raids.clone()));
            }
            files.push(EncodedFile {
                path: self.dir.raids_dat(dim),
                backup: None,
                bytes: encode_saved_data(&crate::save_data::raids_tag(&raids))?,
            });
            files.push(EncodedFile {
                path: self.dir.chunk_tickets(dim),
                backup: None,
                bytes: encode_saved_data(&crate::save_data::saved_tickets(global, dim, tickets))?,
            });
            // 末地的 `SavedDataStorage` 开服时 `computeIfAbsent(EnderDragonFight.TYPE)` 并 `init`
            // 标脏，所以第一次存盘就写这一份。
            // The end's storage creates and `init`s the fight at start-up
            // (dirty), so the first save writes it.
            if dim == DimId::End
                && let Some(tag) = &self.dragon_fight
            {
                files.push(EncodedFile {
                    path: dragon_fight_dat(&self.dir),
                    backup: None,
                    bytes: encode_saved_data(tag)?,
                });
            }
        }
        if let Some(session) = &global.plugin_session
            && let Some(tag) = session.regions.save(&session.hooks)
        {
            files.push(EncodedFile {
                path: self.dir.saved_data(crate::world::SAVED_PLUGIN_TICKETS),
                backup: None,
                bytes: encode_saved_data(&tag)?,
            });
        }
        // 官方 `CommandStorage.Container.CODEC`：每个命名空间一份
        // `data/<ns>/command_storage.dat`，`set()` 标脏，官方只在
        // `SavedDataStorage.saveAndJoin` 写脏的命名空间。Bamboo 的 `save-all`
        // 是一条显式的「全量写」请求（不是每刻的增量调度），所以把全部已知
        // 命名空间（含空 contents）都写一遍，保证重启不丢数据。
        // Official `CommandStorage.Container.CODEC`: one file per namespace,
        // dirtied by `set()` and written by `SavedDataStorage.saveAndJoin`.
        // Bamboo's `save-all` is an explicit full save, so every known
        // namespace is written (empty `contents` included).
        for namespace in global.command_storage.namespaces() {
            files.push(EncodedFile {
                path: self.command_storage_path(&namespace),
                backup: None,
                bytes: encode_saved_data(&global.command_storage.namespace_tag(&namespace))?,
            });
        }
        // 官方 26.3：`MapIndex.TYPE` 写 `data/minecraft/maps/last_id.dat`，
        // 每张地图按 `MapItemSavedData.type(MapId)` 写 `data/minecraft/maps/<id>.dat`。
        // 没建过地图的新世界不写空的 `last_id.dat`（补 10）。
        // Official 26.3: `MapIndex.TYPE` writes `data/minecraft/maps/last_id.dat`
        // and each map writes `data/minecraft/maps/<id>.dat`. Fresh worlds with
        // no maps omit `last_id.dat` (Item 10).
        let maps = global.maps();
        if maps.index.last_map_id() >= 0 || maps.index.is_dirty() {
            files.push(EncodedFile {
                path: self.dir.saved_data("minecraft:maps/last_id"),
                backup: None,
                bytes: encode_saved_data(&maps.index.to_tag())?,
            });
        }
        for (&id, data) in &maps.maps {
            files.push(EncodedFile {
                path: self.dir.saved_data(&format!("minecraft:maps/{id}")),
                backup: None,
                bytes: encode_saved_data(&data.to_tag())?,
            });
        }
        // 补 10：只写建模过的 `data/` 文件；未建模的 saved data 保持「不存在」，
        // 官方 computeIfAbsent 会自己造默认值。已有的这类文件原样保留，不动。
        // Item 10: only the modelled `data/` files are written; unmodelled saved
        // data stays absent (official computeIfAbsent builds defaults). Existing
        // files of that kind are left untouched.
        Ok(files)
    }

    /// 测试专用：把 `encode_saves` 的字节同步落盘（模拟 IO 线程），便于断言文件内容。
    /// Test-only: write `encode_saves` bytes synchronously, standing in for the IO thread.
    #[cfg(test)]
    pub(crate) fn save_all(&mut self, global: &Global, last_played: i64) -> io::Result<()> {
        for file in self.encode_saves(global, &[], last_played, None)? {
            mc_bamboo_storage::world_dir::safe_replace(
                &file.path,
                &file.bytes,
                file.backup.as_deref(),
            )?;
        }
        Ok(())
    }

    /// 释放 `session.lock`。关服路径最后一步调用；出错也只记日志，不让进程挂死。
    pub fn close(&mut self) {
        self.lock.take();
    }
}

impl Drop for SaveSession {
    fn drop(&mut self) {
        self.close();
    }
}

/// 进服的玩家的三份存档，由连接任务读出并解析好。玩得久的玩家这三份加起来要解析好几毫秒，
/// 几十人同一刻进服时不能都压在世界线程上。没有存档、没启用存档或者文件读不了的那份是空的，
/// 按新玩家处理。
///
/// A joining player's three save files, read and parsed by the connection task. For someone who
/// has played for long that takes several milliseconds, too much to put on the world thread when
/// dozens join in one tick. A file that is missing, unreadable or not in use is left empty and
/// the player starts anew in that respect.
#[derive(Debug, Default)]
pub struct PlayerSaves {
    /// `players/data/<uuid>.dat`
    pub(crate) data: Option<Box<PlayerData>>,
    /// `players/advancements/<uuid>.json`
    pub(crate) advancements: Option<ProgressFile>,
    /// `players/stats/<uuid>.json`
    pub(crate) stats: Option<StatsCounter>,
    /// 读的时候 [`PlayerFiles`] 里留着的是哪一次写的。
    /// Which writes [`PlayerFiles`] held when these were read.
    pub(crate) seen: Seen,
}

impl PlayerSaves {
    /// 见 [`InboundSender::load_player`](crate::inbound::InboundSender::load_player)。
    pub(crate) fn load(
        root: &std::path::Path,
        uuid_bytes: &[u8; 16],
        world: &mc_bamboo_data::world_data::Shared,
        files: &PlayerFiles,
    ) -> Self {
        let _bound = world.bind();
        let uuid = mc_bamboo_storage::world_dir::player_uuid_string(uuid_bytes);
        let mut saves = Self::default();
        for file in files.read_unwritten(&uuid, &mut saves) {
            match file {
                PlayerFile::Save => {
                    let dir = WorldDir::new(root);
                    saves.data =
                        mc_bamboo_storage::world_dir::read_player_data(&dir, &uuid).map(Box::new);
                }
                PlayerFile::Text(PlayerTextFile::Stats) => {
                    saves.stats =
                        load_player_stats(root, uuid_bytes).map(|text| StatsCounter::parse(&text));
                }
                PlayerFile::Text(PlayerTextFile::Advancements) => {
                    saves.advancements = load_player_advancements(root, uuid_bytes);
                }
            }
        }
        saves
    }
}

#[cfg(any(test, feature = "plugin-test"))]
impl PlayerSaves {
    /// 测试给出的存档字节和统计原文，当成从盘上读的。
    /// Save bytes and statistics text given by a test, as if read from the disk.
    pub(crate) fn for_test(data: Option<Vec<u8>>, stats: Option<String>) -> Self {
        Self {
            data: data.map(|bytes| Box::new(PlayerData::from_gzip(&bytes).expect("a valid save"))),
            stats: stats.map(|text| StatsCounter::parse(&text)),
            ..Self::default()
        }
    }
}

/// 一个不在线的人最新的存档：还没写完的从内存里读，别的从盘上读。没有就是没来过。
/// The latest save of someone offline: from memory while it is being written, from the disk
/// otherwise. `None` for someone who never played.
pub(crate) fn load_player_save(
    root: &std::path::Path,
    person: uuid::Uuid,
    files: &PlayerFiles,
) -> Option<Box<PlayerData>> {
    let uuid = mc_bamboo_storage::world_dir::player_uuid_string(person.as_bytes());
    let read = || {
        mc_bamboo_storage::world_dir::read_player_data(&WorldDir::new(root), &uuid).map(Box::new)
    };
    files.unwritten_save(&uuid).or_else(read)
}

/// 玩家存档的原始 gzip 字节。
#[cfg(test)]
pub(crate) fn load_player_bytes(root: &std::path::Path, uuid_bytes: &[u8; 16]) -> Option<Vec<u8>> {
    let uuid = mc_bamboo_storage::world_dir::player_uuid_string(uuid_bytes);
    mc_bamboo_storage::world_dir::read_player_bytes(&WorldDir::new(root), &uuid)
}

/// 读官方 `players/advancements/<uuid>.json` 并解析好。没有这份文件或者解析不了时
/// 返回 `None`，从头开始。
///
/// Read and parse official `players/advancements/<uuid>.json`. `None` without the file or when
/// it does not parse: the player starts over.
pub(crate) fn load_player_advancements(
    root: &std::path::Path,
    uuid_bytes: &[u8; 16],
) -> Option<ProgressFile> {
    let uuid = mc_bamboo_storage::world_dir::player_uuid_string(uuid_bytes);
    let text = mc_bamboo_storage::world_dir::read_player_advancements(&WorldDir::new(root), &uuid)?;
    ProgressFile::decode(&text).ok()
}

/// 官方 `players/stats/<uuid>.json` 的原文。
///
/// The text of official `players/stats/<uuid>.json`.
pub(crate) fn load_player_stats(root: &std::path::Path, uuid_bytes: &[u8; 16]) -> Option<String> {
    let uuid = mc_bamboo_storage::world_dir::player_uuid_string(uuid_bytes);
    mc_bamboo_storage::world_dir::read_player_stats(&WorldDir::new(root), &uuid)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("bamboo-save-session-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn open_creates_layout_and_level_and_data() {
        let tmp = TempDir::new("open");
        let (mut session, source) = SaveSession::open(&tmp.0).unwrap();
        assert_eq!(source, LevelSource::Fresh);
        assert!(!session.dir().level_dat().exists());
        assert!(
            session
                .dir()
                .region_dir(mc_bamboo_core::DimId::Overworld)
                .is_dir()
        );
        // 补 10：全新世界开服时不写任何 saved data 空文件，第一次存盘才写。
        assert!(!session.dir().saved_data("minecraft:game_rules").exists());
        assert!(!session.dir().saved_data("minecraft:weather").exists());
        session.save_all(&Global::default(), 456).unwrap();
        // `WeatherData` 开服时 `computeIfAbsent` 就标脏，第一次存盘写出来。
        assert!(session.dir().saved_data("minecraft:weather").exists());
        assert!(session.dir().level_dat().exists());
        assert!(
            session
                .dir()
                .chunk_tickets(mc_bamboo_core::DimId::Overworld)
                .exists()
        );
        // 游戏规则和世界边界都写成官方 codec 的独立文件。
        assert!(session.dir().saved_data("minecraft:game_rules").exists());
        assert!(
            session
                .dir()
                .world_border_dat(mc_bamboo_core::DimId::Overworld)
                .exists()
        );
        session.close();
        // 释放锁之后可以再打开。
        assert!(SaveSession::open(&tmp.0).is_ok());
    }

    /// F3：世界线程只把 `level.dat` / `data/` 编成字节，绝不碰磁盘；
    /// 写盘是 IO 线程的事。
    /// F3: the world thread only encodes `level.dat`/`data/` bytes; the IO
    /// thread does the writing.
    #[test]
    fn encode_saves_only_encodes_bytes_and_never_writes() {
        let tmp = TempDir::new("encode-only");
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        assert!(!session.dir().level_dat().exists());
        let global = Global::default();
        let files = session.encode_saves(&global, &[], 777, None).unwrap();
        assert!(
            files
                .iter()
                .any(|f| f.path == session.dir().level_dat() && f.backup.is_some()),
            "level.dat bytes must be handed over with its _old backup"
        );
        assert!(
            files
                .iter()
                .any(|f| f.path == session.dir().saved_data("minecraft:game_rules")),
            "game rules bytes must be handed over"
        );
        assert!(
            files.iter().any(|f| f.path
                == session
                    .dir()
                    .world_border_dat(mc_bamboo_core::DimId::Overworld)),
            "world border bytes must be handed over"
        );
        // 编码之后磁盘上仍然没有 level.dat：写是 IO 线程稍后做的。
        assert!(
            !session.dir().level_dat().exists(),
            "the world thread must not write the file"
        );
        // 模拟 IO 线程落盘，字节能被官方格式读回。
        for file in &files {
            mc_bamboo_storage::world_dir::safe_replace(
                &file.path,
                &file.bytes,
                file.backup.as_deref(),
            )
            .unwrap();
        }
        assert_eq!(
            mc_bamboo_storage::world_dir::load_level_data(session.dir())
                .data
                .last_played,
            777
        );
    }

    #[test]
    fn second_open_is_refused_while_locked() {
        let tmp = TempDir::new("lock");
        let _session = SaveSession::open(&tmp.0).unwrap();
        assert!(SaveSession::open(&tmp.0).is_err());
    }

    /// 官方只在 TimerQueue 变 dirty 时才写 `scheduled_events.dat`：没排过事件的新世界
    /// 不该留下一个空文件，排过（或从存档读过）事件才写。
    ///
    /// The official server writes `scheduled_events.dat` only once the TimerQueue is
    /// dirty: a fresh world that never scheduled anything must not leave an empty file,
    /// while a queued event (or one read from a save) is written.
    #[test]
    fn scheduled_events_file_is_encoded_only_when_touched() {
        let tmp = TempDir::new("scheduled-events");
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        let path = session.dir().saved_data("minecraft:scheduled_events");

        let fresh = Global::default();
        let files = session.encode_saves(&fresh, &[], 1, None).unwrap();
        assert!(
            !files.iter().any(|f| f.path == path),
            "没排过事件就不编码这个文件"
        );

        let mut global = Global::default();
        global.packs.schedule.schedule(
            "a:f",
            10,
            crate::datapack::schedule::Callback::Function("a:f".to_owned()),
        );
        let files = session.encode_saves(&global, &[], 2, None).unwrap();
        assert!(
            files.iter().any(|f| f.path == path),
            "排过事件就编码这个文件"
        );
    }

    /// 别的版本存的世界（`level.dat` 的 `DataVersion` 不是 5023）必须拒绝打开。
    /// 区块解码只认 5023：硬开的话每个区块都被当成读坏、从种子重新生成，下一次
    /// 存盘就把玩家的建筑盖掉，`level.dat` 的版本号也被改写成 5023。官方对更新的
    /// 版本拒绝降级、对更旧的版本走升级，都不会这样毁档。
    ///
    /// A world saved by another version (`DataVersion` in `level.dat` is not
    /// 5023) must be refused. The chunk decoder accepts 5023 only: opening it
    /// anyway treats every chunk as unreadable, regenerates it from the seed, and
    /// the next save replaces the player's builds while `level.dat` is rewritten
    /// as 5023. Vanilla refuses a downgrade and upgrades older worlds; neither
    /// destroys the save.
    #[test]
    fn a_world_saved_by_another_version_is_refused() {
        use mc_bamboo_data::version::DATA_VERSION;
        use mc_bamboo_storage::world_dir::save_level_data;

        for other in [DATA_VERSION - 1, DATA_VERSION + 1] {
            let tmp = TempDir::new(&format!("other-version-{other}"));
            let dir = WorldDir::new(&tmp.0);
            dir.create_layout().unwrap();
            let level = LevelData {
                data_version: other,
                ..LevelData::default()
            };
            save_level_data(&dir, &level).unwrap();
            let before = std::fs::read(dir.level_dat()).unwrap();

            let error = SaveSession::open(&tmp.0)
                .expect_err("a world from another version must not be opened");
            assert!(error.to_string().contains(&other.to_string()), "{error}");
            let shown = error.to_string();
            let steps = ["备份", "副本", "--forceUpgrade", "stop"];
            assert!(shown.contains(&tmp.0.display().to_string()), "{shown}");
            // 旧的说清怎么升级；新的升级帮不上忙，不能给错的办法。
            // An older world gets the upgrade steps; they would not help a newer one.
            assert_eq!(
                steps.iter().all(|step| shown.contains(step)),
                other < DATA_VERSION,
                "{shown}"
            );
            assert_eq!(shown.contains("不能降级"), other > DATA_VERSION, "{shown}");
            assert_eq!(std::fs::read(dir.level_dat()).unwrap(), before);

            // 拒绝之后锁已经放开：同版本的世界照常能开。
            // The lock is released after the refusal: a matching world still opens.
            save_level_data(&dir, &LevelData::default()).unwrap();
            assert!(SaveSession::open(&tmp.0).is_ok());
        }
    }

    /// 两份关卡文件都读不出来时照官方停下来，不能当成新世界接着写；放回一份好的就能开。
    ///
    /// With both level files unreadable, stop as vanilla does instead of carrying on as a fresh
    /// world; one good file put back opens it.
    #[test]
    fn unreadable_level_files_keep_the_world_closed() {
        use mc_bamboo_storage::world_dir::save_level_data;

        let tmp = TempDir::new("bad-level-files");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        save_level_data(&dir, &LevelData::default()).unwrap();
        let good = std::fs::read(dir.level_dat()).unwrap();
        std::fs::write(dir.level_dat(), b"cut off").unwrap();
        std::fs::write(dir.level_dat_old(), &good[..good.len() / 2]).unwrap();

        let error = SaveSession::open(&tmp.0).expect_err("读不出来就不能开");
        let shown = error.to_string();
        assert!(shown.contains(&tmp.0.display().to_string()), "{shown}");
        assert!(shown.contains("level.dat_old"), "{shown}");
        assert_eq!(std::fs::read(dir.level_dat()).unwrap(), b"cut off");

        std::fs::write(dir.level_dat_old(), &good).unwrap();
        let (_session, source) = SaveSession::open(&tmp.0).unwrap();
        assert_eq!(source, LevelSource::Fallback);
        assert_eq!(std::fs::read(dir.level_dat()).unwrap(), good);
    }

    /// 种子的文件读坏时不能当成没有：那样会换一个新种子，再把它盖掉。别的世界数据从头开始，
    /// 旁边留一份副本。
    ///
    /// An unreadable seed file must not count as missing: that would pick a new seed and write over
    /// it. Other world data starts over with a copy kept next to it.
    #[test]
    fn an_unreadable_seed_file_keeps_the_world_closed() {
        use mc_bamboo_storage::world_dir::save_level_data;

        let tmp = TempDir::new("bad-seed-file");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        save_level_data(&dir, &LevelData::default()).unwrap();
        let settings = dir.saved_data("minecraft:world_gen_settings");
        let weather = dir.saved_data("minecraft:weather");
        std::fs::write(&settings, b"cut off").unwrap();
        std::fs::write(&weather, b"cut off too").unwrap();

        let error = SaveSession::open(&tmp.0).expect_err("种子读不出来就不能开");
        let shown = error.to_string();
        assert!(shown.contains(&settings.display().to_string()), "{shown}");
        assert!(shown.contains("种子") && shown.contains("seed"), "{shown}");
        let files = || {
            let mut names: Vec<_> = std::fs::read_dir(settings.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(files(), ["weather.dat", "world_gen_settings.dat"]);
        assert_eq!(std::fs::read(&settings).unwrap(), b"cut off");

        std::fs::remove_file(&settings).unwrap();
        assert!(SaveSession::open(&tmp.0).is_ok());
        let mut kept = files();
        kept.retain(|name| name.starts_with("weather_corrupted_") && name.ends_with(".dat"));
        assert_eq!(kept.len(), 1, "{kept:?}");
        let kept = settings.with_file_name(&kept[0]);
        assert_eq!(std::fs::read(kept).unwrap(), b"cut off too");
    }

    /// 主世界一个好区块，下界 `pos` 一个 `saved` 版本存的。
    ///
    /// One good chunk in the overworld, one saved by version `saved` at `pos` in the nether.
    fn put_chunks(dir: &WorldDir, pos: mc_bamboo_core::ChunkPos, saved: i32) {
        use mc_bamboo_storage::anvil::{RegionCompression, RegionPos, open_region};

        for (dim, pos, version) in [
            (
                DimId::Overworld,
                mc_bamboo_core::ChunkPos::new(0, 0),
                DATA_VERSION,
            ),
            (DimId::Nether, pos, saved),
        ] {
            let mut bytes = Vec::new();
            mc_bamboo_nbt::write_named(
                "",
                &Tag::Compound(vec![("DataVersion".to_owned(), Tag::Int(version))]),
                &mut bytes,
            );
            open_region(
                dir.region_dir(dim),
                RegionPos::of(pos),
                RegionCompression::Zlib,
            )
            .unwrap()
            .write(pos, Some(&bytes), 1)
            .unwrap();
        }
    }

    /// `level.dat` 是 26.3 的、里面还有别的版本存的区块，也不许打开：说清有几个、在哪个维度、
    /// 怎么办，一个文件都不写。
    ///
    /// A 26.3 `level.dat` with chunks of another version inside is refused too: how many, in which
    /// dimension and what to do, without writing any file.
    #[test]
    fn chunks_of_another_version_are_refused_before_anything_is_written() {
        use mc_bamboo_core::ChunkPos;
        use mc_bamboo_storage::world_dir::save_level_data;

        let old = [
            " 1 个区块（下界 1 个",
            "下界 [3, -40]",
            "旧版",
            "备份",
            "--forceUpgrade",
            "stop",
        ];
        let new = [
            " 1 个区块（下界 1 个",
            "下界 [3, -40]",
            "更新",
            "不能降级",
            "备份",
        ];
        let lz4 = [
            " 1 个区块（下界 1 个",
            "下界 [3, -40]",
            "备份",
            "region-file-compression 改成 deflate",
            "--forceUpgrade --recreateRegionFiles",
        ];
        for (name, saved, parts) in [
            ("old", 3465, &old[..]),
            ("new", DATA_VERSION + 1, &new[..]),
            ("lz4", DATA_VERSION, &lz4[..]),
        ] {
            let tmp = TempDir::new(&format!("chunk-version-{name}"));
            let dir = WorldDir::new(&tmp.0);
            save_level_data(&dir, &LevelData::default()).unwrap();
            put_chunks(&dir, ChunkPos::new(3, -40), saved);
            let file = dir.region_dir(DimId::Nether).join("r.0.-2.mca");
            if name == "lz4" {
                let mut bytes = std::fs::read(&file).unwrap();
                bytes[8192 + 4] = 4;
                std::fs::write(&file, bytes).unwrap();
            }
            let before = std::fs::read(&file).unwrap();
            for error in [
                check_world(&tmp.0).unwrap_err(),
                SaveSession::open(&tmp.0).unwrap_err(),
            ] {
                let error = error.to_string();
                for part in parts.iter().chain(&[&*tmp.0.display().to_string()]) {
                    assert!(error.contains(part), "{part} / {error}");
                }
            }
            assert_eq!(std::fs::read(&file).unwrap(), before);
            assert!(!tmp.0.join("session.lock").exists());
            assert!(!dir.entities_dir(DimId::Overworld).exists());
        }
    }

    /// 每个存档只查一次：查过的记在 `level.dat` 里。官方服务端重写 `level.dat`、运行中碰到读不了
    /// 的区块，都会让下一次开服重查。
    ///
    /// A save is checked once and `level.dat` remembers it. A `level.dat` rewritten by vanilla, or
    /// a chunk that could not be read at run time, makes the next start check again.
    #[test]
    fn the_chunks_of_a_save_are_checked_once() {
        use mc_bamboo_core::ChunkPos;
        use mc_bamboo_storage::world_dir::save_level_data;

        let tmp = TempDir::new("chunks-checked");
        let dir = WorldDir::new(&tmp.0);
        put_chunks(&dir, ChunkPos::new(1, 1), DATA_VERSION);
        assert!(check_world(&tmp.0).unwrap());
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        session.save_all(&Global::default(), 1).unwrap();
        session.close();

        // 查过之后放进来的旧区块要靠运行时的保护，这里用来看有没有重查。
        // Old chunks put in after the check are left to the run-time protection; here they show
        // whether the check ran again.
        put_chunks(&dir, ChunkPos::new(1, 1), 3465);
        assert!(check_world(&tmp.0).unwrap());
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        session.check_chunks_again();
        session.save_all(&Global::default(), 2).unwrap();
        session.close();
        assert!(check_world(&tmp.0).is_err());
        assert!(SaveSession::open(&tmp.0).is_err());

        put_chunks(&dir, ChunkPos::new(1, 1), DATA_VERSION);
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        session.save_all(&Global::default(), 3).unwrap();
        session.close();
        put_chunks(&dir, ChunkPos::new(1, 1), 3465);
        assert!(check_world(&tmp.0).unwrap());
        let mut level = load_level_data(&dir).data;
        level.root_preserved.clear();
        save_level_data(&dir, &level).unwrap();
        assert!(check_world(&tmp.0).is_err());
    }

    #[test]
    fn auto_save_toggles() {
        let tmp = TempDir::new("autosave");
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        assert!(session.auto_save());
        session.set_auto_save(false);
        assert!(!session.auto_save());
    }

    /// 运行时的游戏规则、世界设置、世界边界、世界时钟和游戏时间写盘后再开一局，
    /// startup 路径都要还原回来。
    /// Runtime game rules, world settings, border, clocks and game time all
    /// survive a save/reopen through the startup path.
    #[test]
    fn runtime_settings_round_trip_through_disk() {
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::gamerules;
        use mc_bamboo_protocol::packet::play::GameMode;

        let tmp = TempDir::new("roundtrip");
        let mut global = Global::default();
        let index = gamerules::find("minecraft:random_tick_speed").unwrap();
        assert!(matches!(
            global.rules_mut().assign(index, "11"),
            crate::gamerules::Assignment::Updated(_)
        ));
        global.state_mut().default_game_mode = GameMode::Survival;
        global.state_mut().difficulty = crate::world_state::Difficulty::Hard;
        global.state_mut().spawn = crate::world_state::RespawnData::of(
            mc_bamboo_core::DimId::Overworld,
            BlockPos::new(100, 70, -200),
            45.0,
            20.0,
        );
        let border = global.world_border_mut();
        let _ = border.set_center(12.0, -8.0);
        let _ = border.set_size(321.0);
        let _ = border.set_warning_time(42);
        global.restore_game_time(4242);
        let clock = global.clock_named_mut("minecraft:overworld").unwrap();
        clock.set_total_ticks(18_000);
        clock.set_rate(3.0);
        clock.set_paused(false);
        let clocks = global.clocks();
        {
            let weather = &mut global.state_mut().weather;
            weather.raining = true;
            weather.thundering = true;
            weather.rain_time = 1_200;
            weather.thunder_time = 600;
            weather.rain_level = 0.4;
            weather.thunder_level = 0.3;
        }

        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1234).unwrap();
            session.close();
        }

        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        assert_eq!(session.level().time, 4242, "level.dat 的 Time 是游戏时间");
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        crate::save_data::apply_level_data(restored.state_mut(), session.level());
        restored.restore_game_time(session.level().time);
        session
            .startup()
            .apply(&mut restored, &mut region, session.level().time);

        assert_eq!(restored.rules().int(index), 11);
        assert_eq!(restored.state().default_game_mode, GameMode::Survival);
        assert_eq!(
            restored.state().difficulty,
            crate::world_state::Difficulty::Hard
        );
        assert_eq!(restored.state().spawn.pos, BlockPos::new(100, 70, -200));
        let settings = restored.world_border().export_settings();
        assert_eq!(settings.center_x, 12.0);
        assert_eq!(settings.center_z, -8.0);
        assert_eq!(settings.size, 321.0);
        assert_eq!(settings.warning_time, 42);
        assert_eq!(restored.time().0, 4242);
        assert_eq!(restored.clocks(), clocks, "两份世界时钟逐字段恢复");
        assert_eq!(session.level().last_played, 1234);
        // `weather.dat` 读回计时和开关；`prepareWeather` 把下雨、打雷的强度直接设成 1，
        // 上一刻的强度留 0。
        // `weather.dat` restores the timers and flags; `prepareWeather` sets the rain and
        // thunder levels straight to 1 and leaves the previous-tick levels at 0.
        let weather = restored.state().weather;
        assert!(weather.raining && weather.thundering);
        assert_eq!(
            (weather.rain_time, weather.thunder_time, weather.clear_time),
            (1_200, 600, 0)
        );
        assert_eq!((weather.rain_level, weather.thunder_level), (1.0, 1.0));
        assert_eq!((weather.o_rain_level, weather.o_thunder_level), (0.0, 0.0));
    }

    /// 存档里 Bamboo 没有运行时状态的字段，存盘时按读进来的值写回，和官方
    /// `PrimaryLevelData` 一样（`LevelSettings.parse` 读进来的设置原样留着）：
    /// `level.dat` 的 hardcore、allowCommands、LevelName、数据包和特性列表、
    /// 服务器品牌、版本历史、单人 UUID，`world_gen_settings.dat` 整份，
    /// 以及 `game_rules.dat` 里默认特性没开的规则。
    ///
    /// Fields Bamboo has no runtime state for are written back as they were loaded,
    /// as vanilla's `PrimaryLevelData` keeps what `LevelSettings.parse` read:
    /// hardcore, allowCommands, LevelName, data packs and features, server brands,
    /// version history and the single-player UUID in `level.dat`, the whole
    /// `world_gen_settings.dat`, and rules in `game_rules.dat` that the default
    /// feature set leaves disabled.
    #[test]
    fn unmodelled_saved_fields_survive_a_load_and_save() {
        use mc_bamboo_data::version::DATA_VERSION;
        use mc_bamboo_nbt::Tag;
        use mc_bamboo_storage::{
            level_dat::{DataPacks, DifficultySettings},
            world_dir::{read_saved_data, save_level_data, write_saved_data_at},
        };

        let tmp = TempDir::new("unmodelled");
        let dir = WorldDir::new(&tmp.0);
        dir.create_layout().unwrap();
        let pack = tmp.0.join("datapacks/pack");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack": {"description": "pack", "min_format": 121, "max_format": 121}}"#,
        )
        .unwrap();
        let original = LevelData {
            level_name: "Old Name".to_owned(),
            allow_commands: true,
            difficulty: DifficultySettings {
                difficulty: "hard".to_owned(),
                hardcore: true,
                locked: true,
            },
            server_brands: vec!["fabric".to_owned()],
            was_modded: true,
            removed_features: vec!["minecraft:trade_rebalance".to_owned()],
            version_history: vec![DATA_VERSION - 7],
            data_packs: Some(DataPacks {
                enabled: vec!["vanilla".to_owned(), "file/pack".to_owned()],
                disabled: vec!["bundle".to_owned()],
            }),
            enabled_features: vec![
                "minecraft:vanilla".to_owned(),
                "minecraft:minecart_improvements".to_owned(),
            ],
            singleplayer_uuid: Some([1, 2, 3, 4]),
            ..LevelData::default()
        };
        save_level_data(&dir, &original).unwrap();
        let gen_path = dir.saved_data("minecraft:world_gen_settings");
        let world_gen = Tag::Compound(vec![
            ("bonus_chest".to_owned(), Tag::Byte(1)),
            ("seed".to_owned(), Tag::Long(42)),
            ("generate_structures".to_owned(), Tag::Byte(1)),
            (
                "dimensions".to_owned(),
                Tag::Compound(vec![
                    (
                        "minecraft:overworld".to_owned(),
                        Tag::Compound(vec![
                            (
                                "type".to_owned(),
                                Tag::String("minecraft:overworld".to_owned()),
                            ),
                            (
                                "generator".to_owned(),
                                Tag::Compound(vec![
                                    ("type".to_owned(), Tag::String("minecraft:noise".to_owned())),
                                    (
                                        "biome_source".to_owned(),
                                        Tag::Compound(vec![
                                            (
                                                "type".to_owned(),
                                                Tag::String("minecraft:fixed".to_owned()),
                                            ),
                                            (
                                                "biome".to_owned(),
                                                Tag::String("minecraft:plains".to_owned()),
                                            ),
                                        ]),
                                    ),
                                    (
                                        "settings".to_owned(),
                                        Tag::String("minecraft:overworld".to_owned()),
                                    ),
                                ]),
                            ),
                        ]),
                    ),
                    (
                        "minecraft:the_nether".to_owned(),
                        Tag::Compound(vec![(
                            "type".to_owned(),
                            Tag::String("minecraft:the_nether".to_owned()),
                        )]),
                    ),
                ]),
            ),
        ]);
        write_saved_data_at(&gen_path, &world_gen).unwrap();
        let rules_path = dir.saved_data("minecraft:game_rules");
        write_saved_data_at(
            &rules_path,
            &Tag::Compound(vec![
                ("minecraft:random_tick_speed".to_owned(), Tag::Int(7)),
                ("minecraft:max_minecart_speed".to_owned(), Tag::Int(20)),
            ]),
        )
        .unwrap();

        {
            let (mut session, source) = SaveSession::open(&tmp.0).unwrap();
            assert_eq!(source, LevelSource::Primary);
            let mut global = Global::default();
            // 数据包是建模了的：照 `World::new` 按 `level.dat` 的启用列表打开（官方
            // `configurePackRepository`）。盘上有 `file/pack`，没有 `bundle` 这个包。
            // Data packs are modelled: open them from the enabled list of `level.dat` as
            // `World::new` does (official `configurePackRepository`). `file/pack` is on
            // disk; no `bundle` pack exists.
            let packs = session.level().data_packs.clone().unwrap_or_default();
            global.packs = crate::datapack::PackState::open(
                Some(tmp.0.join("datapacks")),
                &mc_bamboo_datapack::PackConfig {
                    enabled: packs.enabled,
                    disabled: packs.disabled,
                },
                crate::datapack::DEFAULT_FUNCTION_PERMISSION,
            )
            .unwrap();
            let mut region = crate::region::Region::new(2, 20, false);
            crate::save_data::apply_level_data(global.state_mut(), session.level());
            session
                .startup()
                .apply(&mut global, &mut region, session.level().time);
            let index = mc_bamboo_data::gamerules::find("minecraft:random_tick_speed").unwrap();
            assert_eq!(
                global.rules().int(index),
                7,
                "the rest of the file still loads"
            );
            session.save_all(&global, 99).unwrap();
            session.close();
        }

        let saved = mc_bamboo_storage::world_dir::load_level_data(&dir).data;
        assert!(saved.difficulty.hardcore, "hardcore");
        assert!(saved.difficulty.locked, "difficulty lock");
        assert_eq!(saved.difficulty.difficulty, "hard");
        assert!(saved.allow_commands, "allowCommands");
        assert_eq!(saved.level_name, "Old Name");
        // 官方 `configurePackRepository` 重写这个配置：缺的包（`bundle` 不存在）从禁用表里
        // 掉出去，盘上有的 `file/pack` 留在启用表里（官方还会把没启用的内置 feature 包列进
        // 禁用表；Bamboo 没有内置 feature 包，README 已知限制）。
        // Official `configurePackRepository` rewrites this configuration: a missing pack
        // (`bundle` does not exist) drops out of the disabled list, and `file/pack`, which is
        // on disk, stays enabled (the official server also lists the built-in feature packs
        // left off as disabled; Bamboo has none, a README known limitation).
        assert_eq!(
            saved.data_packs,
            Some(DataPacks {
                enabled: vec!["vanilla".to_owned(), "file/pack".to_owned()],
                disabled: Vec::new(),
            })
        );
        assert_eq!(saved.enabled_features, original.enabled_features);
        assert_eq!(saved.removed_features, original.removed_features);
        assert_eq!(
            saved.server_brands,
            vec!["fabric".to_owned(), "vanilla".to_owned()],
            "setModdedInfo adds vanilla to the known brands"
        );
        assert!(saved.was_modded, "wasModded |= false keeps true");
        assert_eq!(saved.version_history, vec![DATA_VERSION - 7, DATA_VERSION]);
        assert_eq!(saved.singleplayer_uuid, Some([1, 2, 3, 4]));
        assert_eq!(
            read_saved_data(&dir, "minecraft:world_gen_settings"),
            Some(world_gen)
        );
        let rules = read_saved_data(&dir, "minecraft:game_rules").unwrap();
        let rule = |name: &str| match &rules {
            Tag::Compound(entries) => entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone()),
            _ => None,
        };
        assert_eq!(rule("minecraft:random_tick_speed"), Some(Tag::Int(7)));
        assert_eq!(rule("minecraft:max_minecart_speed"), Some(Tag::Int(20)));
    }

    /// `/data modify storage` 写下的标签必须跨重启存活：文件名、NBT 信封和
    /// `contents` 结构都按官方 `CommandStorage` / `SavedDataStorage`。
    #[test]
    fn command_storage_round_trips_through_official_layout() {
        use mc_bamboo_nbt::Tag;
        use mc_bamboo_storage::world_dir::read_saved_data_at;

        let tmp = TempDir::new("command-storage");
        let mut global = Global::default();
        global.command_storage.set(
            "minecraft:test",
            Tag::Compound(vec![
                ("Value".to_owned(), Tag::Int(7)),
                ("Name".to_owned(), Tag::String("hi".to_owned())),
            ]),
        );
        global.command_storage.set(
            "bamboo:other",
            Tag::Compound(vec![("Other".to_owned(), Tag::Int(3))]),
        );
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1).unwrap();
            session.close();
        }
        let expected_minecraft = Tag::Compound(vec![(
            "contents".to_owned(),
            Tag::Compound(vec![(
                "test".to_owned(),
                Tag::Compound(vec![
                    ("Value".to_owned(), Tag::Int(7)),
                    ("Name".to_owned(), Tag::String("hi".to_owned())),
                ]),
            )]),
        )]);
        assert_eq!(
            read_saved_data_at(&tmp.0.join("data/minecraft/command_storage.dat")),
            Some(expected_minecraft)
        );
        assert!(
            tmp.0.join("data/bamboo/command_storage.dat").exists(),
            "非 minecraft 命名空间也单独一份"
        );
        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        assert_eq!(
            restored.command_storage.get("minecraft:test"),
            global.command_storage.get("minecraft:test")
        );
        assert_eq!(
            restored.command_storage.get("bamboo:other"),
            global.command_storage.get("bamboo:other")
        );
    }

    /// 流浪商人的倒数和概率跨重启接着算，主控下一次发布不会把它冲掉。
    ///
    /// The wandering trader's countdown and chance carry on after a restart, and the master's
    /// next publish does not wipe them.
    #[test]
    fn wandering_trader_timer_survives_a_restart() {
        use mc_bamboo_blocks::entity::mob::wandering_trader_spawner::WanderingTraderData;
        let tmp = TempDir::new("trader");
        let saved = WanderingTraderData::from_tag(3_600, 75);
        let mut global = Global::default();
        global.set_wandering_trader_data(saved);
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1).unwrap();
            session.close();
        }
        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        restored.publish(&mut region);
        assert_eq!(restored.wandering_trader_data(), saved);
        assert_eq!(region.global.wandering_trader_data, saved);
    }

    /// 计分板和队伍跨重启存活：每次存盘都写 `data/minecraft/scoreboard.dat`，开服读回。
    ///
    /// The scoreboard and teams survive a restart: every save writes
    /// `data/minecraft/scoreboard.dat` and start-up reads it back.
    #[test]
    fn scoreboard_round_trips_through_save_session() {
        let tmp = TempDir::new("scoreboard");
        let mut global = Global::default();
        let board = global.scoreboard_mut();
        assert!(board.add_objective(
            "kills",
            "dummy",
            false,
            false,
            mc_bamboo_protocol::text::Component::text("Kills")
        ));
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&Global::default(), 1).unwrap();
            assert!(session.dir().saved_data("minecraft:scoreboard").exists());
            session.save_all(&global, 2).unwrap();
            session.close();
        }
        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        assert!(restored.scoreboard().objective_exists("kills"));
        assert_eq!(
            restored.scoreboard().to_saved_tag(),
            global.scoreboard().to_saved_tag()
        );
    }

    /// 命令建的 Boss 栏跨重启存活：写 `data/minecraft/custom_boss_events.dat`，开服读回，
    /// 选中的玩家 UUID 也留着，进服时照旧补发。
    ///
    /// Command-made boss bars survive a restart: `data/minecraft/custom_boss_events.dat` is
    /// written and read back at start-up, keeping the chosen player UUIDs for the join resend.
    #[test]
    fn boss_bars_round_trip_through_save_session() {
        let tmp = TempDir::new("boss_bars");
        let mut global = Global::default();
        *global.boss_bars_mut() = crate::scoreboard::boss::sample();
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1).unwrap();
            assert!(
                session
                    .dir()
                    .saved_data("minecraft:custom_boss_events")
                    .exists()
            );
            session.close();
        }
        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        assert_eq!(restored.boss_bars().ids(), ["minecraft:plain", "pack:raid"]);
        assert_eq!(
            restored.boss_bars().to_saved_tag(),
            global.boss_bars().to_saved_tag()
        );
    }

    /// 天气跨重启存活：`weather.dat` 存五个字段，读回时照 `prepareWeather` 下着雨就从满强度开始；
    /// 缺字段的文件整份作废，回到全 0 的晴天。
    ///
    /// Weather survives a restart: `weather.dat` keeps the five fields, and loading starts a
    /// rain at full strength like `prepareWeather`; a file missing a field is voided back to an
    /// all-zero clear sky.
    #[test]
    fn weather_round_trips_through_save_session() {
        let tmp = TempDir::new("weather");
        let mut global = Global::default();
        {
            let weather = &mut global.state_mut().weather;
            weather.raining = true;
            weather.rain_time = 1234;
            weather.thundering = true;
            weather.thunder_time = 56;
            weather.rain_level = 0.4;
        }
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1).unwrap();
            session.close();
        }
        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        let weather = restored.state().weather;
        assert!(weather.raining && weather.thundering);
        assert_eq!(
            (weather.rain_time, weather.thunder_time, weather.clear_time),
            (1234, 56, 0)
        );
        assert_eq!((weather.rain_level, weather.thunder_level), (1.0, 1.0));
        assert_eq!((weather.o_rain_level, weather.o_thunder_level), (0.0, 0.0));

        let broken =
            mc_bamboo_nbt::Tag::Compound(vec![("raining".to_owned(), mc_bamboo_nbt::Tag::Byte(1))]);
        assert_eq!(
            crate::save_data::restore_weather(&broken),
            crate::world_state::Weather::default()
        );
    }

    /// `/random` 的按名序列跨重启接着取数：开服时新建的那份照官方 `computeIfAbsent` 标脏，第一次
    /// 存盘就写；读回来的不脏，`reset` 也不标脏，取数之后才再写。
    ///
    /// `/random`'s named sequences continue after a restart: a fresh set is dirty like vanilla's
    /// `computeIfAbsent` and written on the first save; a loaded set is clean, `reset` does not
    /// dirty it, and only a draw makes the next save write it again.
    #[test]
    fn random_sequences_round_trip_through_save_session() {
        use mc_bamboo_blocks::random::RandomSource;
        let tmp = TempDir::new("random-sequences");
        let path = |session: &SaveSession| session.dir().saved_data("minecraft:random_sequences");
        let mut global = Global::default();
        global.random_sequences.set_world_seed(1234);
        global.random_sequences.set_seed_defaults(5, true, false);
        let first = global.random_sequences.get("minecraft:dice").next_long();
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1).unwrap();
            assert!(path(&session).exists());
            session.close();
        }
        let expected = global.random_sequences.get("minecraft:dice").next_long();
        assert_ne!(first, expected);

        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        restored.random_sequences.set_world_seed(1234);
        assert_eq!(restored.random_sequences.seed_defaults(), (5, true, false));
        // 读回来不脏、`reset` 也不脏：这次存盘不写（删掉文件看它会不会回来）。
        // Clean after loading and after `reset`: this save does not write (delete the file
        // and see whether it comes back).
        restored.random_sequences.reset("minecraft:other");
        std::fs::remove_file(path(&session)).unwrap();
        session.save_all(&restored, 2).unwrap();
        assert!(!path(&session).exists());
        // 接着上次的状态取数，取过之后再存就写。
        // Draws continue the saved state, and a save after a draw writes again.
        assert_eq!(
            restored.random_sequences.get("minecraft:dice").next_long(),
            expected
        );
        session.save_all(&restored, 3).unwrap();
        assert!(path(&session).exists());
        session.close();
    }

    /// 官方服务器写出的 `command_storage.dat` 也要能读回来：额外直接写一份
    /// gzip 信封（等价于官方 `NbtIo.writeCompressed`），再开一局。
    #[test]
    fn command_storage_reads_official_written_files() {
        use mc_bamboo_nbt::Tag;
        use mc_bamboo_storage::world_dir::write_saved_data_at;

        let tmp = TempDir::new("official-command-storage");
        let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
        let path = session.command_storage_path("minecraft");
        let data = Tag::Compound(vec![(
            "contents".to_owned(),
            Tag::Compound(vec![(
                "test".to_owned(),
                Tag::Compound(vec![("Value".to_owned(), Tag::Int(9))]),
            )]),
        )]);
        write_saved_data_at(&path, &data).unwrap();
        session.close();

        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session.startup().apply(&mut restored, &mut region, 0);
        assert_eq!(
            restored.command_storage.get("minecraft:test"),
            Tag::Compound(vec![("Value".to_owned(), Tag::Int(9))])
        );
    }

    /// `world_clocks.dat` 和 `level.dat` 都是运行时的真值，运行时改了时钟再存，
    /// 重启后不能用第一次存盘的旧值。
    /// Re-saving after a clock change must overwrite the previous clocks file.
    #[test]
    fn world_clocks_and_game_time_are_resaved_from_runtime() {
        let tmp = TempDir::new("resave-time");
        let mut global = Global::default();
        global.restore_game_time(10);
        global.restore_clock(
            "minecraft:overworld",
            crate::global::Clock {
                total_ticks: 100,
                partial_tick: 0.0,
                rate: 1.0,
                paused: false,
            },
        );
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 1).unwrap();
            session.close();
        }
        global.restore_game_time(90);
        global.restore_clock(
            "minecraft:overworld",
            crate::global::Clock {
                total_ticks: 900,
                partial_tick: 0.5,
                rate: 2.0,
                paused: true,
            },
        );
        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            session.save_all(&global, 2).unwrap();
            session.close();
        }

        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored = Global::default();
        restored.restore_game_time(session.level().time);
        let mut region = crate::region::Region::new(2, 20, false);
        session
            .startup()
            .apply(&mut restored, &mut region, session.level().time);
        assert_eq!(restored.time().0, 90);
        assert_eq!(restored.clocks(), global.clocks());
    }

    #[test]
    fn maps_and_last_id_round_trip_through_save_session() {
        let tmp = TempDir::new("maps-roundtrip");
        let mut global = Global::default();
        let mut store = crate::map::MapStore::new();
        let id0 = store.next_map_id();
        let mut data0 = crate::map::MapItemSavedData::create_fresh(
            10.0,
            -20.0,
            1,
            true,
            false,
            "minecraft:overworld",
        );
        data0.set_color(
            7,
            9,
            crate::map::packed_color(crate::map::map_color::WATER, crate::map::Brightness::High),
        );
        store.insert(id0, data0.clone());
        let id1 = store.next_map_id();
        let data1 = data0.locked();
        store.insert(id1, data1.clone());
        global.set_maps(store);

        {
            let (mut session, _) = SaveSession::open(&tmp.0).unwrap();
            let files = session.encode_saves(&global, &[], 123, None).unwrap();
            for file in files {
                mc_bamboo_storage::world_dir::safe_replace(
                    &file.path,
                    &file.bytes,
                    file.backup.as_deref(),
                )
                .unwrap();
            }
            assert!(session.dir().saved_data("minecraft:maps/last_id").exists());
            assert!(session.dir().saved_data("minecraft:maps/0").exists());
            assert!(session.dir().saved_data("minecraft:maps/1").exists());
            session.close();
        }

        let (session, _) = SaveSession::open(&tmp.0).unwrap();
        let mut restored_global = Global::default();
        let mut region = crate::region::Region::new(2, 20, false);
        session
            .startup()
            .apply(&mut restored_global, &mut region, session.level().time);
        assert_eq!(restored_global.maps().index.last_map_id(), 1);
        assert_eq!(region.global.maps.index.last_map_id(), 1);
        let r0 = restored_global.maps().get(0).expect("map 0 loaded");
        assert_eq!(r0.center_x, data0.center_x);
        assert_eq!(r0.center_z, data0.center_z);
        assert_eq!(r0.scale, 1);
        assert!(!r0.locked);
        assert_eq!(r0.colors, data0.colors);
        let r1 = restored_global.maps().get(1).expect("map 1 loaded");
        assert!(r1.locked);
        assert_eq!(r1.colors, data1.colors);
    }
}

#[cfg(test)]
mod missing_enabled_pack {
    use crate::{World, WorldConfig, inbound, world::tests::D6TempDir};
    use mc_bamboo_storage::{
        level_dat::{DataPacks, LevelData},
        world_dir::{WorldDir, save_level_data},
    };
    use std::fs;

    #[test]
    fn legacy_world_is_rejected_before_writing_a_lock_or_modern_layout() {
        for legacy in ["region", "DIM-1", "DIM1"] {
            for existing in [false, true] {
                let tmp = D6TempDir::new("legacy-layout");
                let root = &tmp.0;
                fs::create_dir_all(root.join(legacy)).unwrap();
                fs::write(root.join("level.dat"), b"old level").unwrap();
                let lock = root.join("session.lock");
                if existing {
                    fs::write(&lock, b"original").unwrap();
                }
                assert!(super::check_world(root).is_err());
                let err = super::SaveSession::open(root).err().unwrap();
                assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
                let shown = err.to_string();
                for part in [
                    &*root.display().to_string(),
                    "备份",
                    "副本",
                    "--forceUpgrade",
                    "stop",
                ] {
                    assert!(shown.contains(part), "{part}: {shown}");
                }
                assert!(!root.join("dimensions").exists());
                assert_eq!(fs::read(root.join("level.dat")).unwrap(), b"old level");
                assert_eq!(lock.exists(), existing);
                if existing {
                    assert_eq!(fs::read(lock).unwrap(), b"original");
                }
            }
        }
    }

    #[test]
    fn saved_pack_selection_fails_before_the_world_writes() {
        let tmp = D6TempDir::new("missing-enabled-pack");
        let dir = WorldDir::new(&tmp.0);
        fs::create_dir_all(dir.root()).unwrap();
        save_level_data(
            &dir,
            &LevelData {
                data_packs: Some(DataPacks {
                    enabled: vec![
                        "vanilla".into(),
                        "file/lost".into(),
                        "retired_builtin".into(),
                    ],
                    disabled: Vec::new(),
                }),
                ..LevelData::default()
            },
        )
        .unwrap();
        let before = fs::read(dir.level_dat()).unwrap();
        for backup in [false, true] {
            if backup {
                fs::rename(dir.level_dat(), dir.level_dat_old()).unwrap();
                fs::write(dir.session_lock(), b"old marker").unwrap();
            }
            let file = if backup {
                dir.level_dat_old()
            } else {
                dir.level_dat()
            };
            let outcome = super::SaveSession::open_with(dir.root(), false, |dir, level| {
                crate::datapack::PackState::open_world(
                    dir,
                    level,
                    2,
                    &Default::default(),
                    &Default::default(),
                    None,
                    None,
                )
            });
            let error = outcome.err().unwrap().to_string();
            assert!(error.contains(file.to_str().unwrap()), "{error}");
            assert!(error.contains("file/lost"), "{error}");
            assert!(error.contains("retired_builtin"), "{error}");
            let (_sender, receiver) = inbound::channel();
            World::new(
                WorldConfig {
                    world_dir: Some(tmp.0.clone()),
                    ..Default::default()
                },
                receiver,
            )
            .run();
            assert_eq!(fs::read(&file).unwrap(), before);
            assert!(!dir.root().join("datapacks").exists());
            assert!(!dir.root().join("dimensions").exists());
            assert!(!dir.root().join("data").exists());
            if backup {
                assert!(!dir.level_dat().exists());
                assert_eq!(fs::read(dir.session_lock()).unwrap(), b"old marker");
            } else {
                assert!(!dir.session_lock().exists());
            }
        }
    }

    /// 旧档的生成设置引用了本次没有的维度类型和群系：报出文件和每个键，存档原样留着。
    /// 引用都解得开的同一份设置照常打开。
    ///
    /// Saved generation settings naming a dimension type and a biome this run lacks: the file and
    /// every key are reported and the save stays as it was. The same settings with resolvable
    /// references open normally.
    #[test]
    fn unresolved_generation_references_fail_before_the_world_writes() {
        use mc_bamboo_nbt::Tag;
        use mc_bamboo_storage::world_dir::write_saved_data;

        fn replace(tag: &mut Tag, from: &str, to: &str) {
            match tag {
                Tag::String(value) if value == from => *value = to.to_owned(),
                Tag::Compound(entries) => entries
                    .iter_mut()
                    .for_each(|(_, value)| replace(value, from, to)),
                Tag::List(items) => items.iter_mut().for_each(|item| replace(item, from, to)),
                _ => {}
            }
        }

        let tmp = D6TempDir::new("unresolved-generation-references");
        let dir = WorldDir::new(&tmp.0);
        fs::create_dir_all(dir.root()).unwrap();
        save_level_data(&dir, &LevelData::default()).unwrap();
        let healthy = crate::world_gen_settings::with_all_stems(crate::world_gen_settings::encode(
            &crate::world_options::WorldGenConfig {
                seed: 7,
                level_type: crate::world_options::LevelType::Flat,
                ..Default::default()
            },
        ));
        assert!(crate::world_gen_settings::unresolved_references(&healthy, None).is_empty());
        let mut lost = healthy.clone();
        replace(&mut lost, "minecraft:plains", "probe:lost_biome");
        replace(&mut lost, "minecraft:the_nether", "probe:lost_type");
        write_saved_data(&dir, "minecraft:world_gen_settings", &lost).unwrap();
        let file = dir.saved_data("minecraft:world_gen_settings");
        let before = fs::read(&file).unwrap();
        let level_before = fs::read(dir.level_dat()).unwrap();

        let outcome = super::SaveSession::open_with(dir.root(), false, |dir, level| {
            crate::datapack::PackState::open_world(
                dir,
                level,
                2,
                &Default::default(),
                &Default::default(),
                None,
                None,
            )
        });
        let error = outcome.err().unwrap().to_string();
        assert!(error.contains(file.to_str().unwrap()), "{error}");
        assert!(
            error.contains(
                "minecraft:worldgen/biome probe:lost_biome (dimension minecraft:overworld)"
            ),
            "{error}"
        );
        assert!(
            error.contains(
                "minecraft:dimension_type probe:lost_type (dimension minecraft:the_nether)"
            ),
            "{error}"
        );
        let (_sender, receiver) = inbound::channel();
        World::new(
            WorldConfig {
                world_dir: Some(tmp.0.clone()),
                ..Default::default()
            },
            receiver,
        )
        .run();
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(fs::read(dir.level_dat()).unwrap(), level_before);
        assert!(!dir.root().join("dimensions").exists());
        assert!(!dir.session_lock().exists());

        write_saved_data(&dir, "minecraft:world_gen_settings", &healthy).unwrap();
        let opened = super::SaveSession::open_with(dir.root(), false, |dir, level| {
            crate::datapack::PackState::open_world(
                dir,
                level,
                2,
                &Default::default(),
                &Default::default(),
                None,
                None,
            )
        });
        assert!(opened.is_ok(), "{:?}", opened.err().map(|e| e.to_string()));
    }

    /// 世界目录下每个文件的相对路径和字节。
    /// The relative path and bytes of every file under the world directory.
    fn snapshot(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        fn walk(
            root: &std::path::Path,
            dir: &std::path::Path,
            out: &mut Vec<(std::path::PathBuf, Vec<u8>)>,
        ) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    let relative = path.strip_prefix(root).unwrap().to_owned();
                    out.push((relative, fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
    }

    fn core_definition(path: &str) -> &'static str {
        mc_bamboo_data::world_registries::CORE_FILES
            .iter()
            .find(|(key, _)| *key == path)
            .unwrap()
            .1
    }

    fn write_pack(dir: &WorldDir, name: &str, files: &[(&str, &str)]) {
        let pack = dir.root().join("datapacks").join(name);
        let _ = fs::remove_dir_all(&pack);
        fs::create_dir_all(&pack).unwrap();
        fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
        )
        .unwrap();
        for (relative, text) in files {
            let path = pack.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    /// `initial-enabled-packs` / `initial-disabled-packs` 只管没有 `level.dat` 的新世界（官方
    /// `Main.loadOrCreateConfig`）：先选写着的包，找不到的只记日志；禁用表里的不自动加。
    /// 有 `level.dat` 时照存档选，新出现的包照常自动加进来。
    ///
    /// `initial-enabled-packs` / `initial-disabled-packs` only shape a new world without
    /// `level.dat` (vanilla `Main.loadOrCreateConfig`): the listed packs come first, a missing
    /// one is only logged, and disabled ones are not added automatically. With a `level.dat`
    /// the save decides and new packs are added automatically as usual.
    #[test]
    fn initial_data_packs_choose_the_packs_of_a_new_world_only() {
        let initial = crate::server_properties::InitialDataPacks::parse(
            "vanilla, file/b, file/missing",
            "file/a",
        );
        let open = |dir: &WorldDir| {
            super::SaveSession::open_with(dir.root(), false, |dir, level| {
                crate::datapack::PackState::open_world(
                    dir,
                    level,
                    2,
                    &Default::default(),
                    &initial,
                    None,
                    None,
                )
            })
            .map(|(_, packs)| packs.config())
            .map_err(|error| error.to_string())
        };

        let tmp = D6TempDir::new("initial-data-packs-fresh");
        let dir = WorldDir::new(&tmp.0);
        write_pack(&dir, "a", &[]);
        write_pack(&dir, "b", &[]);
        let fresh = open(&dir).unwrap();
        assert_eq!(fresh.enabled, ["vanilla", "file/b"]);
        assert_eq!(fresh.disabled, ["file/a"]);

        let tmp = D6TempDir::new("initial-data-packs-saved");
        let dir = WorldDir::new(&tmp.0);
        fs::create_dir_all(dir.root()).unwrap();
        save_level_data(&dir, &LevelData::default()).unwrap();
        write_pack(&dir, "a", &[]);
        write_pack(&dir, "b", &[]);
        let saved = open(&dir).unwrap();
        assert_eq!(saved.enabled, ["vanilla", "file/a", "file/b"]);
        assert!(saved.disabled.is_empty());
    }

    #[test]
    fn world_presets_are_saved_before_dimension_overrides_and_reopened_by_stem() {
        use crate::world_options::{LevelType, PresetSelection, WorldGenConfig};
        use mc_bamboo_storage::world_dir::read_saved_data_at;
        let tmp = D6TempDir::new("overworld-stems");
        let dir = WorldDir::new(&tmp.0);
        let selected = PresetSelection::from_properties("probe:ridges", "{}");
        let preset = "data/probe/worldgen/world_preset/ridges.json";
        let dimension = "data/minecraft/dimension/overworld.json";
        let amplified = core_definition("minecraft/worldgen/world_preset/amplified.json");
        let large = core_definition("minecraft/worldgen/world_preset/large_biomes.json");
        let flat = r#"{"type":"overworld","generator":{"type":"flat","settings":{"layers":[{"block":"stone","height":7}],"structure_overrides":[]}}}"#;
        let config = WorldGenConfig {
            level_type: LevelType::Normal,
            seed: 7913,
            generate_structures: false,
            ..Default::default()
        };
        let open = |seed: i64| {
            let (_sender, receiver) = inbound::channel();
            World::new(
                WorldConfig {
                    world_dir: Some(dir.root().to_owned()),
                    world_gen: WorldGenConfig {
                        seed,
                        ..config.clone()
                    },
                    world_preset: Some(selected.clone()),
                    ..Default::default()
                },
                receiver,
            )
        };
        write_pack(&dir, "stems", &[(preset, amplified), (dimension, flat)]);
        let world = open(config.seed);
        let runtime = &world.master.global.world_gen;
        assert_eq!(runtime.level_type, LevelType::Flat);
        assert_eq!(runtime.flat.layers, [(mc_bamboo_data::blocks::STONE, 7)]);
        let chunk = crate::worldgen::generate_biomes(runtime, 0, 0).unwrap();
        assert_eq!(
            chunk.blocks[6][0],
            mc_bamboo_data::state_cell(mc_bamboo_data::blocks::STONE)
        );
        assert_eq!(
            chunk.blocks[7][0],
            mc_bamboo_data::state_cell(mc_bamboo_data::blocks::AIR)
        );
        world.run();
        let saved = || read_saved_data_at(&dir.saved_data("minecraft:world_gen_settings")).unwrap();
        let original = saved();
        let base = crate::world_gen_settings::decode(&original).unwrap();
        assert_eq!(base.level_type, LevelType::Amplified);
        assert_eq!(base.seed, config.seed);
        write_pack(&dir, "stems", &[(preset, large), (dimension, flat)]);
        let world = open(921);
        assert_eq!(world.master.global.world_gen.level_type, LevelType::Flat);
        assert_eq!(world.master.global.world_gen.seed, config.seed);
        world.run();
        assert_eq!(saved(), original);
        write_pack(&dir, "stems", &[(preset, large)]);
        let world = open(922);
        assert_eq!(
            world.master.global.world_gen.level_type,
            LevelType::Amplified
        );
        assert_eq!(world.master.global.world_gen.seed, config.seed);
        drop(world);
        write_pack(
            &dir,
            "stems",
            &[(
                dimension,
                r#"{"type":"overworld","generator":{"type":"probe:unknown"}}"#,
            )],
        );
        let before = snapshot(dir.root());
        let opened = super::SaveSession::open_with(dir.root(), false, |dir, level| {
            crate::datapack::PackState::open_world(
                dir,
                level,
                2,
                &config,
                &Default::default(),
                Some(&selected),
                None,
            )
        });
        assert!(
            opened
                .err()
                .unwrap()
                .to_string()
                .contains("minecraft:dimension minecraft:overworld")
        );
        assert_eq!(snapshot(dir.root()), before);
    }

    #[test]
    fn flat_biome_keys_survive_world_reopen_and_missing_keys_stop_before_writes() {
        use crate::world_options::{PresetSelection, WorldGenConfig};
        use mc_bamboo_data::registries::biome;
        use mc_bamboo_storage::world_dir::read_saved_data_at;
        let tmp = D6TempDir::new("saved-biome");
        let dir = WorldDir::new(&tmp.0);
        let entry = "data/probe/worldgen/biome/aaa.json";
        let plains = core_definition("minecraft/worldgen/biome/plains.json");
        let settings = r#"{"layers":[{"block":"minecraft:stone","height":3}],"biome":"probe:aaa","structure_overrides":[]}"#;
        let open = |selection: Option<PresetSelection>| {
            let (_sender, receiver) = inbound::channel();
            World::new(
                WorldConfig {
                    world_dir: Some(dir.root().to_owned()),
                    world_gen: WorldGenConfig {
                        seed: 1234,
                        generate_structures: false,
                        ..Default::default()
                    },
                    world_preset: selection,
                    ..Default::default()
                },
                receiver,
            )
        };
        let saved = || read_saved_data_at(&dir.saved_data("minecraft:world_gen_settings")).unwrap();
        write_pack(&dir, "frost", &[(entry, plains)]);
        let world = open(Some(PresetSelection::from_properties("flat", settings)));
        let config = &world.master.global.world_gen;
        assert_eq!(config.flat.biome, 0);
        assert_eq!(config.flat.layers, [(mc_bamboo_data::blocks::STONE, 3)]);
        assert_eq!(config.biome_name(0), Some("probe:aaa"));
        world.run();
        let original = saved();
        let refs = crate::world_gen_settings::references(&original);
        assert!(
            refs.references
                .iter()
                .any(|r| r.registry == "minecraft:worldgen/biome" && r.key == "probe:aaa")
        );
        write_pack(
            &dir,
            "frost",
            &[
                (entry, plains),
                ("data/probe/worldgen/biome/aa.json", plains),
            ],
        );
        let world = open(None);
        let config = &world.master.global.world_gen;
        assert_eq!(config.flat.biome, 1);
        let chunk = crate::worldgen::generate_biomes(config, 0, 0).unwrap();
        assert!(chunk.biomes.iter().flatten().all(|&id| id == 1));
        world.run();
        assert_eq!(saved(), original);
        write_pack(&dir, "frost", &[]);
        let before = snapshot(dir.root());
        let error = super::SaveSession::open_with(dir.root(), false, |dir, level| {
            crate::datapack::PackState::open_world(
                dir,
                level,
                2,
                &WorldGenConfig::default(),
                &Default::default(),
                None,
                None,
            )
        })
        .err()
        .unwrap()
        .to_string();
        assert!(
            error.contains("minecraft:worldgen/biome probe:aaa"),
            "{error}"
        );
        assert_eq!(before, snapshot(dir.root()));

        let old = D6TempDir::new("old-plains");
        let dir = WorldDir::new(&old.0);
        fs::create_dir_all(dir.root()).unwrap();
        save_level_data(
            &dir,
            &LevelData {
                data_packs: Some(DataPacks {
                    enabled: vec!["vanilla".into(), "file/frost".into()],
                    disabled: vec![],
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let core = WorldGenConfig::default();
        mc_bamboo_storage::world_dir::write_saved_data(
            &dir,
            "minecraft:world_gen_settings",
            &crate::world_gen_settings::encode(&core),
        )
        .unwrap();
        write_pack(&dir, "frost", &[(entry, plains)]);
        let (session, _) = super::SaveSession::open_with(dir.root(), false, |dir, level| {
            crate::datapack::PackState::open_world(
                dir,
                level,
                2,
                &core,
                &Default::default(),
                None,
                None,
            )
        })
        .unwrap();
        assert_eq!(
            session.loaded_world_gen().unwrap().flat.biome,
            biome::PLAINS as u32 + 1
        );
    }

    #[test]
    fn saved_flat_structure_overrides_resolve_in_the_opened_world() {
        use crate::world_options::{FlatSettings, WorldGenConfig};
        use mc_bamboo_storage::world_dir::write_saved_data;

        let tmp = D6TempDir::new("saved-structure-set");
        let dir = WorldDir::new(&tmp.0);
        fs::create_dir_all(dir.root()).unwrap();
        let config = WorldGenConfig {
            flat: FlatSettings {
                structure_overrides: Some(vec!["probe:villages".to_owned()]),
                ..Default::default()
            },
            ..Default::default()
        };
        save_level_data(
            &dir,
            &LevelData {
                data_packs: Some(DataPacks {
                    enabled: vec!["vanilla".into(), "file/cities".into()],
                    disabled: vec![],
                }),
                ..Default::default()
            },
        )
        .unwrap();
        write_saved_data(
            &dir,
            "minecraft:world_gen_settings",
            &crate::world_gen_settings::encode(&config),
        )
        .unwrap();
        let open = || {
            super::SaveSession::open_with(dir.root(), false, |dir, level| {
                crate::datapack::PackState::open_world(
                    dir,
                    level,
                    2,
                    &config,
                    &Default::default(),
                    None,
                    None,
                )
            })
        };
        write_pack(
            &dir,
            "cities",
            &[(
                "data/probe/worldgen/structure_set/villages.json",
                r#"{
            "placement":{"type":"random_spread","spacing":32,"separation":31,"salt":10387312},
            "structures":[{"structure":"village_plains","weight":1}]
        }"#,
            )],
        );
        {
            let (save, packs) = open().unwrap();
            let mut restored = save.loaded_world_gen().unwrap().clone();
            restored.generation = packs.data.generation.clone();
            assert_eq!(
                restored.flat.structure_overrides,
                config.flat.structure_overrides
            );
            let starts = crate::worldgen_structures::structure_starts(&restored, 0, 0).unwrap();
            assert!(starts.get("minecraft:village_plains").unwrap().is_valid());
        }
        write_pack(&dir, "cities", &[]);
        let before = snapshot(dir.root());
        let error = open().err().unwrap().to_string();
        assert!(
            error.contains("minecraft:worldgen/structure_set probe:villages"),
            "{error}"
        );
        assert_eq!(snapshot(dir.root()), before);
    }

    #[test]
    fn save_guard_follows_pack_links_before_writing() {
        use crate::world_options::{LevelType, WorldGenConfig};

        let tmp = D6TempDir::new("generation-pack-links");
        let dir = WorldDir::new(&tmp.0);
        let config = WorldGenConfig {
            level_type: LevelType::Normal,
            ..Default::default()
        };
        write_pack(
            &dir,
            "surface",
            &[
                (
                    "data/minecraft/worldgen/material_rule/overworld.json",
                    r#"{"type":"sequence","sequence":["probe:extra"]}"#,
                ),
                (
                    "data/probe/worldgen/material_rule/extra.json",
                    r#"{"type":"sequence","sequence":["overworld_caves"]}"#,
                ),
            ],
        );
        fs::write(dir.root().join("datapacks/surface/pack.mcmeta"), r#"{
            "pack":{"description":"surface","min_format":121,"max_format":121},
            "filter":{"block":[{"namespace":"minecraft","path":"worldgen/material_rule/overworld_caves.json"}]}
        }"#).unwrap();
        let before = snapshot(dir.root());
        let opened = super::SaveSession::open_with(dir.root(), false, |dir, level| {
            crate::datapack::PackState::open_world(
                dir,
                level,
                2,
                &config,
                &Default::default(),
                None,
                None,
            )
        });
        let error = opened.err().unwrap().to_string();
        assert!(error.contains("file/surface filters out minecraft:worldgen/material_rule minecraft:overworld_caves (used by dimension minecraft:overworld)"), "{error}");
        assert_eq!(snapshot(dir.root()), before);
    }

    /// 海平面可以改，连噪声高度一起改出维度范围仍拒开。新旧世界都不得写盘。
    /// A sea level change is supported, but noise taller than the dimension still fails before writes.
    #[test]
    fn packs_changing_generation_in_use_fail_before_the_world_writes() {
        use mc_bamboo_storage::world_dir::write_saved_data;

        let overworld = "minecraft/worldgen/noise_settings/overworld.json";
        let core = core_definition(overworld);
        assert_eq!(core.matches("\"sea_level\":63").count(), 1);
        let raised = core.replace("\"sea_level\":63", "\"sea_level\":91");
        let too_tall = raised.replace("\"height\":384", "\"height\":400");
        assert_ne!(too_tall, raised);
        let expected = "file/sea replaces minecraft:worldgen/noise_settings minecraft:overworld \
                        (used by dimension minecraft:overworld)";
        let normal = crate::world_options::WorldGenConfig {
            seed: 1234,
            level_type: crate::world_options::LevelType::Normal,
            ..Default::default()
        };
        let open = |dir: &WorldDir| {
            super::SaveSession::open_with(dir.root(), false, |dir, level| {
                crate::datapack::PackState::open_world(
                    dir,
                    level,
                    2,
                    &normal,
                    &Default::default(),
                    None,
                    None,
                )
            })
        };
        let run = |root: &std::path::Path| {
            let (_sender, receiver) = inbound::channel();
            World::new(
                WorldConfig {
                    world_dir: Some(root.to_owned()),
                    world_gen: normal.clone(),
                    ..Default::default()
                },
                receiver,
            )
            .run();
        };

        // 已有存档。
        // An existing save.
        let tmp = D6TempDir::new("generation-pack-in-use");
        let dir = WorldDir::new(&tmp.0);
        fs::create_dir_all(dir.root()).unwrap();
        save_level_data(
            &dir,
            &LevelData {
                data_packs: Some(DataPacks {
                    enabled: vec!["vanilla".into(), "file/sea".into()],
                    disabled: Vec::new(),
                }),
                ..LevelData::default()
            },
        )
        .unwrap();
        let settings =
            crate::world_gen_settings::with_all_stems(crate::world_gen_settings::encode(&normal));
        write_saved_data(&dir, "minecraft:world_gen_settings", &settings).unwrap();
        write_pack(
            &dir,
            "sea",
            &[(
                "data/minecraft/worldgen/noise_settings/overworld.json",
                &too_tall,
            )],
        );
        let before = snapshot(dir.root());
        let error = open(&dir).err().unwrap().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(
            error.contains(dir.root().join("datapacks").to_str().unwrap()),
            "{error}"
        );
        assert!(
            error.contains("the world was not opened and the save is unchanged"),
            "{error}"
        );
        run(dir.root());
        assert_eq!(snapshot(dir.root()), before);

        write_pack(
            &dir,
            "sea",
            &[(
                "data/minecraft/worldgen/noise_settings/overworld.json",
                &raised,
            )],
        );
        let (_, opened) = open(&dir).unwrap();
        assert_eq!(
            opened
                .data
                .generation
                .as_ref()
                .unwrap()
                .tables
                .settings("minecraft:overworld")
                .unwrap()
                .sea_level,
            91
        );
        drop(opened);

        // 不使用的噪声设置和测试环境不妨碍打开世界。
        // Unused noise settings and test environments do not prevent opening the world.
        write_pack(
            &dir,
            "sea",
            &[
                (
                    "data/minecraft/worldgen/noise_settings/caves.json",
                    &core_definition("minecraft/worldgen/noise_settings/caves.json")
                        .replace("\"sea_level\":32", "\"sea_level\":40"),
                ),
                (
                    "data/probe/test_environment/blue.json",
                    r#"{"type":"minecraft:all_of","definitions":[]}"#,
                ),
            ],
        );
        let opened = open(&dir);
        assert!(opened.is_ok(), "{:?}", opened.err().map(|e| e.to_string()));
        drop(opened);

        // 新世界：只有 `datapacks`，新发现的包默认启用。
        // A new world: only `datapacks`, and a newly found pack is enabled by default.
        let tmp = D6TempDir::new("generation-pack-new-world");
        let dir = WorldDir::new(&tmp.0);
        write_pack(
            &dir,
            "sea",
            &[(
                "data/minecraft/worldgen/noise_settings/overworld.json",
                &too_tall,
            )],
        );
        let before = snapshot(dir.root());
        let error = open(&dir).err().unwrap().to_string();
        assert!(error.contains(expected), "{error}");
        run(dir.root());
        assert_eq!(snapshot(dir.root()), before);
        write_pack(
            &dir,
            "sea",
            &[(
                "data/minecraft/worldgen/noise_settings/overworld.json",
                &raised,
            )],
        );
        let (_, opened) = open(&dir).unwrap();
        assert_eq!(
            opened
                .data
                .generation
                .as_ref()
                .unwrap()
                .tables
                .settings("minecraft:overworld")
                .unwrap()
                .sea_level,
            91
        );
    }
}
