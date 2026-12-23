//! 世界和里面的假玩家，整个交给世界线程推进。
//! The world and its fake players, handed as a whole to the thread that advances it.

use crate::{
    Output, Text,
    engine::Progress,
    output,
    received::{self, Body, Received},
    screen::Screen,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::packets::play::serverbound;
use mc_bamboo_game::plugin_test::{Joining, PluginHarness, TestClient};
use mc_bamboo_plugin::{HookTable, Lease, LoginCheck, abi};
use mc_bamboo_protocol::packet::play::PlayRequest;
use std::{
    collections::VecDeque,
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

/// 一名玩家没取走的包最多留这么多字节，再多就扔最早的。
/// Undrained packets of one player are kept up to this many bytes; the oldest go first.
const KEPT_BYTES: usize = 64 << 20;

pub(crate) struct Connected {
    pub(crate) name: String,
    /// 离开以后为空。编号不回收，旧把手不会指到重进的人身上。
    /// `None` after leaving. Indices are not reused, so a stale handle never addresses a rejoin.
    pub(crate) client: Option<TestClient>,
    pub(crate) output: Vec<Output>,
    pub(crate) received: VecDeque<(usize, Received)>,
    received_bytes: usize,
    /// 聊天栏里出现过的每一行。 / Every line that appeared in the chat box.
    pub(crate) lines: Vec<String>,
    /// 前面这么多行已经取走。 / How many of them were taken already.
    pub(crate) read: usize,
    pub(crate) screen: Screen,
    pub(crate) sequence: i32,
    /// 按着的键。 / Keys held down.
    pub(crate) keys: u8,
    pub(crate) sprinting: bool,
    /// 多少刻没报过位置了，和那时踩没踩着地。
    /// Ticks since the last reported position, and whether it was on the ground.
    pub(crate) still: u32,
    pub(crate) on_ground: bool,
    /// 这一刻刚转的视角，服务端还没处理。 / View set this tick, not yet processed.
    pub(crate) look: Option<(f32, f32)>,
}

pub(crate) struct Core {
    pub(crate) harness: PluginHarness,
    /// 站着不动时也报位置，见 [`Core::remind`]。旧写法的世界不报，它们的测试数过包。
    /// Report positions while standing still, see [`Core::remind`]. Older worlds do not, since
    /// their tests count packets.
    reminds: bool,
    pub(crate) players: Vec<Connected>,
}

impl Core {
    pub(crate) fn new(harness: PluginHarness, reminds: bool) -> Self {
        Self {
            harness,
            reminds,
            players: Vec::new(),
        }
    }

    /// 官方客户端站着不动也每 20 刻报一次位置。没有它，落在还没加载好的地方的玩家会一直被当成浮在
    /// 空中，80 刻后被踢。
    /// A vanilla client reports its position every 20 ticks even when still. Without that a player
    /// who arrived before the ground was loaded counts as floating and is kicked after 80 ticks.
    fn remind(&mut self) {
        const INTERVAL: u32 = 20;
        for player in &mut self.players {
            player.still += 1;
            let Some(client) = player.client.as_ref().filter(|_| player.still > INTERVAL) else {
                continue;
            };
            player.still = 0;
            if let Some(position) = self.harness.position(client)
                && self.harness.is_dead(client) == Some(false)
            {
                self.harness.request(
                    client,
                    PlayRequest::MovePlayer {
                        position: Some(position),
                        rotation: None,
                        on_ground: player.on_ground,
                        horizontal_collision: false,
                    },
                );
            }
        }
    }

    pub(crate) fn tick(&mut self) {
        if self.reminds {
            self.remind();
        }
        let clients = self
            .players
            .iter()
            .filter_map(|player| player.client.as_ref());
        for client in clients {
            self.harness
                .request(client, PlayRequest::Other(serverbound::CLIENT_TICK_END));
        }
        self.harness.tick();
        for player in &mut self.players {
            player.look = None;
        }
        self.collect();
    }

    /// 收下每名玩家的包，确认区块批次和传送。
    /// Take in every player's packets and acknowledge chunk batches and teleports.
    pub(crate) fn collect(&mut self) {
        let Self {
            harness, players, ..
        } = self;
        for player in players {
            let Some(client) = player.client.as_ref() else {
                continue;
            };
            let frames: Vec<_> = harness.drain(client).collect();
            if !frames.is_empty() {
                harness.with_data(|| player.receive(frames));
            }
        }
    }

    /// 走完进服：等他站稳、传送确认过。 / Finish a join: standing, with the teleport confirmed.
    pub(crate) fn join(
        &mut self,
        progress: &Progress,
        joining: Joining,
        vulnerable: bool,
    ) -> Result<usize, String> {
        let name = joining.name.clone();
        let client = self.harness.enter(joining);
        self.admit(progress, name, client, |_, _| Ok(()))?;
        let index = self.players.len() - 1;
        if vulnerable && let Some(client) = &self.players[index].client {
            self.harness.make_vulnerable(client);
        }
        Ok(index)
    }

    /// 推进到 `client` 进了某个岛。 / Tick until `client` is on an island.
    pub(crate) fn admit(
        &mut self,
        progress: &Progress,
        name: String,
        client: TestClient,
        accept: impl FnOnce(&Self, u32) -> Result<(), String>,
    ) -> Result<(), String> {
        self.players.push(Connected {
            name: name.clone(),
            client: Some(client),
            output: Vec::new(),
            received: VecDeque::new(),
            received_bytes: 0,
            lines: Vec::new(),
            read: 0,
            screen: Screen::default(),
            sequence: 0,
            keys: 0,
            sprinting: false,
            still: 0,
            on_ground: true,
            look: None,
        });
        let index = self.players.len() - 1;
        let deadline = Instant::now() + Duration::from_secs(30);
        for ticks in 1.. {
            self.tick();
            progress.step();
            let player = &self.players[index];
            let client = player.client.as_ref().expect("just joined");
            if client.is_closed() {
                let reason = player.gone();
                self.players.pop();
                return Err(reason);
            }
            // 从存档里读回来的地方要等区块到了才算进来，不然脚下的方块还读不到。
            // A place read back from the save counts once its chunk is there; before that the
            // blocks underfoot cannot be read.
            let standing = || {
                let (dim, at) = (
                    self.harness.dimension(client)?,
                    self.harness.position(client)?,
                );
                self.harness.block_in(dim, BlockPos::containing(at))
            };
            if let Some(island) = self.harness.island(client)
                && (!self.reminds || standing().is_some())
            {
                let accepted = accept(self, island);
                if accepted.is_err() {
                    self.discard(progress);
                    return accepted;
                }
                self.tick();
                progress.step();
                return Ok(());
            }
            if ticks >= 128 {
                // 从磁盘读区块要真的时间，刻推得再快也没用。
                // Reading chunks from disk takes real time, which fast ticks do not shorten.
                if Instant::now() >= deadline {
                    self.discard(progress);
                    return Err(format!("{name} did not join after {ticks} ticks"));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        unreachable!("the loop only ends by returning")
    }

    fn discard(&mut self, progress: &Progress) {
        if let Some(client) = self.players.pop().and_then(|player| player.client) {
            self.harness.leave(&client);
            self.tick();
            progress.step();
        }
    }

    /// 这名玩家现在能不能登录，先后和正式服务端一样：`PreLogin`、官方的检查、`LoginVerdict`。
    /// 返回真是官方要拒绝、插件放行了。
    /// Whether this player may log in now, in the server's order: `PreLogin`, the vanilla checks,
    /// `LoginVerdict`. True when a plugin lets in someone vanilla refuses.
    pub(crate) fn login(
        &mut self,
        progress: &Progress,
        hooks: Option<&HookTable>,
        joining: &Joining,
    ) -> Result<bool, String> {
        let hooks = |kind| hooks.filter(|hooks| hooks.listens(kind)).cloned();
        let (high, low) = joining.uuid.as_u64_pair();
        let uuid = abi::Uuid { high, low };
        let answer = |check| match check {
            LoginCheck::Allow => Ok(()),
            LoginCheck::Deny(reason) => Err(plain(&reason)),
            LoginCheck::Unfinished { plugin, status } => Err(format!(
                "the login check of `{plugin}` returned {status} instead of an answer"
            )),
        };
        if let Some(hooks) = hooks(abi::PRE_LOGIN) {
            let (name, address) = (joining.name.clone(), joining.address.clone());
            answer(self.aside(progress, move || {
                hooks.pre_login(uuid, &name, &address, &Lease::default())
            }))?;
        }
        let refusal = self.harness.refusal(joining.uuid, &joining.address);
        let text = |reason: &mc_bamboo_nbt::Tag| {
            let mut text = String::new();
            mc_bamboo_protocol::text::append_string(reason, &mut text);
            text
        };
        let Some(hooks) = hooks(abi::LOGIN_VERDICT) else {
            return match refusal {
                None => Ok(false),
                Some((_, reason)) => {
                    let said = text(&reason);
                    reason.release();
                    Err(said)
                }
            };
        };
        let refused = refusal.is_some();
        let (verdict, reason, said) = match refusal {
            None => (abi::VERDICT_ALLOWED, None, None),
            Some((verdict, reason)) => {
                let said = text(&reason);
                let json = mc_bamboo_nbt::json::tag_to_json(&reason).to_string();
                reason.release();
                (verdict, Some(json), Some(said))
            }
        };
        let (name, address) = (joining.name.clone(), joining.address.clone());
        let kept = reason.clone();
        let check = self.aside(progress, move || {
            hooks.login_verdict(uuid, &name, &address, verdict, reason, &Lease::default())
        });
        match (check, said) {
            // 原版拒绝的照原版的说，除非插件换了原因。
            // Vanilla's words for whom vanilla refused, unless a plugin wrote its own.
            (LoginCheck::Deny(reason), Some(said)) if Some(&reason) == kept.as_ref() => Err(said),
            (LoginCheck::Unfinished { .. }, Some(said)) => Err(said),
            (check, _) => answer(check).map(|()| refused),
        }
    }

    /// 和正式服务端一样在别的线程上问插件，它要是等世界办事，世界照常往前走。
    /// Ask plugins on another thread like the real server does. If they wait for the world to do
    /// something, the world keeps ticking.
    pub(crate) fn aside<R: Send + 'static>(
        &mut self,
        progress: &Progress,
        ask: impl FnOnce() -> R + Send + 'static,
    ) -> R {
        const PATIENCE: Duration = Duration::from_millis(50);
        const LIMIT: Duration = Duration::from_secs(30);
        let (answer, wait) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = answer.send(ask());
        });
        let deadline = Instant::now() + LIMIT;
        loop {
            match wait.recv_timeout(PATIENCE) {
                Ok(value) => return value,
                Err(RecvTimeoutError::Disconnected) => panic!("a network callback panicked"),
                Err(RecvTimeoutError::Timeout) => {
                    self.tick();
                    // 过了这时候不再算有动静，让外面按卡死处理。
                    // Past the deadline this is no progress; the outer wait calls it stuck.
                    if Instant::now() < deadline {
                        progress.step();
                    }
                }
            }
        }
    }
}

impl Connected {
    fn receive(&mut self, frames: Vec<(i32, Vec<u8>)>) {
        for (id, body) in frames {
            let bars = &self.screen.bars;
            let typed = received::decode(id, &body, |uuid| {
                bars.iter().find(|bar| bar.id == uuid).cloned()
            });
            self.screen.apply(id, &body, typed.as_ref());
            self.output.extend(output::decode(id, &body));
            self.lines.extend(typed.as_ref().and_then(Received::line));
            let size = body.len() + size_of::<Received>();
            self.received.push_back((
                size,
                typed.unwrap_or(Received::Raw {
                    id,
                    body: Body(body),
                }),
            ));
            self.received_bytes += size;
        }
        while self.received_bytes > KEPT_BYTES
            && let Some((size, _)) = self.received.pop_front()
        {
            self.received_bytes -= size;
        }
    }

    pub(crate) fn take_received(&mut self) -> Vec<Received> {
        self.received_bytes = 0;
        std::mem::take(&mut self.received)
            .into_iter()
            .map(|(_, packet)| packet)
            .collect()
    }

    /// 他为什么不在了。 / Why this player is no longer here.
    pub(crate) fn gone(&self) -> String {
        let name = &self.name;
        let kicked = self.screen.kicked.as_ref().map(Text::plain);
        match (&self.client, kicked) {
            (_, Some(reason)) => {
                let raw = self
                    .screen
                    .kicked
                    .as_ref()
                    .map(Text::json)
                    .unwrap_or_default();
                let hint = if raw.contains("invalid_player_movement") {
                    " (a client sends at most one position per tick: use `walk`, or tick between \
                     moves)"
                } else {
                    ""
                };
                format!("{name} was kicked: {reason}{hint}")
            }
            (None, None) => format!(
                "{name} has left this world; after joining again use the handle that join returned"
            ),
            (Some(_), None) => format!("the server closed the connection of {name}"),
        }
    }
}

/// 拒绝的原因，只有文字的组件给出那句文字，别的给出 JSON。
/// A refusal: the words of a component that is only text, and the JSON of any other.
fn plain(reason: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(reason).unwrap_or_default();
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    match (value.as_object(), value["text"].as_str()) {
        (Some(fields), Some(text)) if fields.len() == 1 => text.to_owned(),
        _ => reason.to_owned(),
    }
}
