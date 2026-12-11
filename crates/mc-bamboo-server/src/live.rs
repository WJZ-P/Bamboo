//! 运行中可以改的连接层设置：官方管理服务器能改的那几项（人数上限、MOTD、是否接受转移、
//! 是否隐藏在线玩家、是否回应服务器列表、状态心跳间隔）。读取都是一次原子加载。
//!
//! Connection-layer settings that can change while running: the ones the vanilla management
//! server edits (player limit, MOTD, transfers, hiding online players, status replies and
//! the status heartbeat interval). Each read is one atomic load.

use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
};

use crate::ServerConfig;

/// 见模块说明。 / See the module docs.
pub(crate) struct LiveSettings {
    max_players: AtomicU32,
    accepts_transfers: AtomicBool,
    hide_online_players: AtomicBool,
    enable_status: AtomicBool,
    heartbeat_seconds: AtomicI32,
    motd: RwLock<Arc<str>>,
}

impl LiveSettings {
    pub(crate) fn new(config: &ServerConfig) -> Self {
        Self {
            max_players: AtomicU32::new(config.max_players),
            accepts_transfers: AtomicBool::new(config.accepts_transfers),
            hide_online_players: AtomicBool::new(config.hide_online_players),
            enable_status: AtomicBool::new(config.enable_status),
            heartbeat_seconds: AtomicI32::new(
                config
                    .management
                    .as_ref()
                    .map_or(0, |settings| settings.heartbeat_seconds),
            ),
            motd: RwLock::new(config.motd.as_str().into()),
        }
    }

    pub(crate) fn max_players(&self) -> u32 {
        self.max_players.load(Ordering::Relaxed)
    }

    pub(crate) fn set_max_players(&self, value: u32) {
        self.max_players.store(value, Ordering::Relaxed);
    }

    pub(crate) fn accepts_transfers(&self) -> bool {
        self.accepts_transfers.load(Ordering::Relaxed)
    }

    pub(crate) fn set_accepts_transfers(&self, value: bool) {
        self.accepts_transfers.store(value, Ordering::Relaxed);
    }

    pub(crate) fn hide_online_players(&self) -> bool {
        self.hide_online_players.load(Ordering::Relaxed)
    }

    pub(crate) fn set_hide_online_players(&self, value: bool) {
        self.hide_online_players.store(value, Ordering::Relaxed);
    }

    pub(crate) fn enable_status(&self) -> bool {
        self.enable_status.load(Ordering::Relaxed)
    }

    pub(crate) fn set_enable_status(&self, value: bool) {
        self.enable_status.store(value, Ordering::Relaxed);
    }

    pub(crate) fn heartbeat_seconds(&self) -> i32 {
        self.heartbeat_seconds.load(Ordering::Relaxed)
    }

    pub(crate) fn set_heartbeat_seconds(&self, value: i32) {
        self.heartbeat_seconds.store(value, Ordering::Relaxed);
    }

    pub(crate) fn motd(&self) -> Arc<str> {
        Arc::clone(&self.motd.read().expect("MOTD 的锁不应该中毒"))
    }

    pub(crate) fn set_motd(&self, value: &str) {
        *self.motd.write().expect("MOTD 的锁不应该中毒") = value.into();
    }
}
