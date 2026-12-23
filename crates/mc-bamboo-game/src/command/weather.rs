//! `/weather`：只写世界天气状态和回成功提示。
//!
//! 官方 `MinecraftServer.setWeatherParameters` 不发 `game_event`：客户端看到的开始/停止下雨
//! 和强度变化全部由下一 tick 的 `ServerLevel.advanceWeatherCycle` 按渐变强度广播。

use mc_bamboo_blocks::random::RandomSource;
use mc_bamboo_command::{NodeKind, ParsedCommand, Value};
use mc_bamboo_protocol::text::Component;

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail},
        note,
    },
    global::Global,
    inbound::PlayerId,
};

/// 官方 `ServerLevel` 的三个 `IntProvider`。没写 duration 时按它们取随机数。
const RAIN_DELAY: (i32, i32) = (12_000, 180_000);
const RAIN_DURATION: (i32, i32) = (12_000, 24_000);
const THUNDER_DURATION: (i32, i32) = (3_600, 15_600);

/// 天气。 / The weather.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 晴。 / Clear skies.
    Clear,
    /// 下雨（冷的地方下雪）。 / Rain, or snow where it is cold.
    Rain,
    /// 雷雨。 / A thunderstorm.
    Thunder,
}

impl Kind {
    /// 命令里的名字。 / Its name in commands.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Rain => "rain",
            Self::Thunder => "thunder",
        }
    }
}

/// 官方 `MinecraftServer.setWeatherParameters(clearTime, rainTime, raining, thundering)`。
pub(crate) fn weather(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let kind = parsed.nodes.iter().find_map(|&node| {
        let NodeKind::Literal(name) = &crate::command::commands().graph.node(node).kind else {
            return None;
        };
        match name.as_str() {
            "clear" => Some(Kind::Clear),
            "rain" => Some(Kind::Rain),
            "thunder" => Some(Kind::Thunder),
            _ => None,
        }
    });
    let Some(kind) = kind else {
        return Err(fail("command.failed"));
    };
    let requested = parsed
        .get("duration")
        .and_then(Value::as_time)
        .unwrap_or(-1);
    let before = crate::management::panel::weather_now(&global.state().weather.into(), true).0;
    set(global, region, id, kind, requested);
    let area = crate::admin::NotedArea::World;
    note::changed(
        global,
        region,
        id,
        area,
        "weather",
        before.name(),
        kind.name(),
    );
    Ok(())
}

/// 换天气。`requested` 是持续多少刻，-1 是照官方的范围随便抽一个。
/// Change the weather for `requested` ticks, or with -1 for a random time in the vanilla range.
pub(crate) fn set(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    kind: Kind,
    requested: i32,
) {
    // 默认时长只在主控抽一次，反馈和返回值只看请求。
    // Only the master samples the duration. Feedback and result use the request.
    if global.is_shadow() {
        respond(region, id, kind, requested);
        return;
    }
    let duration = if requested == -1 {
        let (min, max) = match kind {
            Kind::Clear => RAIN_DELAY,
            Kind::Rain => RAIN_DURATION,
            Kind::Thunder => THUNDER_DURATION,
        };
        // 多岛时取主控的天气随机源，单岛时取岛的 `Level.random`（同官方）。
        // The master's weather source with several islands, else the island's.
        let random = global.weather_random.as_ref().unwrap_or(&region.random);
        RandomSource::next_int_between_inclusive(random.source(), min, max)
    } else {
        requested
    };
    let mut state = global.state().weather;
    match kind {
        Kind::Clear => {
            state.clear_time = duration;
            state.rain_time = 0;
            state.thunder_time = 0;
            state.raining = false;
            state.thundering = false;
        }
        Kind::Rain => {
            state.clear_time = 0;
            state.rain_time = duration;
            state.thunder_time = duration;
            state.raining = true;
            state.thundering = false;
        }
        Kind::Thunder => {
            state.clear_time = 0;
            state.rain_time = duration;
            state.thunder_time = duration;
            state.raining = true;
            state.thundering = true;
        }
    }
    let previous = global.state().weather;
    global.state_mut().weather = state;
    crate::plugin::world_events::weather(global, previous);
    // 官方命令本身不广播，但方块逻辑这一刻就要看到新的强度吗？不：强度由循环渐变，
    // 这里只需把还没变的快照保持一致。
    global.publish(region);
    respond(region, id, kind, requested);
}

fn respond(region: &mut CommandWorld<'_>, id: PlayerId, kind: Kind, requested: i32) {
    let key = match kind {
        Kind::Clear => "commands.weather.set.clear",
        Kind::Rain => "commands.weather.set.rain",
        Kind::Thunder => "commands.weather.set.thunder",
    };
    feedback::success(region, id, Component::translate(key, []), true);
    // 官方 `setClear` / `setRain` / `setThunder` 返回写下的时长参数；没写时长时是 -1，
    // 不是随机抽到的时长。
    // Official `setClear` / `setRain` / `setThunder` return the duration argument; -1
    // when none was given, not the randomly drawn duration.
    feedback::set_result(requested);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use mc_bamboo_protocol::{
        codec::Reader,
        frame::{MAX_FRAME_LEN, find_frame},
        packet::play::{ClientInformation, GameMode},
    };
    use uuid::Uuid;

    use crate::{
        command::{self, commands},
        global::Global,
        inbound::{PlayerId, PlayerSink},
        outgoing::Outgoing,
        player::Player,
        region::Region,
    };

    #[derive(Default, Clone)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl PlayerSink for Sink {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.0.lock().unwrap().extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    fn world() -> (Global, Region, PlayerId, Sink) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let sink = Sink::default();
        let mut player = Player::new(
            id,
            Uuid::from_u128(1),
            "Kitten".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            mc_bamboo_core::Vec3::new(8.5, -59.0, 8.5),
        );
        player.permission_level = 2;
        player.is_op = true;
        region.links.add(id, Box::new(sink.clone()));
        region.insert_player(player);
        (Global::default(), region, id, sink)
    }

    fn events(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let bounds = find_frame(rest, MAX_FRAME_LEN).unwrap().unwrap();
            let end = bounds.header_len + bounds.payload_len;
            let mut reader = Reader::new(&rest[bounds.header_len..end]);
            let _id = reader.varint().unwrap();
            if let Ok(event) = reader.u8() {
                out.push(event);
            }
            rest = &rest[end..];
        }
        out
    }

    #[test]
    fn rain_then_clear_only_changes_the_state() {
        let (mut global, mut region, id, sink) = world();
        command::on_command(&mut global, &mut region, id, "weather rain 100", None);
        assert!(global.state().weather.raining);
        assert_eq!(global.state().weather.rain_time, 100);
        region.links.flush();
        // 官方命令不发 game_event；0 是别的命令成功消息里可能碰巧出现的字节，这里只确认
        // 没有 START_RAINING / RAIN_LEVEL_CHANGE / THUNDER_LEVEL_CHANGE。
        let sent = events(&sink.0.lock().unwrap());
        assert!(!sent.contains(&mc_bamboo_protocol::packet::play::GameEvent::START_RAINING));
        assert!(!sent.contains(&mc_bamboo_protocol::packet::play::GameEvent::RAIN_LEVEL_CHANGE));
        sink.0.lock().unwrap().clear();
        command::on_command(&mut global, &mut region, id, "weather clear 50", None);
        assert!(!global.state().weather.raining);
        assert_eq!(global.state().weather.clear_time, 50);
        region.links.flush();
        let sent = events(&sink.0.lock().unwrap());
        assert!(!sent.contains(&mc_bamboo_protocol::packet::play::GameEvent::STOP_RAINING));
    }

    #[test]
    fn thunder_and_tree_shapes() {
        let (mut global, mut region, id, _sink) = world();
        command::on_command(&mut global, &mut region, id, "weather thunder", None);
        assert!(global.state().weather.thundering);
        assert!(commands().graph.parse("weather rain 1", 2).is_ok());
        assert!(commands().graph.parse("weather rain 0", 2).is_err());
        assert!(commands().graph.parse("weather clear", 0).is_err());
    }
}
