//! 世界本身：时间、天气、难度、规则、出生点、边界，和对大家说话。
//! The world itself: time, weather, difficulty, rules, spawn, borders, and talking to everyone.

use std::sync::Arc;

use mc_bamboo_server::ServerHandle;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Context;
use crate::{
    backend::Backend,
    host::AppHandle,
    text::{Answer, not_yet},
};

/// 世界里的一个地方。 / A place in the world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub dim: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GameModeName {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DifficultyName {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Weather {
    Clear,
    Rain,
    Thunder,
}

/// 改世界的一项，马上生效。 / One change to the world, in effect at once.
#[derive(Debug, Clone, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[expect(dead_code, reason = "接口已定，还没接上")]
pub enum WorldChange {
    Time {
        to: TimeOfDay,
    },
    Weather {
        to: Weather,
    },
    Difficulty {
        to: DifficultyName,
    },
    DefaultMode {
        to: GameModeName,
    },
    Rule {
        id: String,
        /// 布尔或者整数。 / A boolean or an integer.
        value: Value,
    },
    Spawn {
        at: Place,
    },
    Border {
        dim: String,
        size: f64,
        center: [f64; 2],
        seconds: u32,
    },
    Autosave {
        on: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum TimeOfDay {
    Named(NamedTime),
    Ticks(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NamedTime {
    Day,
    Noon,
    Night,
    Midnight,
}

/// 话显示在哪。 / Where the words appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SayPlace {
    Chat,
    Title,
    Bar,
}

/// 跟着一次运行，世界变了就推 `bamboo://world`。服务端停下时由控制器取消。
/// Follow one run and push `bamboo://world` when the world changes. The controller cancels it
/// when the server stops.
pub async fn follow(_host: AppHandle, _backend: Arc<Backend>, _server: ServerHandle) {}

pub async fn info(_: Context<'_>) -> Answer<Value> {
    not_yet()
}

pub async fn change(_: Context<'_>, _change: WorldChange) -> Answer<Value> {
    not_yet()
}

pub async fn rules(_: Context<'_>) -> Answer<Value> {
    not_yet()
}

pub async fn say(
    _: Context<'_>,
    _text: String,
    _place: SayPlace,
    _to: Option<Vec<String>>,
) -> Answer<Value> {
    not_yet()
}

pub async fn save(_: Context<'_>) -> Answer<Value> {
    not_yet()
}
