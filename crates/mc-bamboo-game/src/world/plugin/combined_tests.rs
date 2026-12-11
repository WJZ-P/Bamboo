use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use super::{super::tests::Harness, *};
use bamboo_plugin::{
    Api, BossBarEdit, Event, EventData, Plugin, Registrar, ScoreboardEdit, Status, abi,
};
use mc_bamboo_data::packets::play::clientbound::{CUSTOM_PAYLOAD, SET_SCORE};
use mc_bamboo_protocol::codec::Reader;

const CHANNEL: &str = "mixed:sum";
const RESULT: u64 = 1 << 63;

type Job<T> = Mutex<BTreeMap<u64, (abi::Uuid, String, T)>>;

/// 同一插件串起 1.1 两段的入口：通道入站、异步求和、回玩家岛写计分板并回包。
struct Mixed {
    api: Api,
    next: AtomicU64,
    jobs: Job<Vec<u8>>,
    sums: Job<i32>,
}

impl Plugin for Mixed {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.channel(CHANNEL)?;
        registrar.permission_node("mixed.sum", 0)?;
        registrar.event(abi::PLUGIN_MESSAGE, 0, false, 0)?;
        Ok(Self {
            api: registrar.api(),
            next: AtomicU64::new(0),
            jobs: Mutex::default(),
            sums: Mutex::default(),
        })
    }

    fn on_enable(&self) -> Status {
        let add = self
            .api
            .edit_scoreboard(ScoreboardEdit::AddObjective("sum", "dummy", None))
            .and_then(|()| {
                self.api
                    .edit_scoreboard(ScoreboardEdit::Display(1, Some("sum")))
            });
        add.err().unwrap_or(Status::OK)
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::PluginMessage(CHANNEL, data) = event.data else {
            return Ok(());
        };
        if !self.api.has_permission(event.player, "mixed.sum")? {
            return Err(Status::REFUSED);
        }
        let info = self.api.player(event.player)?;
        let name = self.api.player_name(event.player)?;
        let job = self.next.fetch_add(1, Ordering::Relaxed);
        self.jobs
            .lock()
            .unwrap()
            .insert(job, (info.uuid, name, data.to_vec()));
        self.api.run_async(job)
    }

    fn on_task(&self, player: abi::Handle, cookie: u64) -> Result<(), Status> {
        if player == 0 {
            // 异步线程没有世界，计分板、Boss 栏、Tab、聊天和权限入口都拒绝。
            let detached = [
                self.api
                    .edit_scoreboard(ScoreboardEdit::SetScore("sum", "Bob", 0)),
                self.api.score("sum", "Bob").map(drop),
                self.api.has_permission(1, "mixed.sum").map(drop),
                self.api
                    .edit_boss_bar("sum", BossBarEdit::Create(r#""Sum""#)),
                self.api.boss_bar("sum").map(drop),
                self.api.set_tab_header_footer(1, Some(r#""Sum""#), None),
                self.api.set_tab_display_name(1, None),
                self.api.replace_chat("sum"),
            ];
            if detached.iter().any(|r| *r != Err(Status::NO_CONTEXT)) {
                return Err(Status::INVALID);
            }
            let (uuid, name, data) = self
                .jobs
                .lock()
                .unwrap()
                .remove(&cookie)
                .ok_or(Status::NOT_FOUND)?;
            let sum = data.iter().map(|&b| i32::from(b)).sum();
            self.sums
                .lock()
                .unwrap()
                .insert(cookie | RESULT, (uuid, name, sum));
            return self.api.run_on_player(uuid, 1, cookie | RESULT);
        }
        let (uuid, name, sum) = self
            .sums
            .lock()
            .unwrap()
            .remove(&cookie)
            .ok_or(Status::NOT_FOUND)?;
        let current = self.api.player(player)?.uuid;
        if (current.high, current.low) != (uuid.high, uuid.low) {
            return Err(Status::INVALID);
        }
        // 回调内读到的是本岛快照，写入要到下一刻才落地。
        let before = match self.api.score("sum", &name) {
            Ok(value) => Some(value),
            Err(Status::NOT_FOUND) => None,
            Err(status) => return Err(status),
        };
        self.api
            .edit_scoreboard(ScoreboardEdit::SetScore("sum", &name, sum))?;
        if self.api.score("sum", &name).ok() != before {
            return Err(Status::INVALID);
        }
        let before = before.map_or_else(|| "none".to_owned(), |value| value.to_string());
        let report = format!("{sum}:{before}");
        self.api.send_payload(player, CHANNEL, report.as_bytes())
    }
}

mod lockstep {
    use super::Mixed;
    bamboo_plugin::export_plugin!(Mixed, static_when = test);
}
mod mixed {
    use super::Mixed;
    bamboo_plugin::export_plugin!(Mixed, static_when = test);
}

fn read_score(body: &[u8]) -> (String, String, i32) {
    let mut r = Reader::new(body);
    let owner = r.string(32767).unwrap().to_owned();
    let objective = r.string(32767).unwrap().to_owned();
    (owner, objective, r.varint().unwrap())
}

fn read_payload(body: &[u8]) -> (String, Vec<u8>) {
    let mut r = Reader::new(body);
    (r.string(32767).unwrap().to_owned(), r.rest().to_vec())
}

fn run(threads: usize, descriptor: *const abi::PluginDescriptor) {
    let mut h = Harness::new_islands(2, threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let dir = super::super::datapack_tests::WorldDir::new("mixed-plugin");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe { loader.register("mixed", dir.root(), descriptor).unwrap() };
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let alice = h.join_and_settle("Alice");
    let bob = h.join_and_settle("Bob");
    h.move_to(&bob, 640.5, 8.5);
    h.receive_all_chunks(&bob);
    for _ in 0..4 {
        h.tick();
    }
    assert_ne!(
        h.world.islands.island_of_player(alice.id),
        h.world.islands.island_of_player(bob.id)
    );
    assert!(h.world.master.global.scoreboard().objective_exists("sum"));
    for (data, sum, before) in [
        (vec![1u8, 2, 250], 253, "none"),
        (vec![7u8, 255, 0, 3], 265, "253"),
    ] {
        alice.take_frames();
        bob.take_frames();
        h.request(
            &bob,
            PlayRequest::CustomPayload {
                channel: CHANNEL.into(),
                data,
            },
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let (mut seen_by_alice, mut seen_by_bob, mut report) = (false, false, None);
        while !(seen_by_alice && seen_by_bob && report.is_some()) {
            assert!(
                Instant::now() < deadline,
                "threads {threads}: alice {seen_by_alice} bob {seen_by_bob} report {report:?}"
            );
            h.tick();
            let score = ("Bob".to_owned(), "sum".to_owned(), sum);
            seen_by_alice |= alice
                .take_frames()
                .iter()
                .any(|f| f.id == SET_SCORE && read_score(&f.body) == score);
            for f in bob.take_frames() {
                seen_by_bob |= f.id == SET_SCORE && read_score(&f.body) == score;
                if f.id == CUSTOM_PAYLOAD {
                    let (channel, body) = read_payload(&f.body);
                    assert_eq!(channel, CHANNEL);
                    report = Some(String::from_utf8(body).unwrap());
                }
            }
            std::thread::yield_now();
        }
        assert_eq!(report.unwrap(), format!("{sum}:{before}"));
        assert_eq!(
            h.world.master.global.scoreboard().score_value("Bob", "sum"),
            Some(sum)
        );
    }
    let session = h.world.plugins.as_ref().unwrap();
    assert!(session.hooks.plugins().iter().all(|p| !p.disabled()));
    h.shut_down();
}

#[test]
fn async_results_return_to_the_player_island_and_update_the_scoreboard() {
    run(0, lockstep::bamboo_plugin_v1());
    run(2, mixed::bamboo_plugin_v1());
}
