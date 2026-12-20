//! 用内存中的超平坦世界测试插件，使用生产装载器登记静态链接的描述符。
//! Test plugins in an in-memory superflat world using the production loader for static registration.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub use mc_bamboo_core::sign::SignTextSlot as SignSide;
use mc_bamboo_core::{
    BlockPos, Direction, Hand, Vec3,
    sign::{LINES, MAX_LINE_CHARS},
};
use mc_bamboo_data::packets::play::serverbound;
use mc_bamboo_game::plugin_test::{PluginHarness, TestClient};
use mc_bamboo_plugin::{Loader, abi};
pub use mc_bamboo_protocol::packet::play::ContainerInput;
use mc_bamboo_protocol::packet::play::{PlayRequest, PlayerActionKind};

mod output;
pub use output::{Output, Text};

/// 测试世界的组织方式。 / Arrangement of the test world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// 单岛齐步推进。 / Advance a single island in lockstep.
    #[default]
    Lockstep,
    /// 每名玩家相隔 400 格出生，各有一个独立的岛，仍按刻齐步推进。
    /// Spawn each player 400 blocks apart on separate islands and advance in lockstep.
    MultiIsland,
    /// 同 [`Mode::MultiIsland`]，但各岛分给这么多个线程同时跑，插件回调会并发进入。
    /// 线程数为零时等同 `MultiIsland`。
    /// Like [`Mode::MultiIsland`], with the islands ticked concurrently by this many
    /// threads, so plugin callbacks run in parallel. Zero threads equals `MultiIsland`.
    ParallelIslands(usize),
}

impl Mode {
    fn multi_island(self) -> bool {
        self != Self::Lockstep
    }
    fn island_threads(self) -> usize {
        match self {
            Self::ParallelIslands(threads) => threads,
            _ => 0,
        }
    }
}

/// 一名假玩家的句柄，只能在创建它的世界使用。 / A fake player handle scoped to its world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Player {
    world: u64,
    index: usize,
}

/// 一次完成分发的事件。 / An event after its listeners have run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventOutcome {
    /// 对应 SDK 的事件常量。 / The corresponding SDK event constant.
    pub kind: u16,
    /// 宿主最终采用的取消位。 / The final cancellation flag accepted by the host.
    pub cancelled: bool,
}

/// 读取到的方块状态。 / A block state read from the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockState {
    /// 方块注册名。 / Block registry name.
    pub name: &'static str,
    /// 当前游戏版本的状态编号。 / State ID in the current game version.
    pub id: u32,
}

/// 非空物品栏格子的内容。 / Contents of a nonempty inventory slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    /// 物品注册名。 / Item registry name.
    pub name: &'static str,
    /// 物品数量。 / Stack size.
    pub count: i32,
}

/// 点中的方块面。 / Face of a clicked block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// 下表面。 / Bottom.
    Down,
    /// 上表面。 / Top.
    Up,
    /// 北面。 / North.
    North,
    /// 南面。 / South.
    South,
    /// 西面。 / West.
    West,
    /// 东面。 / East.
    East,
}

impl Face {
    fn hit(self) -> (Direction, (f32, f32, f32)) {
        match self {
            Self::Down => (Direction::Down, (0.5, 0.0, 0.5)),
            Self::Up => (Direction::Up, (0.5, 1.0, 0.5)),
            Self::North => (Direction::North, (0.5, 0.5, 0.0)),
            Self::South => (Direction::South, (0.5, 0.5, 1.0)),
            Self::West => (Direction::West, (0.0, 0.5, 0.5)),
            Self::East => (Direction::East, (1.0, 0.5, 0.5)),
        }
    }
}

/// 对方块执行的按键操作。 / Block click action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// 开始挖掘。 / Start digging.
    Left,
    /// 用主手交互。 / Interact with the main hand.
    Right,
}

/// 在世界启动前登记插件。 / Register plugins before starting the world.
#[derive(Default)]
pub struct WorldBuilder {
    mode: Mode,
    plugins: Vec<StaticPlugin>,
    directory: Option<PathBuf>,
}

struct StaticPlugin {
    id: String,
    directory: PathBuf,
    descriptor: Box<dyn FnOnce() -> *const abi::PluginDescriptor + Send>,
}

impl WorldBuilder {
    /// 选择单岛或多岛。 / Select single-island or multi-island execution.
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// 以 SDK 导出的入口登记插件。目录提供给插件读取自己的配置。
    /// Register the SDK's exported entry point with a directory for plugin configuration.
    ///
    /// # Safety
    ///
    /// 入口必须返回进程生命周期内有效的描述符，回调必须遵守 SDK 契约。
    /// 同一个静态描述符同一时间只能登记到一个世界。
    /// The entry must return a descriptor valid for the process lifetime, with callbacks
    /// obeying the SDK contract. A static descriptor can belong to one live world at a time.
    pub unsafe fn register<T: 'static>(
        &mut self,
        id: &str,
        directory: impl AsRef<Path>,
        entry: extern "C" fn() -> *const T,
    ) {
        self.plugins.push(StaticPlugin {
            id: id.to_owned(),
            directory: directory.as_ref().to_owned(),
            descriptor: Box::new(move || entry().cast()),
        });
    }

    /// 改为从一个 `plugins/` 目录装载动态库插件，走服务端启动时的同一条发现和装载路径。
    /// 设了目录就不能再静态登记。
    /// Load dynamic library plugins from a `plugins/` directory instead, through the same
    /// discovery and loading path the server uses at startup. Excludes static registration.
    ///
    /// # Safety
    ///
    /// 目录里每个库的入口和回调都必须遵守插件契约。同一个库同一时间只能属于一个世界。
    /// Every library's entry and callbacks must obey the plugin contract, and a library can
    /// belong to one live world at a time.
    pub unsafe fn plugin_directory(&mut self, plugins: impl AsRef<Path>) {
        self.directory = Some(plugins.as_ref().to_owned());
    }

    /// 打开超平坦测试世界并启用插件。 / Open the superflat world and enable the plugins.
    pub fn build(self) -> Result<World, String> {
        let multi_island = self.mode.multi_island();
        let threads = self.mode.island_threads();
        let events = Arc::new(Mutex::new(Vec::new()));
        let observe = |hooks: &mut Option<mc_bamboo_plugin::HookTable>| {
            if let Some(hooks) = hooks {
                let events = events.clone();
                hooks.observe_events(move |kind, cancelled| {
                    events
                        .lock()
                        .unwrap()
                        .push(EventOutcome { kind, cancelled });
                });
            }
        };
        static NEXT_WORLD: AtomicU64 = AtomicU64::new(0);
        if let Some(directory) = &self.directory {
            if !self.plugins.is_empty() {
                return Err("a plugin directory excludes static registration".into());
            }
            let discovery = mc_bamboo_plugin::discover_all(directory);
            let mut hooks = discovery.hooks;
            observe(&mut hooks);
            return Ok(World {
                id: NEXT_WORLD.fetch_add(1, Ordering::Relaxed),
                harness: PluginHarness::with_island_threads(hooks, multi_island, threads),
                mode: self.mode,
                players: Vec::new(),
                events: events.clone(),
                report: discovery.report,
            });
        }
        let mut loader = Loader::default();
        for StaticPlugin {
            id,
            directory,
            descriptor,
        } in self.plugins
        {
            if let Err(reason) = unsafe { loader.register(&id, &directory, descriptor()) } {
                if let Some(hooks) = loader.freeze() {
                    drop(PluginHarness::new(Some(hooks), multi_island));
                }
                return Err(format!("{id}: {reason}"));
            }
        }
        let mut hooks = loader.freeze();
        observe(&mut hooks);
        Ok(World {
            id: NEXT_WORLD.fetch_add(1, Ordering::Relaxed),
            harness: PluginHarness::with_island_threads(hooks, multi_island, threads),
            mode: self.mode,
            players: Vec::new(),
            events: events.clone(),
            report: None,
        })
    }
}

struct Connected {
    // Do not recycle indices: a stale Player must never address a reconnect.
    client: Option<TestClient>,
    output: Vec<Output>,
    sequence: i32,
}

/// 内存测试世界。退出作用域时关闭世界并禁用插件。
/// In-memory test world. Leaving scope shuts it down and disables plugins.
pub struct World {
    id: u64,
    harness: PluginHarness,
    mode: Mode,
    players: Vec<Connected>,
    events: Arc<Mutex<Vec<EventOutcome>>>,
    report: Option<mc_bamboo_plugin::Report>,
}

impl World {
    /// 创建用于静态登记和配置的构建器。 / Create a builder for registration and configuration.
    pub fn builder() -> WorldBuilder {
        WorldBuilder::default()
    }

    /// 加入玩家并推进到传送确认之后，保留这段期间收到的输出。
    /// Join a player and tick through teleport confirmation, keeping output received during setup.
    pub fn join(&mut self, name: &str) -> Result<Player, String> {
        if name.is_empty() || name.len() > 16 || !name.bytes().all(|b| (33..127).contains(&b)) {
            return Err("a player name must be 1–16 visible ASCII characters".into());
        }
        let index = self.players.len();
        let offset = match self.mode {
            Mode::Lockstep => 0,
            Mode::MultiIsland | Mode::ParallelIslands(_) => {
                let x = index.saturating_mul(400);
                if x >= 29_999_984 {
                    return Err("no more spawn positions within the world border".into());
                }
                x as i32
            }
        };
        let client = self.harness.join(name, offset);
        self.players.push(Connected {
            client: Some(client),
            output: Vec::new(),
            sequence: 0,
        });
        let player = Player {
            world: self.id,
            index,
        };
        for _ in 0..128 {
            self.tick(1);
            if let Some(island) = self.island(player) {
                if self.mode.multi_island()
                    && self.players[..index]
                        .iter()
                        .filter_map(|other| other.client.as_ref())
                        .any(|client| self.harness.island(client) == Some(island))
                {
                    self.discard_join();
                    return Err(format!("{name} did not join a separate island"));
                }
                self.tick(1);
                return Ok(player);
            }
        }
        self.discard_join();
        Err(format!("{name} did not join after 128 ticks"))
    }

    fn discard_join(&mut self) {
        if let Some(client) = self.players.pop().and_then(|p| p.client) {
            self.harness.leave(&client);
            self.tick(1);
        }
    }

    /// 将离服消息送入连接队列，调用方用 `tick` 推进到插件收到退出事件。
    /// 旧句柄立即失效；先前收到的输出仍可以通过 `take_output` 取走。
    /// Queue a disconnect without ticking. Returns false for invalid, already
    /// disconnected or foreign handles. Previously collected output is retained.
    pub fn leave(&mut self, player: Player) -> bool {
        if player.world != self.id {
            return false;
        }
        let Some(client) = self
            .players
            .get_mut(player.index)
            .and_then(|p| p.client.take())
        else {
            return false;
        };
        self.harness.leave(&client)
    }

    fn connected(&self, player: Player) -> Option<&TestClient> {
        (player.world == self.id)
            .then(|| self.players.get(player.index))
            .flatten()
            .and_then(|p| p.client.as_ref())
    }

    fn request(&self, player: Player, request: PlayRequest) -> bool {
        self.connected(player)
            .is_some_and(|client| self.harness.request(client, request))
    }

    /// 排队发送聊天，返回队列是否接受。 / Queue chat and report whether the queue accepted it.
    pub fn chat(&self, player: Player, message: &str) -> bool {
        self.request(player, PlayRequest::unsigned_chat(message))
    }

    /// 排队发送命令，允许开头带斜杠。 / Queue a command with an optional leading slash.
    pub fn command(&self, player: Player, command: &str) -> bool {
        self.request(
            player,
            PlayRequest::unsigned_command(command.strip_prefix('/').unwrap_or(command)),
        )
    }

    /// 发送真实窗口点击请求，可显式指定旧版本测试拒绝路径。
    /// Submit a container click, including stale IDs for resync tests.
    pub fn click_slot(
        &self,
        player: Player,
        container_id: i32,
        state_id: i32,
        slot: i16,
        button: i8,
        input: ContainerInput,
    ) -> bool {
        self.request(
            player,
            PlayRequest::ContainerClick {
                container_id,
                state_id,
                slot,
                button,
                input,
                changed_slots: Default::default(),
                carried: mc_bamboo_protocol::packet::play::HashedStack::Empty,
            },
        )
    }

    /// 模拟客户端关闭菜单。 / Simulate a client closing its menu.
    pub fn close_menu(&self, player: Player, container_id: i32) -> bool {
        self.request(player, PlayRequest::ContainerClose { container_id })
    }

    /// 排队发送绝对坐标移动包，按游戏规则验证。 / Queue an absolute move subject to gameplay checks.
    pub fn move_player(&self, player: Player, [x, y, z]: [f64; 3], on_ground: bool) -> bool {
        self.request(
            player,
            PlayRequest::MovePlayer {
                position: Some(Vec3::new(x, y, z)),
                rotation: None,
                on_ground,
                horizontal_collision: false,
            },
        )
    }

    /// 排队在指定方块面的中心点击。 / Queue a click at the centre of the specified face.
    pub fn click_block(&mut self, player: Player, at: [i32; 3], face: Face, click: Click) -> bool {
        if player.world != self.id {
            return false;
        }
        let Some(connected) = self.players.get_mut(player.index) else {
            return false;
        };
        let Some(client) = connected.client.as_ref() else {
            return false;
        };
        let Some(pos) = packet_pos(at) else {
            return false;
        };
        let (face, cursor) = face.hit();
        let sequence = connected.sequence.saturating_add(1);
        let request = match click {
            Click::Left => PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos,
                face,
                sequence,
            },
            Click::Right => PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos,
                face,
                cursor,
                inside: false,
                world_border_hit: false,
                sequence,
            },
        };
        if !self.harness.request(client, request) {
            return false;
        }
        connected.sequence = sequence;
        true
    }

    /// 排队提交告示牌的四行文字，不会自动取得编辑权。先用空手右键打开，
    /// 再推进一刻。返回 true 只表示入队成功；玩家资格与插件否决由游戏处理。
    /// Queue four sign lines without granting edit access. Right-click the sign
    /// with an empty hand and tick first. A queued update can still be refused.
    pub fn submit_sign(
        &self,
        player: Player,
        at: [i32; 3],
        slot: SignSide,
        lines: [&str; LINES],
    ) -> bool {
        let Some(pos) = packet_pos(at) else {
            return false;
        };
        if lines.iter().any(|line| {
            line.len() > MAX_LINE_CHARS * 3 || line.encode_utf16().count() > MAX_LINE_CHARS
        }) {
            return false;
        }
        self.request(
            player,
            PlayRequest::SignUpdate {
                pos,
                lines: lines.map(str::to_owned),
                slot,
            },
        )
    }

    /// 同步推进指定刻数，收集玩家输出，确认区块批次和传送。
    /// Advance the given number of ticks synchronously, collecting output and acknowledging batches and teleports.
    pub fn tick(&mut self, ticks: usize) {
        for _ in 0..ticks {
            for client in self
                .players
                .iter()
                .filter_map(|player| player.client.as_ref())
            {
                self.harness
                    .request(client, PlayRequest::Other(serverbound::CLIENT_TICK_END));
            }
            self.harness.tick();
            self.collect_output();
        }
    }

    fn collect_output(&mut self) {
        for player in &mut self.players {
            let Some(client) = player.client.as_ref() else {
                continue;
            };
            player.output.extend(
                self.harness
                    .drain(client)
                    .filter_map(|(id, body)| output::decode(id, &body)),
            );
        }
    }

    /// 读取玩家的当前坐标。 / Read the player's current coordinates.
    pub fn position(&self, player: Player) -> Option<[f64; 3]> {
        let position = self.harness.position(self.connected(player)?)?;
        Some([position.x, position.y, position.z])
    }

    /// 比较玩家是否在同一岛时可用，编号只在当前世界有效。
    /// Compare island ownership using IDs scoped to this world.
    pub fn island(&self, player: Player) -> Option<u32> {
        self.harness.island(self.connected(player)?)
    }

    /// 读取已加载的主世界方块状态。 / Read a loaded overworld block state.
    pub fn block(&self, [x, y, z]: [i32; 3]) -> Option<BlockState> {
        let id = self.harness.block(BlockPos::new(x, y, z))?;
        let name = mc_bamboo_data::block_of_state(id)?.name;
        Some(BlockState { name, id })
    }

    /// 用指定方块的默认状态布置主世界，必要时推进刻以加载区块。
    /// Set up the overworld with a default block state, advancing ticks to load the chunk if needed.
    pub fn set_block(&mut self, at: [i32; 3], name: &str) -> bool {
        let Some(block) = mc_bamboo_data::block_by_name(name) else {
            return false;
        };
        let Some(pos) = overworld_pos(at) else {
            return false;
        };
        self.harness.set_block(pos, block.default_state);
        self.collect_output();
        true
    }

    /// 对主世界一格强制跑一次随机刻：先是方块的，再是流体的，和服务端随机刻选中这一格时一样。
    /// 生长、蔓延、树叶消失、耕地湿度、岩浆点火等事件因此可以在测试里触发。必要时加载区块。
    ///
    /// Force one random tick on an overworld cell, block first and then fluid, as when the
    /// server's random tick picks it. Growth, spread, leaf decay, moisture and lava ignition
    /// events can be driven this way. Loads the chunk when needed.
    pub fn random_tick(&mut self, at: [i32; 3]) -> bool {
        let Some(pos) = overworld_pos(at) else {
            return false;
        };
        let ticked = self.harness.random_tick(pos);
        self.collect_output();
        ticked
    }

    /// 在主世界 `center` 引爆一次没有来源实体的方块爆炸，`power` 和 TNT 的 4、苦力怕的 3
    /// 是同一个量（0 到 127），`fire` 为真时像重生锚那样放火。`BlockExplode` 的来源句柄为零。
    ///
    /// Detonate a sourceless block explosion at an overworld `center`. `power` is on the same
    /// scale as TNT's 4 (0 to 127); `fire` sets fires like a respawn anchor. The
    /// `BlockExplode` source handle is zero.
    pub fn explode(&mut self, [x, y, z]: [f64; 3], power: f32, fire: bool) -> bool {
        if !(power > 0.0 && power <= 127.0) || ![x, y, z].iter().all(|v| v.is_finite()) {
            return false;
        }
        if overworld_pos([x.floor() as i32, y.floor() as i32, z.floor() as i32]).is_none() {
            return false;
        }
        let exploded = self.harness.explode(Vec3::new(x, y, z), power, fire);
        self.collect_output();
        exploded
    }

    /// 给主世界一格接上或断开红石信号：`on` 为真时放红石块，为假时换回空气，都带邻格更新。
    /// 旁边的活塞在下一刻的方块事件阶段伸出或收回，`PistonMove` 在那时分发。
    ///
    /// Power or unpower an overworld cell: `on` places a redstone block, otherwise air, both
    /// with neighbour updates. An adjacent piston moves in the next tick's block event phase,
    /// when `PistonMove` is dispatched.
    pub fn power(&mut self, at: [i32; 3], on: bool) -> bool {
        let Some(pos) = overworld_pos(at) else {
            return false;
        };
        let name = if on {
            "minecraft:redstone_block"
        } else {
            "minecraft:air"
        };
        let Some(block) = mc_bamboo_data::block_by_name(name) else {
            return false;
        };
        let placed = self.harness.place_block(pos, block.default_state);
        self.collect_output();
        placed
    }

    /// 读取非空格子。格子编号和 SDK 一致，0–8 是快捷栏，40 是副手。
    /// Read a nonempty slot using SDK numbering. Slots 0–8 are the hotbar and 40 is the offhand.
    pub fn inventory_slot(&self, player: Player, slot: i32) -> Option<Item> {
        let (id, count) = self.harness.inventory_slot(self.connected(player)?, slot)?;
        let name = mc_bamboo_data::items::ITEMS.get(id as usize)?.name;
        Some(Item { name, count })
    }

    /// 取走收到的系统消息、标题和副标题。 / Drain received system messages, titles and subtitles.
    pub fn take_output(&mut self, player: Player) -> Vec<Output> {
        if player.world != self.id {
            return Vec::new();
        }
        self.players
            .get_mut(player.index)
            .map(|connected| std::mem::take(&mut connected.output))
            .unwrap_or_default()
    }

    /// 从目录装载的插件的状态快照，和服务端控制台、桌面端看到的是同一份。静态登记的世界
    /// 返回空表。
    /// Status snapshot of directory-loaded plugins, as the server console and the desktop
    /// see it. Empty for statically registered worlds.
    pub fn plugins(&self) -> Vec<mc_bamboo_plugin::PluginInfo> {
        self.report
            .as_ref()
            .map(mc_bamboo_plugin::Report::snapshot)
            .unwrap_or_default()
    }

    /// 取走已分发事件的结果，按分发完成顺序排列。
    /// Drain outcomes of dispatched events in completion order.
    pub fn take_events(&mut self) -> Vec<EventOutcome> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

/// 与网络包中的方块坐标范围一致。 / Coordinates representable by the packed protocol position.
fn packet_pos([x, y, z]: [i32; 3]) -> Option<BlockPos> {
    ((-33_554_432..33_554_432).contains(&x)
        && (-2048..2048).contains(&y)
        && (-33_554_432..33_554_432).contains(&z))
    .then(|| BlockPos::new(x, y, z))
}

/// 世界边界和主世界建筑高度以内的格。 / A cell inside the border and overworld build height.
fn overworld_pos([x, y, z]: [i32; 3]) -> Option<BlockPos> {
    ((-29_999_984..29_999_984).contains(&x)
        && (-64..320).contains(&y)
        && (-29_999_984..29_999_984).contains(&z))
    .then(|| BlockPos::new(x, y, z))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod world_tests;
