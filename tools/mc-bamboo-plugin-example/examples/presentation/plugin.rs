//! 侧栏击杀数、倒计时和列表页眉。 / Sidebar kills, countdown, and tab header.

use bamboo_plugin::{
    Api, BossBarEdit, Event, EventData, Plugin, Registrar, ScoreboardEdit, Status, abi,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

const COUNTDOWN_TICKS: i64 = 100;
const SECOND: u32 = 20;

#[derive(Default)]
struct Players {
    online: BTreeSet<abi::Handle>,
    deadlines: BTreeMap<abi::Handle, i64>,
}

struct Presentation {
    api: Api,
    players: Mutex<Players>,
}

impl Plugin for Presentation {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 0)?;
        registrar.event(abi::PLAYER_QUIT, abi::NORMAL, false, 0)?;
        registrar.command("countdown", 0, 0)?;
        Ok(Self {
            api: registrar.api(),
            players: Mutex::default(),
        })
    }

    fn on_enable(&self) -> Status {
        let setup = || {
            self.api.edit_scoreboard(ScoreboardEdit::AddObjective(
                "kills",
                "totalKillCount",
                Some(r#""Kills""#),
            ))?;
            self.api
                .edit_scoreboard(ScoreboardEdit::Display(1, Some("kills")))
        };
        setup().err().unwrap_or(Status::OK)
    }

    fn on_disable(&self) -> Status {
        self.api
            .edit_scoreboard(ScoreboardEdit::RemoveObjective("kills"))
            .err()
            .unwrap_or(Status::OK)
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let id = event.player;
        let mut players = self.players.lock().map_err(|_| Status::INVALID)?;
        match event.data {
            EventData::Join => {
                players.online.insert(id);
            }
            EventData::Quit => {
                players.online.remove(&id);
                if players.deadlines.remove(&id).is_some() {
                    self.api
                        .edit_boss_bar(&format!("timer.{id}"), BossBarEdit::Remove)?;
                }
            }
            _ => return Ok(()),
        }
        let header = format!(r#""Online players · {}""#, players.online.len());
        for &online in &players.online {
            self.api
                .set_tab_header_footer(online, Some(&header), None)?;
        }
        Ok(())
    }

    fn on_command(&self, player: abi::Handle, _: &str, _: u64) -> Result<(), Status> {
        if player == 0 {
            return Ok(());
        }
        let uuid = self.api.player(player)?.uuid;
        let deadline = self.api.game_tick()?.saturating_add(COUNTDOWN_TICKS);
        let id = format!("timer.{player}");
        self.api
            .edit_boss_bar(&id, BossBarEdit::Create(r#""Countdown""#))?;
        self.api.edit_boss_bar(&id, BossBarEdit::Progress(1.0))?;
        self.api
            .edit_boss_bar(&id, BossBarEdit::Viewer(player, true))?;
        let mut players = self.players.lock().map_err(|_| Status::INVALID)?;
        if players.deadlines.insert(player, deadline) == Some(deadline) {
            return Ok(());
        }
        self.api
            .run_on_player(uuid, SECOND, u64::from_ne_bytes(deadline.to_ne_bytes()))
    }

    fn on_task(&self, player: abi::Handle, user: u64) -> Result<(), Status> {
        let deadline = i64::from_ne_bytes(user.to_ne_bytes());
        let mut players = self.players.lock().map_err(|_| Status::INVALID)?;
        if players.deadlines.get(&player) != Some(&deadline) {
            return Ok(());
        }
        let id = format!("timer.{player}");
        let remaining = deadline.saturating_sub(self.api.game_tick()?);
        if remaining <= 0 {
            players.deadlines.remove(&player);
            return self.api.edit_boss_bar(&id, BossBarEdit::Remove);
        }
        let progress = (remaining as f32 / COUNTDOWN_TICKS as f32).min(1.0);
        self.api
            .edit_boss_bar(&id, BossBarEdit::Progress(progress))?;
        self.api
            .run_on_player(self.api.player(player)?.uuid, SECOND, user)
    }
}

bamboo_plugin::export_plugin!(Presentation);
