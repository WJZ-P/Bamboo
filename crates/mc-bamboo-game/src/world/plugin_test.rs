//! 作者测试 crate 与内部 Harness 之间的入口。
//! Bridge between the plugin test crate and the internal harness.

pub use crate::admin::AdminSnapshot;

use super::{
    harness::{Client, Harness, SPAWN_Y},
    *,
};
use mc_bamboo_blocks::{BlockTicks, Effect};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::packets::play::{clientbound, serverbound};
use mc_bamboo_plugin::Context;
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};
use mc_bamboo_storage::player_data::PlayerData;
use std::{path::PathBuf, time::Duration};

/// 假玩家连接。 / In-memory player connection.
pub struct TestClient(Client);

impl TestClient {
    /// 实体的网络编号。 / The entity's network id.
    pub fn network_id(&self) -> i32 {
        self.0.id.0
    }

    /// 插件看到的句柄。 / The handle plugins see.
    pub fn handle(&self) -> u64 {
        crate::plugin::handle(self.0.id)
    }

    /// 玩家的 UUID。 / The player's UUID.
    pub fn uuid(&self) -> uuid::Uuid {
        self.0.uuid
    }

    /// 服务端已经关掉这条连接。 / The server closed this connection.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

/// 官方离线模式的 UUID，由名字算出。 / The offline-mode UUID derived from a name.
pub fn offline_uuid(name: &str) -> uuid::Uuid {
    crate::command::admin::offline_uuid(name)
}

fn read_item(text: &str, count: i32) -> Result<ItemStack, String> {
    let mut reader = mc_bamboo_command::StringReader::new(text);
    let parsed = mc_bamboo_command::argument::item::parse_item(&mut reader)
        .map_err(|error| format!("{} {:?}", error.key, error.args))?;
    if reader.can_read() {
        return Err(format!(
            "unexpected text after character {}",
            reader.cursor()
        ));
    }
    let mc_bamboo_command::Value::Item(item) = parsed else {
        return Err("not an item".into());
    };
    Ok(item.stack(count))
}

/// 怎样开一个测试世界。 / How to open a test world.
pub struct Setup {
    /// 装好的插件。 / Loaded plugins.
    pub hooks: Option<mc_bamboo_plugin::HookTable>,
    /// 分岛。 / Split into islands.
    pub islands: bool,
    /// 同时跑岛的线程数，零为齐步。 / Threads ticking islands; zero is lockstep.
    pub island_threads: usize,
    /// 世界种子。 / World seed.
    pub seed: i64,
    /// 视距。 / View distance.
    pub view_distance: i32,
    /// 新玩家的游戏模式。 / Game mode of new players.
    pub game_mode: GameMode,
    /// 存档目录，关了再开还是同一个世界。 / Save directory; reopening it continues the world.
    pub save: PathBuf,
    /// 上一局的 OP、封禁和白名单。 / Operators, bans and whitelist of the previous run.
    pub admin: Option<AdminSnapshot>,
    /// 一座岛多久不回来算死。 / How long an island may be away before it is declared dead.
    pub island_dead_timeout: Duration,
}

/// 一名玩家怎样进服。 / How a player joins.
#[derive(Clone, Debug)]
pub struct Joining {
    /// 名字。 / Name.
    pub name: String,
    /// 身份。 / Identity.
    pub uuid: uuid::Uuid,
    /// 客户端语言。 / Client language.
    pub locale: String,
    /// 来自哪个 IP。 / IP address.
    pub address: String,
    /// 连接时填的地址。 / Host name the client connected to.
    pub host: String,
    /// 客户端品牌。 / Client brand.
    pub brand: String,
    /// 进服前给的 OP 等级。 / Operator level granted before joining.
    pub operator: Option<u8>,
    /// 出生的维度和位置，空着时老玩家回到存档位置，新玩家去世界出生点。
    /// Dimension and position; when absent, returning players resume and new ones use the spawn.
    pub at: Option<(DimId, [f64; 3])>,
    /// 没有存档时用的位置。 / Position used only without a save.
    pub first_at: Option<[f64; 3]>,
    /// 覆盖游戏模式。 / Game mode override.
    pub game_mode: Option<GameMode>,
    /// 插件放行了原版拒绝的人。 / A plugin let in someone vanilla refuses.
    pub admitted: bool,
}

/// 控制台命令的结果，世界推进后才有。 / A console command's outcome, present once it ran.
#[derive(Clone, Default)]
pub struct ConsoleReply(Arc<std::sync::Mutex<Option<String>>>);

impl ConsoleReply {
    /// 取走输出，还没执行时为空。 / Take the output, or `None` before the command ran.
    pub fn take(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

/// 世界里的一个实体。 / One entity in the world.
#[derive(Clone, Debug)]
pub struct EntityRow {
    /// 网络编号。 / Network id.
    pub network_id: i32,
    /// 插件看到的句柄。 / The handle plugins see.
    pub handle: u64,
    /// 持久身份。 / Persistent identity.
    pub uuid: uuid::Uuid,
    /// 类型名。 / Type name.
    pub kind: &'static str,
    /// 维度。 / Dimension.
    pub dim: DimId,
    /// 位置。 / Position.
    pub position: Vec3,
    /// 坐骑的网络编号。 / Network id of what it rides.
    pub vehicle: Option<i32>,
    /// 直接坐在上面的网络编号。 / Network ids of its direct passengers.
    pub passengers: Vec<i32>,
    /// 存档形式的全部数据。 / All data in save form.
    pub nbt: mc_bamboo_nbt::Tag,
}

/// 测试世界。 / In-process test world.
pub struct PluginHarness(Harness, Option<PathBuf>);

impl PluginHarness {
    /// 建内存世界，各岛齐步推进。 / Build an in-memory world advancing islands in lockstep.
    pub fn new(hooks: Option<mc_bamboo_plugin::HookTable>, multi_island: bool) -> Self {
        Self::with_island_threads(hooks, multi_island, 0)
    }

    /// 建内存世界。`island_threads` 为零时各岛齐步推进，否则各岛分给这么多个线程同时跑。
    /// Build an in-memory world. Zero `island_threads` advances islands in lockstep;
    /// otherwise that many threads tick them concurrently.
    pub fn with_island_threads(
        hooks: Option<mc_bamboo_plugin::HookTable>,
        multi_island: bool,
        island_threads: usize,
    ) -> Self {
        let config = WorldConfig {
            view_distance: 2,
            enforce_secure_profile: false,
            island_threads,
            islands: multi_island,
            ..Default::default()
        };
        let (inbox, receiver) = crate::inbound::channel();
        let world = World::build(
            config,
            receiver,
            secure_chat::empty_keys(),
            None,
            false,
            hooks,
        );
        let mut harness = Harness::from_world(world, inbox);
        harness.world.islands.region.clock_millis = Some(0);
        if let Some(blueprint) = harness.world.islands.blueprint_region_mut() {
            blueprint.clock_millis = Some(0);
        }
        Self(harness, None)
    }

    /// 排队进服，远处玩家从存档坐标加入。 / Enqueue a join, using saved coordinates for a remote spawn.
    pub fn join(&mut self, name: &str, offset: i32) -> TestClient {
        let h = &mut self.0;
        if offset == 0 {
            return TestClient(h.join(name));
        }
        let uuid = uuid::Uuid::from_u128(h.next_id as u128);
        let data = mc_bamboo_storage::player_data::PlayerData {
            position: [8.5 + f64::from(offset), SPAWN_Y, 8.5],
            ..Default::default()
        };
        let data =
            mc_bamboo_storage::world_dir::encode_player_data(&data).expect("固定格式的测试存档");
        TestClient(h.join_uuid_with_files(name, uuid, Some(data), None))
    }

    /// 排队断开玩家或取消还在等待的进服。 / Enqueue a leave or cancel a pending join.
    pub fn leave(&self, client: &TestClient) -> bool {
        self.0.send_player_message(
            &client.0,
            Inbound::Leave {
                player: client.0.id,
            },
        )
    }

    /// 推进一刻。 / Advance one tick.
    pub fn tick(&mut self) {
        self.0.tick();
    }

    /// 送一个客户端请求。 / Queue one client request.
    pub fn request(&self, client: &TestClient, request: PlayRequest) -> bool {
        !client.0.is_closed() && self.0.try_request(&client.0, request)
    }

    /// 取出收到的帧，并确认收到的区块批次和传送。 / Drain frames and acknowledge chunk batches and teleports.
    pub fn drain(&self, client: &TestClient) -> impl Iterator<Item = (i32, Vec<u8>)> {
        let frames = client.0.take_frames();
        if frames
            .iter()
            .any(|frame| frame.id == clientbound::PLAYER_POSITION)
            && let Some(player) = self.player(client)
            && let Some(position) = player.teleport.awaiting_position
        {
            self.request(
                client,
                PlayRequest::AcceptTeleportation {
                    id: player.teleport.latest_id,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    yaw: player.yaw,
                    pitch: player.pitch,
                },
            );
        }
        for frame in &frames {
            match frame.id {
                clientbound::LOGIN => {
                    self.request(client, PlayRequest::Other(serverbound::PLAYER_LOADED));
                }
                clientbound::CHUNK_BATCH_FINISHED => {
                    self.request(
                        client,
                        PlayRequest::ChunkBatchReceived {
                            desired_chunks_per_tick: 64.0,
                        },
                    );
                }
                _ => {}
            }
        }
        frames.into_iter().map(|frame| (frame.id, frame.body))
    }

    fn player(&self, client: &TestClient) -> Option<&crate::player::Player> {
        let islands = &self.0.world.islands;
        let island = islands.get(islands.island_of_player(client.0.id)?)?;
        island.region.players.get(&client.0.id).map(Box::as_ref)
    }

    /// 玩家位置。 / Player position.
    pub fn position(&self, client: &TestClient) -> Option<Vec3> {
        self.player(client).map(crate::player::Player::position)
    }

    /// 玩家所在的岛。 / Island that owns the player.
    pub fn island(&self, client: &TestClient) -> Option<u32> {
        self.0.world.islands.island_of_player(client.0.id)
    }

    /// 已加载方块状态。 / Loaded block state.
    pub fn block(&self, pos: BlockPos) -> Option<u32> {
        let islands = &self.0.world.islands;
        let island = islands.get(islands.island_of_chunk(pos.chunk())?)?;
        island.region.chunks.block(pos)
    }

    /// 加载并布置方块。 / Load the chunk and set up a block.
    pub fn set_block(&mut self, pos: BlockPos, state: u32) {
        let h = &mut self.0;
        h.ensure_loaded(&[pos.chunk()]);
        let islands = &mut h.world.islands;
        if let Some(id) = islands.island_of_chunk(pos.chunk())
            && let Some(island) = islands.get_mut(id)
        {
            island.region.chunks.set_block(pos, state);
        }
    }

    /// 加载区块，在拥有这一格的岛上跑一段方块逻辑，把产生的效果发给玩家。
    /// Load the chunk, run block logic on the island owning the cell and send its effects.
    fn with_blocks(
        &mut self,
        pos: BlockPos,
        work: impl FnOnce(
            &mut crate::interaction::level::RegionLevel<'_>,
            &mut BlockTicks,
        ) -> Vec<Effect>,
    ) -> bool {
        let h = &mut self.0;
        h.ensure_loaded(&[pos.chunk()]);
        let _bound = h.world.bind_data();
        let islands = &mut h.world.islands;
        let Some(island) = islands
            .island_of_chunk(pos.chunk())
            .and_then(|id| islands.get_mut(id))
        else {
            return false;
        };
        let region = &mut island.region;
        let effects = {
            let (mut level, ticks) = region.block_level();
            work(&mut level, ticks)
        };
        crate::interaction::send_effects(region, None, &effects);
        true
    }

    /// 对一格强制跑一次随机刻：方块的 `randomTick`，再是流体的。
    /// Force one random tick on a cell: the block's `randomTick`, then its fluid's.
    pub fn random_tick(&mut self, pos: BlockPos) -> bool {
        self.with_blocks(pos, |level, ticks| {
            mc_bamboo_blocks::random_tick(level, ticks, pos).effects
        })
    }

    /// 在 `center` 引爆一次没有来源的方块爆炸。 / Detonate a sourceless block explosion.
    pub fn explode(&mut self, center: Vec3, power: f32, fire: bool) -> bool {
        self.with_blocks(BlockPos::containing(center), |level, ticks| {
            let mut world = mc_bamboo_blocks::World::new(level, ticks);
            world.explode_block(center, power, fire);
            world.into_effects()
        })
    }

    /// 带邻格更新地放方块，红石元件和活塞会因此反应。
    /// Place a block with neighbour updates, so redstone and pistons react.
    pub fn place_block(&mut self, pos: BlockPos, state: u32) -> bool {
        self.with_blocks(pos, |level, ticks| {
            let mut world = mc_bamboo_blocks::World::new(level, ticks);
            world.set_block_and_update(pos, mc_bamboo_blocks::BlockState(state));
            world.into_effects()
        })
    }

    /// 读取玩家物品栏格子。 / Read a player inventory slot.
    pub fn inventory_slot(&self, client: &TestClient, slot: i32) -> Option<(i32, i32)> {
        let player = self.player(client)?;
        let index = crate::plugin::inventory_index(slot).ok()?;
        let item = player.inventory.slots.get(index)?;
        (!item.is_empty()).then_some((item.item, item.count))
    }

    /// 照 `setup` 开一个带存档的世界。 / Open a world with a save as `setup` says.
    pub fn open(setup: Setup) -> Result<Self, String> {
        let save = setup.save.clone();
        let config = WorldConfig {
            view_distance: setup.view_distance,
            enforce_secure_profile: false,
            island_threads: setup.island_threads,
            islands: setup.islands,
            island_dead_timeout: setup.island_dead_timeout,
            world_dir: Some(setup.save),
            world_gen: crate::world_options::WorldGenConfig {
                seed: setup.seed,
                ..crate::world_options::WorldGenConfig::flat_template()
            },
            properties: crate::server_properties::ServerProperties {
                game_mode: Some(setup.game_mode),
                // 测试里一口气发几十条命令很平常，不按刷屏踢人。
                // Tests send dozens of commands at once; do not kick them as spam.
                chat_spam_threshold_seconds: 0,
                command_spam_threshold_seconds: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let (inbox, receiver) = crate::inbound::channel();
        let mut world = World::build(
            config,
            receiver,
            secure_chat::empty_keys(),
            None,
            false,
            setup.hooks,
        );
        if let Some(admin) = setup.admin {
            world.master.global.admin = admin.into_state();
        }
        if let Some(error) = world.startup_error() {
            return Err(error.to_owned());
        }
        let mut harness = Harness::from_world(world, inbox);
        harness.world.islands.region.clock_millis = Some(0);
        if let Some(blueprint) = harness.world.islands.blueprint_region_mut() {
            blueprint.clock_millis = Some(0);
        }
        Ok(Self(harness, Some(save)))
    }

    /// OP、封禁和白名单，重开世界时交回去。 / Operators, bans and whitelist, for reopening.
    pub fn admin(&self) -> AdminSnapshot {
        self.0.world.master.global.admin.snapshot()
    }

    /// 官方的登录检查：封禁、白名单、满员。返回给玩家看的话。
    /// The vanilla login checks: bans, whitelist and a full server, as shown to the player.
    /// 前一项是 `VERDICT_*`。 / The first item is a `VERDICT_*`.
    pub fn refusal(&self, uuid: uuid::Uuid, ip: &str) -> Option<(u32, mc_bamboo_nbt::Tag)> {
        use crate::admin::LoginRefusal;
        use mc_bamboo_plugin::abi;
        let master = &self.0.world.master;
        let online = master.global.roster_players().count();
        let limit = self.0.world.max_players().cast_unsigned();
        let now = crate::admin::now_millis();
        let refusal = master
            .global
            .admin
            .login_refusal(uuid, ip, now, online, limit)?;
        let verdict = match refusal {
            LoginRefusal::PlayerBanned(_) => abi::VERDICT_BANNED,
            LoginRefusal::NotWhitelisted => abi::VERDICT_WHITELIST,
            LoginRefusal::IpBanned(_) => abi::VERDICT_IP_BANNED,
            LoginRefusal::ServerFull => abi::VERDICT_FULL,
        };
        let text = crate::command::admin::refusal_message(&refusal);
        Some((verdict, text.into_tag()))
    }

    /// 最多几个人。 / The player limit.
    pub fn max_players(&self) -> i32 {
        self.0.world.max_players()
    }

    /// 在线的人：UUID 和名字。 / Everyone online by UUID and name.
    pub fn online(&self) -> Vec<(uuid::Uuid, String)> {
        let players = self.0.world.master.global.roster_players();
        players
            .map(|(_, uuid, name)| (uuid, name.to_owned()))
            .collect()
    }

    /// 排队进服，存档照连接层那样读。 / Queue a join, reading the save as the connection layer does.
    pub fn enter(&mut self, joining: Joining) -> TestClient {
        let h = &mut self.0;
        let mut saves = self.1.as_ref().map_or_else(Default::default, |root| {
            h.inbox.load_player(root, joining.uuid.as_bytes())
        });
        let global = &mut h.world.master.global;
        if let Some(level) = joining.operator {
            let player = crate::admin::NameAndId {
                uuid: joining.uuid,
                name: joining.name.clone(),
            };
            global.admin.op_player(player, level);
        }
        let op = global.admin.op(joining.uuid);
        let default_mode = global.state().default_game_mode;
        let place = joining.at.or_else(|| {
            Some((
                DimId::Overworld,
                joining.first_at.filter(|_| saves.data.is_none())?,
            ))
        });
        if place.is_some() || joining.game_mode.is_some() {
            let fresh = saves.data.is_none();
            let data = saves.data.get_or_insert_with(|| {
                Box::new(PlayerData {
                    position: [8.5, SPAWN_Y, 8.5],
                    game_type: default_mode as i32,
                    ..Default::default()
                })
            });
            if let Some((dim, position)) = place {
                data.position = position;
                dim.key().clone_into(&mut data.dimension);
            }
            if let Some(mode) = joining.game_mode {
                data.game_type = mode as i32;
            } else if fresh {
                data.game_type = default_mode as i32;
            }
        }
        let online = h.world.master.global.roster_players().count();
        TestClient(h.join_request(&joining.name, joining.uuid, |request| {
            request.saves = saves;
            request.client.language = joining.locale;
            // 实际视距由服务端的上限决定。 / The server's own limit decides the distance.
            request.client.view_distance = 32;
            request.permission_level = op.map_or(0, |entry| entry.level);
            request.is_op = op.is_some();
            request.admitted = joining.admitted;
            request.online_at_login = online;
            request.address = format!("/{}:50000", joining.address);
            request.peer_ip = joining.address;
            request.origin = crate::ClientOrigin {
                host: joining.host,
                brand: joining.brand,
            };
        }))
    }

    /// 排队执行一条控制台命令。监听 `ConsoleCommand` 的插件照样先问，被拦下时返回空。
    /// Queue a console command. Plugins listening to `ConsoleCommand` are asked first; `None`
    /// when one of them refused.
    pub fn console(&mut self, line: &str) -> Option<ConsoleReply> {
        let world = &mut self.0.world;
        if crate::plugin::world_events::console_command(&mut world.master.global, line) {
            return None;
        }
        let reply = ConsoleReply::default();
        let slot = reply.clone();
        let deliver = Box::new(move |text| {
            *slot
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(text);
        });
        self.0
            .inbox
            .send(Inbound::RconCommand(line.to_owned(), deliver))
            .expect("the test world is running");
        Some(reply)
    }

    /// `/op` 给的等级。 / The level `/op` grants.
    pub fn set_op_level(&mut self, level: u8) {
        self.0.world.master.global.properties.op_permission_level = level;
    }

    /// 在这名玩家所在的岛上跑一段，能用全部宿主接口。 / Run with the host API on a player's island.
    pub fn on_player<R>(
        &mut self,
        client: &TestClient,
        work: impl FnOnce(&mut dyn Context) -> R,
    ) -> Option<R> {
        let island = self.0.world.islands.island_of_player(client.0.id)?;
        self.on_island(island, work)
    }

    /// 在拥有这一格的岛上跑一段，区块要先加载。 / Run on the island owning a loaded cell.
    pub fn on_block<R>(
        &mut self,
        dim: DimId,
        pos: BlockPos,
        work: impl FnOnce(&mut dyn Context) -> R,
    ) -> Option<R> {
        let island = self.0.world.islands.island_of_chunk_in(dim, pos.chunk())?;
        self.on_island(island, work)
    }

    /// 在实体所在的岛上跑一段。 / Run on the island holding an entity.
    pub fn on_entity<R>(
        &mut self,
        network_id: i32,
        work: impl FnOnce(&mut dyn Context) -> R,
    ) -> Option<R> {
        let holder = self.0.world.islands.parked().find(|island| {
            let row = island.region.entities.public_at(network_id);
            row.is_some_and(|row| !row.removed)
        })?;
        let island = holder.id;
        self.on_island(island, work)
    }

    fn on_island<R>(
        &mut self,
        island: mc_bamboo_world::director::RegionId,
        work: impl FnOnce(&mut dyn Context) -> R,
    ) -> Option<R> {
        let world = &mut self.0.world;
        let _bound = world.bind_data();
        let region = &mut world.islands.get_mut(island)?.region;
        let mut result = None;
        let effects =
            crate::plugin::with_world(&mut crate::command::CommandWorld::single(region), |call| {
                result = Some(work(call))
            });
        world.apply_plugin_effects(effects);
        result
    }

    /// 维度里的全部实体，按编号排。 / Every entity of a dimension in id order.
    pub fn entities(&self, dim: DimId) -> Vec<EntityRow> {
        let world = &self.0.world;
        let _bound = world.bind_data();
        let mut found = Vec::new();
        for island in world.islands.parked().filter(|i| i.region.dim == dim) {
            let region = &island.region;
            for public in region.entities.iter_public().filter(|e| !e.removed) {
                let store = &region.entities;
                let row = store.row_of(public.uid).and_then(|row| store.row_at(row));
                found.push(EntityRow {
                    network_id: public.uid,
                    handle: crate::plugin::handle(PlayerId(public.uid)),
                    uuid: uuid::Uuid::from_bytes(public.uuid),
                    kind: mc_bamboo_data::registries::entity_type::name_of(
                        public.kind.entity_type(),
                    )
                    .unwrap_or("minecraft:unknown"),
                    dim,
                    position: public.position,
                    vehicle: public.vehicle,
                    passengers: public.passengers.iter().copied().collect(),
                    nbt: row
                        .and_then(|row| crate::command::data_source::entity_tree(region, row).ok())
                        .unwrap_or_else(|| mc_bamboo_nbt::Tag::Compound(Vec::new())),
                });
            }
        }
        found.sort_unstable_by_key(|entity| entity.network_id);
        found
    }

    /// 玩家的全部数据，和 `/data get entity` 看到的一样。
    /// All of a player's data, as `/data get entity` sees it.
    pub fn player_data(&self, client: &TestClient) -> Option<mc_bamboo_nbt::Tag> {
        let _bound = self.0.world.bind_data();
        let player = self.player(client)?;
        let data = crate::player_save::runtime_player_data(player);
        Some(crate::player_save::comparison_tag(player, data))
    }

    /// 玩家的水平角和俯仰角。 / The player's yaw and pitch.
    pub fn rotation(&self, client: &TestClient) -> Option<(f32, f32)> {
        self.player(client).map(|player| (player.yaw, player.pitch))
    }

    /// 进服和重生后有几秒不受伤，跳过它。
    /// Skip the seconds without damage after joining and respawning.
    pub fn make_vulnerable(&mut self, client: &TestClient) {
        let islands = &mut self.0.world.islands;
        if let Some(player) = islands
            .island_of_player(client.0.id)
            .and_then(|id| islands.get_mut(id))
            .and_then(|island| island.region.players.get_mut(&client.0.id))
        {
            player.health.invulnerable_time = 0;
        }
    }

    /// 方块实体的全部数据；没加载或没有方块实体时为空。
    /// All data of a block entity; `None` when unloaded or absent.
    pub fn block_entity(&self, dim: DimId, pos: BlockPos) -> Option<mc_bamboo_nbt::Tag> {
        let _bound = self.0.world.bind_data();
        let islands = &self.0.world.islands;
        let island = islands.get(islands.island_of_chunk_in(dim, pos.chunk())?)?;
        crate::command::data_source::block_entity_tag(&island.region, pos).ok()
    }

    /// 玩家所在的维度。 / The player's dimension.
    pub fn dimension(&self, client: &TestClient) -> Option<DimId> {
        self.player(client).map(|player| player.dim)
    }

    /// 玩家死了，还没点重生。 / The player is dead and has not respawned.
    pub fn is_dead(&self, client: &TestClient) -> Option<bool> {
        self.player(client)
            .map(|player| player.dead || player.awaiting_respawn)
    }

    /// 玩家的权限等级。 / The player's permission level.
    pub fn permission_level(&self, client: &TestClient) -> Option<u8> {
        self.player(client).map(|player| player.permission_level)
    }

    /// 照 `/give` 的写法读一件物品，用这个世界的数据包。 / Read an item as `/give` does.
    pub fn item(&self, text: &str, count: i32) -> Result<ItemStack, String> {
        let _bound = self.0.world.bind_data();
        let stack = read_item(text, count)?;
        let most = stack.max_stack_size();
        if !(1..=most).contains(&count) {
            return Err(format!("a stack holds 1 to {most}, not {count}"));
        }
        Ok(stack)
    }

    /// 物品的存档形式。 / An item in save form.
    pub fn item_data(&self, stack: &ItemStack) -> Option<mc_bamboo_nbt::Tag> {
        let _bound = self.0.world.bind_data();
        let encode = mc_bamboo_protocol::components::archive::stack::encode_stack;
        Some(
            encode(stack.item, stack.count, &stack.patch())
                .ok()?
                .to_tag(),
        )
    }

    /// 在这个世界的数据包下跑一段。 / Run with this world's data packs in effect.
    pub fn with_data<R>(&self, work: impl FnOnce() -> R) -> R {
        let _bound = self.0.world.bind_data();
        work()
    }

    /// 任一维度里已加载方块的状态。 / A loaded block state in any dimension.
    pub fn block_in(&self, dim: DimId, pos: BlockPos) -> Option<u32> {
        let islands = &self.0.world.islands;
        let island = islands.get(islands.island_of_chunk_in(dim, pos.chunk())?)?;
        island.region.chunks.block(pos)
    }

    /// 让任一维度的区块一直加载着；要推进到它到位为止，返回到了没有。
    /// Keep a chunk of any dimension loaded. Returns whether it is there yet; tick until it is.
    pub fn load(&mut self, dim: DimId, pos: ChunkPos) -> bool {
        let world = &mut self.0.world;
        if world.islands.island_of_chunk_in(dim, pos).is_some() {
            return true;
        }
        world.apply_ticket_ops_in(
            dim,
            [mc_bamboo_world::director::TicketOp::Forced { pos, forced: true }],
        );
        world.islands.island_of_chunk_in(dim, pos).is_some()
    }

    /// 不带更新地放方块，区块要先加载。 / Place a block without updates in a loaded chunk.
    pub fn put_block(&mut self, dim: DimId, pos: BlockPos, state: u32) -> bool {
        let islands = &mut self.0.world.islands;
        let Some(island) = islands
            .island_of_chunk_in(dim, pos.chunk())
            .and_then(|id| islands.get_mut(id))
        else {
            return false;
        };
        island.region.chunks.set_block(pos, state);
        true
    }

    /// 还在路上的请求数，到顶就不再收。 / Requests in flight; none are accepted at the limit.
    pub fn backlog(&self) -> (usize, usize) {
        let used = self.0.in_flight.load(std::sync::atomic::Ordering::Relaxed);
        (used, super::harness::QUOTA)
    }

    /// 世界已经推进到第几刻。 / The world's game time in ticks.
    pub fn time(&self) -> i64 {
        self.0.world.master.global.time().0
    }
}

impl Drop for PluginHarness {
    fn drop(&mut self) {
        self.0.shut_down();
    }
}
