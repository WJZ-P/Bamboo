//! 交给 IO 线程写的玩家文件（存档、统计、进度）记的账，世界线程和连接任务共用一份。
//!
//! 官方在世界线程上同步写完才放玩家走，所以马上重进读到的一定是最新的。这里写是异步的，要
//! 自己保证这一点。每份文件的内容留到确认写完，离开时写的再多留一会儿：
//!
//! - 连接任务进服时先看这里：还没写完的，直接用留着的内容解析，不读盘上的旧文件；
//! - 世界线程放玩家进来时再核对一次：连接任务看过之后又有新的（上一次的离开这才做完），由世界
//!   线程换成新的。
//!
//! The books on the player files (save, statistics, advancements) handed to the IO thread, shared
//! by the world thread and the connection tasks.
//!
//! Vanilla writes them synchronously on the world thread before the player is gone, so whoever
//! rejoins at once reads the latest. Here the writes are asynchronous and that has to be ensured.
//! The contents of every file are kept until its write is confirmed, those written on a leave for
//! a while longer:
//!
//! - a connection task looks here first and parses the kept contents of whatever is not written
//!   yet instead of the old file on disk;
//! - the world thread checks once more when it lets the player in: if something newer has come
//!   since the task looked (the previous leave was only just handled), it takes that.

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{Mutex, MutexGuard, PoisonError},
};

use mc_bamboo_advancements::progress_file::ProgressFile;
use mc_bamboo_storage::{chunk_io::FileBytes, player_data::PlayerData, world_dir::PlayerTextFile};
use tracing::warn;

use crate::{save_session::PlayerSaves, stats::StatsCounter};

/// 离开时写的文件写完以后再留多少次轮询（一刻一次，约一分钟）。连接任务刚看完、还在解析的
/// 时候，离开做完了、也写完了，世界线程要靠它才知道有更新的。解析几毫秒就完，留这么久是给
/// 读盘卡住的机器的。
///
/// How many polls (one per tick, about a minute) a file written on a leave is kept after its
/// write. It tells the world thread that something newer exists when a leave was handled and
/// written while the connection task was still parsing what it found before. Parsing takes a few
/// milliseconds; the rest is for a machine whose disk reads stall.
const KEPT_POLLS: u64 = 1200;

/// 一名玩家的一份文件。 / One of a player's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerFile {
    /// `players/data/<uuid>.dat`
    Save,
    /// `players/stats/<uuid>.json`、`players/advancements/<uuid>.json`
    Text(PlayerTextFile),
}

impl PlayerFile {
    const COUNT: usize = 1 + PlayerTextFile::ALL.len();
    const ALL: [Self; Self::COUNT] = [
        Self::Save,
        Self::Text(PlayerTextFile::Stats),
        Self::Text(PlayerTextFile::Advancements),
    ];

    pub(crate) fn slot(self) -> usize {
        match self {
            Self::Save => 0,
            Self::Text(file) => 1 + file.slot(),
        }
    }
}

struct Held {
    seq: u64,
    bytes: FileBytes,
    /// 离开时写的：写完以后还要再留 [`KEPT_POLLS`]。在线玩家的不用，他要先离开才能重进。
    ///
    /// Written on a leave, so kept for [`KEPT_POLLS`] after the write. An online player's is
    /// not: they have to leave before they can rejoin.
    leaving: bool,
    /// 确认写完了：留到第几次轮询。 / Confirmed written: the poll it is kept until.
    written: Option<u64>,
}

/// 一份还要再交给 IO 线程写的文件。 / A file to hand to the IO thread again.
pub(crate) struct Unwritten {
    pub(crate) uuid: String,
    pub(crate) file: PlayerFile,
    pub(crate) bytes: FileBytes,
    pub(crate) leaving: bool,
}

/// 见模块说明。 / See the module docs.
#[derive(Default)]
pub(crate) struct PlayerFiles(Mutex<Books>);

#[derive(Default)]
struct Books {
    held: HashMap<String, [Option<Held>; PlayerFile::COUNT]>,
    /// 写完了还留着的，按到期先后。 / Written and still kept, in the order they expire.
    expiring: VecDeque<(u64, String)>,
    polls: u64,
}

/// 连接任务看过的每份文件是哪一次写的；没留着就是空的。
/// Which write of each file a connection task saw, if one was kept.
pub(crate) type Seen = [Option<u64>; PlayerFile::COUNT];

impl PlayerFiles {
    fn books(&self) -> MutexGuard<'_, Books> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 交给了 IO 线程。同一份文件之前的内容不用再留：两次写不会乱序。
    ///
    /// Handed to the IO thread. Earlier contents of the same file need not be kept: two writes
    /// never reorder.
    pub(crate) fn hold(
        &self,
        uuid: &str,
        file: PlayerFile,
        seq: u64,
        bytes: FileBytes,
        leaving: bool,
    ) {
        self.books().held.entry(uuid.to_owned()).or_default()[file.slot()] = Some(Held {
            seq,
            bytes,
            leaving,
            written: None,
        });
    }

    /// IO 线程确认写完了。写失败的不要调：内容一直留着，重进还能读到，关服时再写一次。
    ///
    /// The IO thread confirmed the write. Not to be called for a failed one, whose contents stay
    /// for a rejoin and for another try at shutdown.
    pub(crate) fn written(&self, uuid: &str, file: PlayerFile, seq: u64) {
        let mut books = self.books();
        let expires = books.polls + KEPT_POLLS;
        let Some(slots) = books.held.get_mut(uuid) else {
            return;
        };
        let slot = &mut slots[file.slot()];
        let Some(held) = slot.as_mut().filter(|held| held.seq == seq) else {
            return;
        };
        if held.leaving {
            held.written = Some(expires);
            books.expiring.push_back((expires, uuid.to_owned()));
        } else {
            *slot = None;
            books.drop_empty(uuid);
        }
    }

    /// 每刻一次：放掉留够了的。 / Once per tick: let go of what was kept long enough.
    pub(crate) fn poll(&self) {
        let mut books = self.books();
        books.polls += 1;
        let polls = books.polls;
        while books
            .expiring
            .front()
            .is_some_and(|(expires, _)| *expires <= polls)
        {
            let (_, uuid) = books.expiring.pop_front().expect("刚看过有");
            books.drop_written(&uuid, polls);
        }
    }

    /// 连接任务读一名玩家的存档：还没写完的从留着的内容解析进 `saves`，返回其余要从盘上读的。
    ///
    /// A connection task reads a player's saves: what is not written yet is parsed into `saves`
    /// from the kept contents. Returns the files to read from the disk.
    pub(crate) fn read_unwritten(
        &self,
        uuid: &str,
        saves: &mut PlayerSaves,
    ) -> impl Iterator<Item = PlayerFile> + use<> {
        // 编码和解析都在锁外面做。 / Encoding and parsing happen outside the lock.
        let mut unwritten: [Option<FileBytes>; PlayerFile::COUNT] = Default::default();
        if let Some(slots) = self.books().held.get(uuid) {
            for (slot, held) in slots.iter().enumerate() {
                let Some(held) = held else { continue };
                saves.seen[slot] = Some(held.seq);
                if held.written.is_none() {
                    unwritten[slot] = Some(held.bytes.clone());
                }
            }
        }
        let from_disk = PlayerFile::ALL.map(|file| {
            let read = unwritten[file.slot()]
                .as_ref()
                .is_some_and(|bytes| read_back(bytes, uuid, file, saves));
            (!read).then_some(file)
        });
        from_disk.into_iter().flatten()
    }

    /// 还没写完的存档。 / A save that is not written yet.
    pub(crate) fn unwritten_save(&self, uuid: &str) -> Option<Box<PlayerData>> {
        let bytes = {
            let books = self.books();
            let held = books.held.get(uuid)?[PlayerFile::Save.slot()].as_ref()?;
            held.written.is_none().then(|| held.bytes.clone())?
        };
        let mut saves = PlayerSaves::default();
        read_back(&bytes, uuid, PlayerFile::Save, &mut saves);
        saves.data
    }

    /// 世界线程放玩家进来：连接任务看过之后又写了的，`saves` 里那份换成新的。
    ///
    /// The world thread lets a player in: whatever was written since the connection task looked
    /// replaces what is in `saves`.
    pub(crate) fn refresh(&self, uuid: &str, saves: &mut PlayerSaves) {
        let mut books = self.books();
        let Some(slots) = books.held.get(uuid) else {
            return;
        };
        for file in PlayerFile::ALL {
            if let Some(held) = &slots[file.slot()]
                && saves.seen[file.slot()] != Some(held.seq)
            {
                read_back(&held.bytes, uuid, file, saves);
            }
        }
        // 进来以后再存的会换掉这几份，用不到它们了。没写完的留着，写失败还要靠它。
        // Later saves replace these, so the written ones are done with. The unwritten ones
        // stay in case their write fails.
        books.drop_written(uuid, u64::MAX);
    }

    /// 有没写成的文件的玩家。 / The players with a file not written yet.
    pub(crate) fn unwritten_players(&self) -> BTreeSet<String> {
        let books = self.books();
        books.unwritten().map(|(uuid, _, _)| uuid.clone()).collect()
    }

    /// 还没写成的，准备再写一次。 / What is not written yet, to be written again.
    pub(crate) fn to_rewrite(&self) -> Vec<Unwritten> {
        self.books()
            .unwritten()
            .map(|(uuid, file, held)| Unwritten {
                uuid: uuid.clone(),
                file,
                bytes: held.bytes.clone(),
                leaving: held.leaving,
            })
            .collect()
    }

    /// 还没写成的内容。 / The contents not written yet.
    #[cfg(test)]
    pub(crate) fn pending(&self, uuid: &str, file: PlayerFile) -> Option<FileBytes> {
        let books = self.books();
        let held = books.held.get(uuid)?[file.slot()].as_ref()?;
        held.written.is_none().then(|| held.bytes.clone())
    }
}

impl Books {
    /// 放掉这名玩家写完了、最晚 `until` 到期的几份。
    /// Let go of this player's written files that expire by `until`.
    fn drop_written(&mut self, uuid: &str, until: u64) {
        if let Some(slots) = self.held.get_mut(uuid) {
            for slot in slots {
                slot.take_if(|held| held.written.is_some_and(|expires| expires <= until));
            }
            self.drop_empty(uuid);
        }
    }

    fn drop_empty(&mut self, uuid: &str) {
        if self
            .held
            .get(uuid)
            .is_some_and(|slots| slots.iter().all(Option::is_none))
        {
            self.held.remove(uuid);
        }
    }

    /// 还没写成的。 / What is not written yet.
    fn unwritten(&self) -> impl Iterator<Item = (&String, PlayerFile, &Held)> {
        self.held.iter().flat_map(|(uuid, slots)| {
            PlayerFile::ALL.into_iter().filter_map(move |file| {
                let held = slots[file.slot()].as_ref()?;
                held.written.is_none().then_some((uuid, file, held))
            })
        })
    }
}

/// 从留着的内容读回一份，放进 `saves`。读不回来时记日志、返回假，`saves` 不动。
///
/// Read one file back from the kept contents into `saves`. When that fails it is logged, `saves`
/// is left alone and the result is false.
fn read_back(bytes: &FileBytes, uuid: &str, file: PlayerFile, saves: &mut PlayerSaves) -> bool {
    let read = |saves: &mut PlayerSaves| -> Result<(), String> {
        let bytes = bytes.get().map_err(|error| error.to_string())?;
        let text = || std::str::from_utf8(bytes).map_err(|error| error.to_string());
        match file {
            PlayerFile::Save => {
                let data = PlayerData::from_gzip(bytes).map_err(|error| error.to_string())?;
                saves.data = Some(Box::new(data));
            }
            PlayerFile::Text(PlayerTextFile::Stats) => {
                saves.stats = Some(StatsCounter::parse(text()?));
            }
            PlayerFile::Text(PlayerTextFile::Advancements) => {
                let file = ProgressFile::decode(text()?).map_err(|error| error.to_string())?;
                saves.advancements = Some(file);
            }
        }
        Ok(())
    };
    let result = read(saves);
    if let Err(error) = &result {
        warn!(%error, %uuid, ?file, "could not read back the player file kept in memory");
    }
    result.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "00000000-0000-0000-0000-000000000001";
    const STATS: PlayerFile = PlayerFile::Text(PlayerTextFile::Stats);

    fn save(level: i32) -> FileBytes {
        let data = PlayerData {
            xp_level: level,
            ..PlayerData::default()
        };
        FileBytes::encoded_later(move || data.to_gzip())
    }

    /// 连接任务的那一半：盘上的存档是等级 1。
    /// The connection task's half, with a level 1 save on disk.
    fn look(files: &PlayerFiles) -> PlayerSaves {
        let mut saves = PlayerSaves::default();
        let from_disk: Vec<_> = files.read_unwritten(UUID, &mut saves).collect();
        if from_disk.contains(&PlayerFile::Save) {
            saves.data = Some(Box::new(PlayerData {
                xp_level: 1,
                ..PlayerData::default()
            }));
        }
        saves
    }

    fn level(saves: &PlayerSaves) -> i32 {
        saves.data.as_ref().expect("还在").xp_level
    }

    fn let_in(files: &PlayerFiles, mut saves: PlayerSaves) -> i32 {
        files.refresh(UUID, &mut saves);
        level(&saves)
    }

    #[test]
    fn a_leave_handled_and_written_after_the_task_looked_still_wins() {
        let files = PlayerFiles::default();
        let saves = look(&files);
        files.hold(UUID, PlayerFile::Save, 1, save(5), true);
        files.written(UUID, PlayerFile::Save, 7);
        assert_eq!(files.unwritten_players().len(), 1, "别的写的回执不算");
        files.written(UUID, PlayerFile::Save, 1);
        assert!(files.unwritten_players().is_empty());
        assert_eq!(let_in(&files, saves), 5);
        assert!(files.books().held.is_empty(), "进来以后就不留了");
    }

    /// 没写完的由连接任务从内存解析，世界线程不用再解析一遍。
    /// The connection task parses what is not written yet; the world thread need not again.
    #[test]
    fn the_task_reads_unwritten_files_from_memory() {
        let files = PlayerFiles::default();
        files.hold(UUID, PlayerFile::Save, 1, save(5), true);
        files.hold(UUID, STATS, 1, "{}".to_owned().into(), true);
        for _ in 0..KEPT_POLLS * 2 {
            files.poll();
        }
        let mut saves = look(&files);
        assert_eq!(level(&saves), 5);
        assert!(saves.stats.is_some());
        saves.data.as_mut().unwrap().xp_level = 6;
        assert_eq!(let_in(&files, saves), 6, "世界线程没有再换");
        assert_eq!(files.to_rewrite().len(), 2, "写成之前一直留着");
    }

    /// 写完以后以盘上为准：服主可能刚换过存档。
    /// Once written the disk decides: the owner may have replaced the save.
    #[test]
    fn a_task_that_looks_after_the_write_goes_by_the_disk() {
        let files = PlayerFiles::default();
        files.hold(UUID, PlayerFile::Save, 1, save(5), true);
        files.written(UUID, PlayerFile::Save, 1);
        let saves = look(&files);
        assert_eq!(let_in(&files, saves), 1);
    }

    #[test]
    fn written_files_are_let_go_after_a_while_and_at_once_for_players_online() {
        let files = PlayerFiles::default();
        files.hold(UUID, PlayerFile::Save, 1, save(5), false);
        files.written(UUID, PlayerFile::Save, 1);
        assert!(files.books().held.is_empty(), "在线玩家的自动存盘写完就放");

        files.hold(UUID, PlayerFile::Save, 2, save(5), true);
        files.written(UUID, PlayerFile::Save, 2);
        for _ in 1..KEPT_POLLS {
            files.poll();
        }
        // 到期之前又离开了一次：新的一份从头算。
        // Left once more before it expired: the new copy has its full time.
        files.hold(UUID, PlayerFile::Save, 3, save(6), true);
        files.written(UUID, PlayerFile::Save, 3);
        files.poll();
        assert!(!files.books().held.is_empty());
        for _ in 1..KEPT_POLLS {
            files.poll();
        }
        let books = files.books();
        assert!(books.held.is_empty() && books.expiring.is_empty());
    }

    /// 读不回来（编码失败）时用盘上的，不当成新玩家。
    /// When the kept copy cannot be read back the disk's is used, not a new player's.
    #[test]
    fn a_copy_that_does_not_encode_leaves_the_disk_read_alone() {
        let files = PlayerFiles::default();
        let before = look(&files);
        let broken = FileBytes::encoded_later(|| Err::<Vec<u8>, _>("no"));
        files.hold(UUID, PlayerFile::Save, 1, broken, true);
        assert_eq!(level(&look(&files)), 1);
        assert_eq!(let_in(&files, before), 1);
    }
}
