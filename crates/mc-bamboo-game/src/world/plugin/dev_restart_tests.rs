//! 开发重启：只认控制台；插件逆序停用时存状态；玩家转服或附提示踢出。
//! Dev restart: console only; plugins save state while disabled in reverse; players are
//! transferred or kicked with a hint.
use super::super::tests::{Client, Harness, body_of};
use super::*;
use crate::dev_restart::{DevRestartLink, KICK_HINT};
use bamboo_plugin::{Plugin, Registrar, Status};
use mc_bamboo_data::packets::play::clientbound::{DISCONNECT, TRANSFER};
use mc_bamboo_protocol::{
    packet::play::{Disconnect, Transfer},
    text::Component,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static DISABLED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static RESTORED: AtomicU64 = AtomicU64::new(0);
static SERIAL: Mutex<()> = Mutex::new(());

const NAMES: [&str; 2] = ["first", "second"];

struct Counter<const N: usize>(AtomicU64);

impl<const N: usize> Plugin for Counter<N> {
    fn on_load(_: &Registrar) -> Result<Self, Status> {
        Ok(Self(AtomicU64::new(41)))
    }
    fn on_enable(&self) -> Status {
        self.0.fetch_add(1, Ordering::Relaxed);
        Status::OK
    }
    fn on_disable(&self) -> Status {
        DISABLED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(NAMES[N]);
        Status::OK
    }
    fn save_dev_state(&self) -> Vec<u8> {
        self.0.load(Ordering::Relaxed).to_le_bytes().to_vec()
    }
    fn restore_dev_state(&mut self, state: &[u8]) {
        if let Ok(bytes) = state.try_into() {
            let value = u64::from_le_bytes(bytes);
            RESTORED.store(value, Ordering::Relaxed);
            self.0 = AtomicU64::new(value);
        }
    }
}

mod first {
    bamboo_plugin::export_plugin!(super::Counter<0>, static_when = test);
}
mod second {
    bamboo_plugin::export_plugin!(super::Counter<1>, static_when = test);
}

struct Plugins(PathBuf);

impl Plugins {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("bamboo-dev-restart-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for id in ["first", "second"] {
            std::fs::create_dir_all(root.join(id)).unwrap();
        }
        Self(root)
    }

    fn state(&self, file: &str) -> PathBuf {
        self.0.join(mc_bamboo_plugin::DEV_STATE_DIR).join(file)
    }
}

impl Drop for Plugins {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn table(plugins: &Path) -> mc_bamboo_plugin::HookTable {
    let mut loader = mc_bamboo_plugin::Loader::default();
    loader.set_directory(plugins);
    unsafe {
        loader
            .register("first", &plugins.join("first"), first::bamboo_plugin_v1())
            .unwrap();
        loader
            .register(
                "second",
                &plugins.join("second"),
                second::bamboo_plugin_v1(),
            )
            .unwrap();
    }
    loader.freeze().unwrap()
}

fn setup(plugins: &Plugins, link: Option<DevRestartLink>) -> (Harness, Client) {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    h.world.install_plugins(table(&plugins.0), true);
    h.world.master.dev_restart = link;
    let client = h.join_and_settle("Dev");
    let player = h
        .player_region(&client)
        .players
        .get_mut(&client.id)
        .unwrap();
    player.permission_level = 4;
    player.is_op = true;
    client.take_frames();
    DISABLED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    (h, client)
}

fn stops(h: &mut Harness) -> bool {
    (0..20).any(|_| h.world.tick().is_break())
}

fn console(h: &Harness, line: &str) {
    h.inbox_sender()
        .send(Inbound::ConsoleCommand(line.to_owned()))
        .unwrap();
}

#[test]
fn console_dev_restart_saves_state_in_reverse_and_transfers_players() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let plugins = Plugins::new("transfer");
    let link = DevRestartLink::new(Some(("127.0.0.1".into(), 25565)), || {});
    let (mut h, client) = setup(&plugins, Some(link.clone()));

    console(&h, "/plugins dev-restart");
    assert!(stops(&mut h));
    assert!(link.requested());
    assert_eq!(
        *DISABLED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        ["second", "first"]
    );
    for id in ["first", "second"] {
        assert_eq!(
            std::fs::read(plugins.state(&format!("{id}.bin"))).unwrap(),
            42u64.to_le_bytes()
        );
    }
    let frames = client.take_frames();
    let last = frames.last().unwrap();
    assert_eq!(last.id, TRANSFER);
    assert_eq!(
        last.body,
        body_of(crate::links::encode_frames(&Transfer {
            host: "127.0.0.1",
            port: 25565,
        }))
    );
    assert!(client.is_closed());

    // 新的装载交回状态。 / The next load hands the state back.
    RESTORED.store(0, Ordering::Relaxed);
    let reloaded = table(&plugins.0);
    assert_eq!(RESTORED.load(Ordering::Relaxed), 42);
    reloaded.enable();
    reloaded.disable();
}

#[test]
fn without_a_transfer_target_players_are_kicked_with_a_hint() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let plugins = Plugins::new("kick");
    let link = DevRestartLink::new(None, || {});
    let (mut h, client) = setup(&plugins, Some(link.clone()));

    console(&h, "plugins dev-restart");
    assert!(stops(&mut h));
    assert!(link.requested());
    let frames = client.take_frames();
    let last = frames.last().unwrap();
    assert_eq!(last.id, DISCONNECT);
    let reason = Component::text(KICK_HINT);
    assert_eq!(
        last.body,
        body_of(crate::links::encode_frames(&Disconnect { reason: &reason }))
    );
    assert!(client.is_closed());
}

#[test]
fn players_rcon_and_unlinked_worlds_cannot_start_a_dev_restart() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let plugins = Plugins::new("refused");
    let link = DevRestartLink::new(Some(("127.0.0.1".into(), 25565)), || {});
    let (mut h, client) = setup(&plugins, Some(link.clone()));

    // 有 4 级权限的玩家也不行。 / Not even a level-4 player.
    h.request(
        &client,
        PlayRequest::unsigned_command("plugins dev-restart"),
    );
    assert!(!stops(&mut h), "a player command started a dev restart");
    assert!(!link.requested());
    h.inbox_sender()
        .send(Inbound::RconCommand(
            "plugins dev-restart".to_owned(),
            Box::new(|_| {}),
        ))
        .unwrap();
    assert!(!stops(&mut h), "an RCON command started a dev restart");
    assert!(!link.requested());
    assert!(
        DISABLED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
    assert!(!client.is_closed());
    assert!(!plugins.state("").exists());

    // 服务端没给连线时，这一行只是一条普通（不存在的）命令。
    // Without a link from the server the line is an ordinary (unknown) command.
    h.world.master.dev_restart = None;
    console(&h, "plugins dev-restart");
    assert!(!stops(&mut h));
    assert!(!client.is_closed());
    h.inbox_sender().send(Inbound::Shutdown).unwrap();
    assert!(stops(&mut h));
    assert!(!plugins.state("").exists());
}
