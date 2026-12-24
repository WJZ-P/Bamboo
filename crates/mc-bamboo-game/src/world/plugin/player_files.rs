//! 替插件打开离线玩家的存档，主控的一半：读、交还给进服的人、写回去。另一半在
//! `plugin/player_files.rs`。
//!
//! 从读到写都排在写玩家文件的那条路上：读之前先看那本账里没写完的，写回去也从那里走，所以前后
//! 都接得上，不会读到旧的，也不会盖掉新的。
//!
//! Opening offline players' saves for plugins, the master's half of `plugin/player_files.rs`:
//! reading them, handing them back to people joining, writing them.
//!
//! All of it goes through the usual way of writing player files. A read looks at what is still
//! unwritten there first, and a write goes back through it, so nothing old is read and nothing new
//! is overwritten.
use super::*;
use crate::{
    plugin::player_files::Asked,
    save_session::{PlayerSaves, load_player_save},
};
use mc_bamboo_plugin::RetireReason;
use mc_bamboo_storage::player_data::PlayerData;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// 他在线、可是不在哪座岛上（换维度、看片尾、正在进服），最多等这么多刻。
/// Ticks to wait for someone online but on no island: between dimensions, in the credits, joining.
const WAITING: u32 = super::super::transits::TRANSIT_TIMEOUT as u32;

pub(super) struct Opening {
    asked: Asked,
    left: u32,
    pub(super) reading: Option<Receiver<Option<Box<PlayerData>>>>,
}

#[derive(Default)]
pub(super) struct Openings(pub(super) Vec<Opening>);

/// 一份打开得怎么样了。 / How an opening stands.
enum Step {
    Wait,
    Opened,
    /// 交给他的岛去回调了。 / Its callback is with their island.
    Lent,
    Failed(RetireReason),
}

impl World {
    /// 每刻一次：写回关了的，接着办没打开的。 / Once per tick: write what was closed and go on with
    /// what is being opened.
    pub(super) fn advance_player_files(&mut self) {
        let Some(session) = self.plugins.clone().filter(|s| s.files.used()) else {
            return;
        };
        let disabled = |plugin: usize| session.hooks.plugins()[plugin].disabled();
        self.write_player_files(&session, disabled);
        let mut openings = std::mem::take(&mut self.plugin_tickets.files.0);
        openings.extend(session.files.take_asked().into_iter().map(|asked| Opening {
            asked,
            left: WAITING,
            reading: None,
        }));
        for mut opening in openings {
            let Asked { file, receipt, .. } = opening.asked;
            if disabled(receipt.plugin()) {
                session.files.forget(file);
                continue;
            }
            let task = || receipt.schedule(Target::Global, 1);
            match self.advance_opening(&session, &mut opening) {
                Step::Wait => self.plugin_tickets.files.0.push(opening),
                Step::Lent => {}
                Step::Opened => {
                    self.with_global_plugin(|ctx| {
                        session.hooks.task(task(), file, false, ctx, None)
                    });
                }
                Step::Failed(reason) => {
                    session.files.forget(file);
                    self.retire_plugin_task(&session, task().because(reason));
                }
            }
        }
    }

    fn advance_opening(&mut self, session: &Session, opening: &mut Opening) -> Step {
        let Asked {
            file,
            person,
            receipt,
        } = opening.asked;
        let player = self.master.global.player_with_uuid(person);
        if player.is_some() || self.is_joining(person) {
            let home = player.and_then(|player| self.islands.island_of_player(player));
            let home = home.filter(|&home| self.islands.is_parked(home));
            if let Some(island) = home.and_then(|home| self.islands.get_mut(home)) {
                let (high, low) = person.as_u64_pair();
                let task = receipt.schedule(Target::Player(abi::Uuid { high, low }), 1);
                session.files.online(file);
                let local = island.region.plugins.as_mut().expect("停着的岛");
                local.due.push((task, file));
                return Step::Lent;
            }
            opening.left -= 1;
            return if opening.left == 0 {
                Step::Failed(RetireReason::TimedOut)
            } else {
                Step::Wait
            };
        }
        // 要的时候他在线，现在走了，而别人先打开了这一份。
        // They were online when asked and have left since, and someone else opened this save first.
        if session.files.is_open(person) {
            return Step::Failed(RetireReason::Refused);
        }
        let Some(reading) = &opening.reading else {
            return self.read_player_file(session, opening);
        };
        match reading.try_recv() {
            Err(TryRecvError::Empty) => Step::Wait,
            Ok(Some(data)) => {
                session.files.opened(file, data);
                Step::Opened
            }
            Ok(None) => Step::Failed(RetireReason::Gone),
            Err(TryRecvError::Disconnected) => Step::Failed(RetireReason::Refused),
        }
    }

    fn read_player_file(&mut self, session: &Session, opening: &mut Opening) -> Step {
        // 这个世界不存盘，谁也没有存档。 / This world is not saved, so nobody has a save.
        let Some(root) = self.master.world_dir.clone() else {
            return Step::Failed(RetireReason::Gone);
        };
        let files = Arc::clone(self.master.inbox.player_files());
        let world = mc_bamboo_data::world_data::carry();
        let person = opening.asked.person;
        let (send, reading) = channel();
        let read = move || {
            let _bound = world.bind();
            let _ = send.send(load_player_save(&root, person, &files));
        };
        // 排得太满就下一刻再试。 / Too much is queued: try again next tick.
        if session
            .hooks
            .submit_chunk_work(opening.asked.receipt.plugin(), read)
            .is_ok()
        {
            opening.reading = Some(reading);
        }
        Step::Wait
    }

    fn is_joining(&self, person: uuid::Uuid) -> bool {
        self.master.hybrid.is_joining(person)
    }

    /// 他要进服，正在给他选存档：有插件改过的就换成那一份，同时照常写盘，进到一半走了也不丢。
    /// They are joining and their save is being settled: one edited by a plugin takes its place, and
    /// is written as usual so that giving up halfway loses nothing.
    pub(in crate::world) fn hand_back_player_file(
        &mut self,
        person: uuid::Uuid,
        saves: &mut PlayerSaves,
    ) {
        let Some(session) = self.plugins.as_ref().filter(|s| s.files.used()) else {
            return;
        };
        // 他进来过，之前读的就旧了。 / They came in, so whatever was read before is old.
        for opening in &mut self.plugin_tickets.files.0 {
            if opening.asked.person == person {
                opening.reading = None;
            }
        }
        if let Some(mut data) = session.files.hand_back(person) {
            self.settle_unread(person, &mut data);
            self.master.host.replace_player_save(person, data, saves);
        }
    }

    /// 存档里原先读不出来的那几项，写回去之前补成进服时会用的。
    /// Fields that could not be read are filled in with what a join would use before writing.
    fn settle_unread(&self, person: uuid::Uuid, data: &mut PlayerData) {
        let view = self.master.global.view();
        let spawn = view.spawn;
        if data.unread.uuid {
            let bytes = person.as_u128().to_be_bytes();
            let int = |at: usize| i32::from_be_bytes(bytes[at * 4..][..4].try_into().unwrap());
            data.uuid = std::array::from_fn(int);
        }
        if data.unread.game_type {
            data.game_type = view.default_game_mode as i32;
        }
        crate::player_save::fill_unread_for_join(data, spawn);
        if data.unread.position {
            let pos = spawn.pos;
            data.position = [pos.x, pos.y, pos.z].map(f64::from);
        }
    }

    /// 写回关了的，和 `ended` 的插件没关的。 / Write closed saves, and those left open by plugins that
    /// `ended`.
    fn write_player_files(&mut self, session: &Session, ended: impl Fn(usize) -> bool) {
        for (person, mut data) in session.files.take_closed(ended) {
            self.settle_unread(person, &mut data);
            self.master
                .host
                .replace_player_save(person, data, &mut PlayerSaves::default());
        }
    }

    /// 关服，插件都停用以后：还开着的全写回去。 / Shutting down, with every plugin disabled: write
    /// whatever is still open.
    pub(in crate::world) fn write_all_player_files(&mut self) {
        if let Some(session) = self.plugins.clone() {
            self.write_player_files(&session, |_| true);
        }
    }

    /// 关服：没打开成的不打开了。 / Shutting down: give up on what is still being opened.
    pub(super) fn stop_player_files(&mut self, session: &Session) -> Vec<Scheduled> {
        let openings = std::mem::take(&mut self.plugin_tickets.files.0);
        let asked = openings.into_iter().map(|opening| opening.asked);
        let asked: Vec<_> = asked.chain(session.files.take_asked()).collect();
        let give_up = |asked: Asked| {
            session.files.forget(asked.file);
            asked.receipt.schedule(Target::Global, 1)
        };
        asked.into_iter().map(give_up).collect()
    }
}
