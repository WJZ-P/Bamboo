//! 作者测试 crate 与内部 Harness 之间的入口。
//! Bridge between the plugin test crate and the internal harness.

use super::{
    harness::{Client, Harness, SPAWN_Y},
    *,
};
use mc_bamboo_blocks::{BlockTicks, Effect};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::packets::play::{clientbound, serverbound};

/// 假玩家连接。 / In-memory player connection.
pub struct TestClient(Client);

/// 测试世界。 / In-process test world.
pub struct PluginHarness(Harness);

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
        Self(harness)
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
}

impl Drop for PluginHarness {
    fn drop(&mut self) {
        self.0.shut_down();
    }
}
