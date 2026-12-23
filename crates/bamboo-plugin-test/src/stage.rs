//! 布置场景和看世界：方块、箱子、实体、玩家身上的东西、控制台、服务器列表。
//! 这些都立刻生效，除非说明里写着会推进。
//!
//! Setting the scene and looking at the world: blocks, chests, entities, what players carry, the
//! console and the server list. All take effect at once unless they say that they tick.

use crate::{
    BlockState, Dimension, Entity, GameMode, Listing, Player, Stack, Text, World, core::Core,
    engine::Progress, overworld_pos, state::namespaced,
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{registries, version};
use mc_bamboo_nbt::{Tag, json::tag_to_json};
use mc_bamboo_plugin::{
    Context, HookTable, Lease,
    abi::{self, DataTarget, Handle, Status},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

type Call<'a> = &'a mut dyn Context;

/// 控制台命令最多等这么多刻。 / Ticks a console command may take.
const CONSOLE_PATIENCE: usize = 20;
/// 传送和加载区块最多等这么多刻。 / Ticks a teleport or a chunk may take.
const LOAD_PATIENCE: usize = 2000;

/// 一个维度，从 [`World::dimension`] 得到；方块和实体的方法在这里和在 [`World`] 上一样用。
/// One dimension, from [`World::dimension`]. Its block and entity methods work as on [`World`].
pub struct DimensionView<'a> {
    world: &'a mut World,
    dimension: Dimension,
}

impl World {
    /// 看另一个维度，或在里面布置场景。 / Look at or set up another dimension.
    ///
    /// ```
    /// # use bamboo_plugin_test::{Dimension, World};
    /// # let mut world = World::builder().build().unwrap();
    /// let mut nether = world.dimension(Dimension::Nether);
    /// nether.set_block([3, 40, 3], "crying_obsidian");
    /// assert_eq!(nether.block([3, 40, 3]).unwrap().name, "minecraft:crying_obsidian");
    /// ```
    pub fn dimension(&mut self, dimension: Dimension) -> DimensionView<'_> {
        DimensionView {
            world: self,
            dimension,
        }
    }

    // ---- 控制台 / console ----

    /// 在控制台执行命令，返回它打印的全部内容。会推进到执行完，一般是一刻。插件拦下命令时测试失败，
    /// 要测拦截用 [`Self::try_console`]。
    ///
    /// Run a console command and return everything it printed. Ticks until it ran, usually once.
    /// Fails the test when a plugin refused it; [`Self::try_console`] is for testing that.
    #[track_caller]
    pub fn console(&mut self, command: &str) -> String {
        self.try_console(command)
            .unwrap_or_else(|| panic!("a plugin refused the console command `{command}`"))
    }

    /// 同 [`Self::console`]，插件拦下时返回空。 / Like [`Self::console`], `None` when a plugin
    /// refused the command.
    #[track_caller]
    pub fn try_console(&mut self, command: &str) -> Option<String> {
        let line = command.strip_prefix('/').unwrap_or(command).to_owned();
        let what = format!("running the console command `{line}`");
        let shown = line.clone();
        let output = self.drive(&what, move |core, progress| {
            let reply = core.harness.console(&line)?;
            for _ in 0..CONSOLE_PATIENCE {
                core.tick();
                progress.step();
                if let Some(text) = reply.take() {
                    return Some(Ok(text));
                }
            }
            Some(Err(()))
        });
        output.map(|text| {
            text.unwrap_or_else(|()| {
                panic!("`{shown}` did not run within {CONSOLE_PATIENCE} ticks")
            })
        })
    }

    /// 给成 `level` 级 OP，0 是取消；用控制台的 `/op`、`/deop`，会推进。
    /// Make an operator of this level, 0 for none, through the console's `/op` and `/deop`. Ticks.
    #[track_caller]
    pub fn op(&mut self, player: Player, level: u8) {
        assert!(level <= 4, "operator levels are 0 to 4, not {level}");
        let name = self.name(player);
        self.console(&format!("deop {name}"));
        if level > 0 {
            self.core_mut().harness.set_op_level(level);
            self.console(&format!("op {name}"));
        }
        let now = self.state(player).permission_level;
        assert_eq!(now, level, "the operator level of {name}");
    }

    /// 把一天里的时刻往前拨，玩法照旧一刻都没过：冷却、任务、作物都不动。要让时间真的过去用
    /// [`Self::tick`]。会推进一刻。
    ///
    /// Move the time of day forward. No gameplay time passes: cooldowns, tasks and crops stay as
    /// they are. [`Self::tick`] lets time really pass. Ticks once.
    #[track_caller]
    pub fn advance_time(&mut self, ticks: u32) {
        self.console(&format!("time add {ticks}"));
    }

    /// 世界一共推进了多少刻，插件的 `tick` 也是它。
    /// How many ticks the world has run, the same number plugins get.
    pub fn time(&self) -> i64 {
        self.core().harness.time()
    }

    /// 像客户端那样查一次服务器列表，插件改过的也在里面；插件不让答复时为空。
    /// Query the server list as a client does, with the plugins' changes; `None` when a plugin
    /// withheld the answer.
    #[track_caller]
    pub fn ping(&mut self) -> Option<Listing> {
        let hooks = self.hooks.clone();
        self.drive(
            "plugins answer a server list ping",
            move |core, progress| ping(core, progress, hooks),
        )
    }

    // ---- 玩家 / players ----

    #[track_caller]
    pub(crate) fn name(&self, player: Player) -> String {
        self.player(player).name.clone()
    }

    /// 在玩家所在的岛上用宿主接口做一件事。 / Use the host API on the player's island.
    #[track_caller]
    fn with_player<R: Send + 'static>(
        &mut self,
        what: &str,
        player: Player,
        job: impl FnOnce(Call<'_>, Handle) -> Result<R, Status> + Send + 'static,
    ) -> R {
        let handle = self.handle(player);
        let result = self.drive(what, move |core, _| {
            let client = core.players[player.index].client.as_ref()?;
            let result = core.harness.on_player(client, |call| job(call, handle));
            core.collect();
            result
        });
        match result {
            Some(Ok(result)) => result,
            Some(Err(status)) => panic!("{what}: {status}"),
            None => panic!("{what}: {} is not in the world", self.name(player)),
        }
    }

    /// 给玩家东西，写法和 `/give` 一样：`diamond_sword[custom_name="Zap"]`。放不下时测试失败。
    /// Give items, written as in `/give`: `diamond_sword[custom_name="Zap"]`. Fails the test when
    /// they do not fit.
    #[track_caller]
    pub fn give(&mut self, player: Player, item: &str, count: i32) {
        let stack = self.item(item, 1);
        let left = self.with_player(&format!("giving {item}"), player, move |call, player| {
            call.give_item(DataTarget::player(player), &stack, count, true, false)
        });
        assert_eq!(left, 0, "no room for {count} {item}");
    }

    /// 换掉背包里的一格，编号和 SDK 一样，写法和 `/give` 一样，`air` 是清空。
    /// Replace an inventory slot, numbered as in the SDK and written as in `/give`; `air` clears.
    #[track_caller]
    pub fn set_slot(&mut self, player: Player, slot: i32, item: &str, count: i32) {
        let stack = self.item(item, count);
        self.with_player(&format!("slot {slot}"), player, move |call, player| {
            call.write_slot(DataTarget::player(player), slot, &stack)
        });
    }

    /// 改游戏模式，插件会收到 `ChangeGameMode`。 / Change the game mode, telling plugins through
    /// `ChangeGameMode`.
    #[track_caller]
    pub fn set_mode(&mut self, player: Player, mode: GameMode) {
        self.with_player("the game mode", player, move |call, player| {
            call.set_game_mode(player, mode as u8)
        });
    }

    /// 设血量，0 是杀死。 / Set health; 0 kills.
    #[track_caller]
    pub fn set_health(&mut self, player: Player, health: f32) {
        self.with_player("health", player, move |call, player| {
            call.set_health(player, health)
        });
    }

    /// 设饥饿值，0 到 20。 / Set the food level, 0 to 20.
    #[track_caller]
    pub fn set_food(&mut self, player: Player, level: i32) {
        self.with_player("food", player, move |call, player| {
            let food = call.food(player)?;
            call.set_food(player, abi::Food { level, ..food })
        });
    }

    /// 设经验等级和这一级的进度（0 到 1）。 / Set the level and the progress within it, 0 to 1.
    #[track_caller]
    pub fn set_level(&mut self, player: Player, level: i32, progress: f32) {
        self.with_player("experience", player, move |call, player| {
            let now = call.experience(player)?;
            call.set_experience(
                player,
                abi::Experience {
                    level,
                    progress,
                    ..now
                },
            )
        });
    }

    /// 加药水效果，等级从 0 算。 / Add an effect; the amplifier counts from 0.
    #[track_caller]
    pub fn add_effect(&mut self, player: Player, effect: &str, ticks: i32, amplifier: u8) {
        let id = registries::mob_effect::by_name(&namespaced(effect));
        let id = id.unwrap_or_else(|| panic!("no effect is called `{effect}`"));
        self.with_player(&format!("effect {effect}"), player, move |call, player| {
            call.add_effect(
                player,
                abi::MobEffect {
                    id,
                    duration: ticks,
                    amplifier,
                    particles: 1,
                    icon: 1,
                    ..Default::default()
                },
            )
        });
    }

    /// 把玩家挪到主世界的一个位置，没加载的区块先加载，会推进到他站在那里。被插件拦下时测试失败。
    /// Move a player to a position in the overworld, loading it first, and tick until they stand
    /// there. Fails the test when a plugin refuses.
    #[track_caller]
    pub fn teleport(&mut self, player: Player, to: [f64; 3]) {
        self.dimension(Dimension::Overworld).teleport(player, to);
    }

    /// 让玩家骑上一个实体，不管离多远。照真的来要用 [`Self::interact`]。
    /// Put a player on an entity regardless of distance. [`Self::interact`] does it the real way.
    #[track_caller]
    pub fn mount(&mut self, player: Player, vehicle: &Entity) {
        let vehicle = vehicle.handle;
        self.with_player("mounting", player, move |call, player| {
            call.mount(DataTarget::player(player), Some(vehicle))
        });
    }

    /// 玩家骑着的实体。 / What the player rides.
    #[track_caller]
    pub fn vehicle(&self, player: Player) -> Option<Entity> {
        let rider = self.network_id(player.into());
        let dimension = self.core().dimension_of(player.index);
        let mut entities = self.entities_in(dimension);
        entities.retain(|entity| entity.passengers.contains(&rider));
        entities.pop()
    }

    #[track_caller]
    fn item(&self, text: &str, count: i32) -> mc_bamboo_protocol::item::ItemStack {
        let item = self.core().harness.item(text, count);
        item.unwrap_or_else(|error| panic!("`{text}` is not an item as written in /give: {error}"))
    }

    // ---- 主世界的方块和实体 / blocks and entities of the overworld ----

    /// 读取已加载的主世界方块状态，没加载时为空。 / Read an overworld block; `None` when unloaded.
    pub fn block(&self, at: [i32; 3]) -> Option<BlockState> {
        self.block_in(Dimension::Overworld, at)
    }

    /// 摆一个主世界方块，不通知邻格，必要时推进刻以加载区块。名字可以带状态：
    /// `oak_stairs[facing=east,half=top]`，没写的属性用缺省值，`minecraft:` 可以省。
    /// 在线的玩家收不到更新包；要和游戏里放方块一样，用 `world.console("setblock ..")`。
    ///
    /// Set up an overworld block without telling its neighbours, ticking to load the chunk if
    /// needed. The name may carry properties, `oak_stairs[facing=east,half=top]`; those left out
    /// take their defaults, and so may `minecraft:` be. Online players get no update packet; to
    /// place a block the way the game does, use `world.console("setblock ..")`.
    #[track_caller]
    pub fn set_block(&mut self, at: [i32; 3], name: &str) -> bool {
        self.set_block_in(Dimension::Overworld, at, name)
    }

    /// 往主世界的箱子、熔炉之类里放东西，写法和 `/give` 一样，`air` 是清空。
    /// Put items into an overworld container, written as in `/give`; `air` clears the slot.
    #[track_caller]
    pub fn put(&mut self, at: [i32; 3], slot: i32, item: &str, count: i32) {
        self.dimension(Dimension::Overworld)
            .put(at, slot, item, count);
    }

    /// 主世界的一个容器里有什么，键是格子编号。 / What an overworld container holds, by slot.
    #[track_caller]
    pub fn container(&self, at: [i32; 3]) -> BTreeMap<i32, Stack> {
        self.container_in(Dimension::Overworld, at)
    }

    /// 主世界方块实体的全部数据，和 `/data get block` 看到的一样。
    /// All data of an overworld block entity, as `/data get block` shows it.
    pub fn block_entity(&self, at: [i32; 3]) -> Option<Value> {
        self.block_entity_in(Dimension::Overworld, at)
    }

    /// 在主世界生成一个实体。 / Spawn an entity in the overworld.
    #[track_caller]
    pub fn spawn(&mut self, kind: &str, at: [f64; 3]) -> Entity {
        self.spawn_with(kind, at, "{}")
    }

    /// 生成时带上数据，写法和 `/summon` 一样：`{NoAI:1b,CustomName:"Guard"}`。
    /// Spawn with data, written as in `/summon`: `{NoAI:1b,CustomName:"Guard"}`.
    #[track_caller]
    pub fn spawn_with(&mut self, kind: &str, at: [f64; 3], data: &str) -> Entity {
        self.dimension(Dimension::Overworld)
            .spawn_with(kind, at, data)
    }

    /// 主世界里除玩家外的全部实体，按出现先后。
    /// Every overworld entity except players, in order of appearance.
    pub fn entities(&self) -> Vec<Entity> {
        self.entities_in(Dimension::Overworld)
    }

    /// 主世界里这一种实体，`minecraft:` 可以省。
    /// Overworld entities of one type; `minecraft:` may be left out.
    pub fn entities_of(&self, kind: &str) -> Vec<Entity> {
        let kind = namespaced(kind);
        let mut entities = self.entities();
        entities.retain(|entity| entity.kind == kind);
        entities
    }

    /// 这个实体现在的样子，在哪个维度都行；没了时为空。
    /// How this entity is now, in whatever dimension; `None` once it is gone.
    pub fn entity(&self, entity: &Entity) -> Option<Entity> {
        let all = [Dimension::Overworld, Dimension::Nether, Dimension::End];
        let mut found = all
            .into_iter()
            .flat_map(|dimension| self.entities_in(dimension));
        found.find(|now| now.uuid == entity.uuid)
    }

    /// 对主世界一格强制跑一次随机刻：先是方块的，再是流体的，和服务端随机刻选中这一格时一样。
    /// 生长、蔓延、树叶消失、耕地湿度、岩浆点火等事件因此可以在测试里触发。必要时加载区块。
    ///
    /// Force one random tick on an overworld cell, block first and then fluid, as when the
    /// server's random tick picks it. Growth, spread, leaf decay, moisture and lava ignition
    /// events can be driven this way. Loads the chunk when needed.
    #[track_caller]
    pub fn random_tick(&mut self, at: [i32; 3]) -> bool {
        let Some(pos) = overworld_pos(at) else {
            return false;
        };
        self.drive("a random tick", move |core, _| {
            let ticked = core.harness.random_tick(pos);
            core.collect();
            ticked
        })
    }

    /// 在主世界 `center` 引爆一次没有来源实体的方块爆炸，`power` 和 TNT 的 4、苦力怕的 3
    /// 是同一个量（0 到 127），`fire` 为真时像重生锚那样放火。`BlockExplode` 的来源句柄为零。
    ///
    /// Detonate a sourceless block explosion at an overworld `center`. `power` is on the same
    /// scale as TNT's 4 (0 to 127); `fire` sets fires like a respawn anchor. The
    /// `BlockExplode` source handle is zero.
    #[track_caller]
    pub fn explode(&mut self, [x, y, z]: [f64; 3], power: f32, fire: bool) -> bool {
        if !(power > 0.0 && power <= 127.0) || ![x, y, z].iter().all(|v| v.is_finite()) {
            return false;
        }
        if overworld_pos([x.floor() as i32, y.floor() as i32, z.floor() as i32]).is_none() {
            return false;
        }
        self.drive("an explosion", move |core, _| {
            let exploded = core.harness.explode(Vec3::new(x, y, z), power, fire);
            core.collect();
            exploded
        })
    }

    /// 给主世界一格接上或断开红石信号：`on` 为真时放红石块，为假时换回空气，都带邻格更新。
    /// 旁边的活塞在下一刻的方块事件阶段伸出或收回，`PistonMove` 在那时分发。
    ///
    /// Power or unpower an overworld cell: `on` places a redstone block, otherwise air, both
    /// with neighbour updates. An adjacent piston moves in the next tick's block event phase,
    /// when `PistonMove` is dispatched.
    #[track_caller]
    pub fn power(&mut self, at: [i32; 3], on: bool) -> bool {
        let Some(pos) = overworld_pos(at) else {
            return false;
        };
        let name = if on { "redstone_block" } else { "air" };
        let state = state(name).expect("a vanilla block");
        self.drive("a redstone change", move |core, _| {
            let placed = core.harness.place_block(pos, state);
            core.collect();
            placed
        })
    }

    fn block_in(&self, dimension: Dimension, [x, y, z]: [i32; 3]) -> Option<BlockState> {
        let harness = &self.core().harness;
        let id = harness.block_in(dimension.id(), BlockPos::new(x, y, z))?;
        let name = mc_bamboo_data::block_of_state(id)?.name;
        Some(BlockState { name, id })
    }

    #[track_caller]
    fn set_block_in(&mut self, dimension: Dimension, at: [i32; 3], name: &str) -> bool {
        let placed = state(name).and_then(|state| Ok((state, cell(dimension, at)?)));
        let (state, pos) = match placed {
            Ok(placed) => placed,
            Err(error) if self.strict => panic!("{error}"),
            Err(error) => {
                println!("block not set: {error}");
                return false;
            }
        };
        self.drive("setting a block", move |core, progress| {
            if dimension == Dimension::Overworld {
                core.harness.set_block(pos, state);
            } else {
                core.load(progress, dimension, pos);
                core.harness.put_block(dimension.id(), pos, state);
            }
            core.collect();
        });
        true
    }

    #[track_caller]
    fn container_in(&self, dimension: Dimension, at: [i32; 3]) -> BTreeMap<i32, Stack> {
        const LARGEST: i32 = 54;
        let pos = cell(dimension, at).unwrap_or_else(|error| panic!("{error}"));
        let target = DataTarget::block_entity(dimension.handle(), position(pos));
        let harness = &mut self.core_mut().harness;
        let items = harness.on_block(dimension.id(), pos, |call| {
            call.copy_slot(target, 0)?;
            let read = |slot| Some((slot, call.copy_slot(target, slot).ok()?));
            Ok::<_, Status>((0..LARGEST).filter_map(read).collect::<Vec<_>>())
        });
        let items = match items {
            Some(Ok(items)) => items,
            Some(Err(status)) => panic!("no container at {at:?}: {status}"),
            None => panic!("{at:?} is not loaded"),
        };
        items
            .into_iter()
            .filter_map(|(slot, item)| Some((slot, Stack::read(harness, &item)?)))
            .collect()
    }

    fn block_entity_in(&self, dimension: Dimension, at: [i32; 3]) -> Option<Value> {
        let pos = cell(dimension, at).ok()?;
        let tag = self.core().harness.block_entity(dimension.id(), pos)?;
        let value = tag_to_json(&tag);
        tag.release();
        Some(value)
    }

    fn entities_in(&self, dimension: Dimension) -> Vec<Entity> {
        let rows = self.core().harness.entities(dimension.id());
        rows.into_iter().map(Entity::from_row).collect()
    }
}

impl DimensionView<'_> {
    /// 见 [`World::block`]。 / See [`World::block`].
    pub fn block(&self, at: [i32; 3]) -> Option<BlockState> {
        self.world.block_in(self.dimension, at)
    }

    /// 见 [`World::set_block`]。 / See [`World::set_block`].
    #[track_caller]
    pub fn set_block(&mut self, at: [i32; 3], name: &str) {
        self.world.set_block_in(self.dimension, at, name);
    }

    /// 见 [`World::put`]。 / See [`World::put`].
    #[track_caller]
    pub fn put(&mut self, at: [i32; 3], slot: i32, item: &str, count: i32) {
        let dimension = self.dimension;
        let pos = cell(dimension, at).unwrap_or_else(|error| panic!("{error}"));
        let stack = self.world.item(item, count);
        let target = DataTarget::block_entity(dimension.handle(), position(pos));
        let done = self.world.drive("filling a container", move |core, _| {
            let write = |call: Call<'_>| call.write_slot(target, slot, &stack);
            core.harness.on_block(dimension.id(), pos, write)
        });
        match done {
            Some(Ok(())) => {}
            Some(Err(status)) => panic!("cannot put {item} into slot {slot} at {at:?}: {status}"),
            None => panic!("{at:?} is not loaded"),
        }
    }

    /// 见 [`World::container`]。 / See [`World::container`].
    #[track_caller]
    pub fn container(&self, at: [i32; 3]) -> BTreeMap<i32, Stack> {
        self.world.container_in(self.dimension, at)
    }

    /// 见 [`World::block_entity`]。 / See [`World::block_entity`].
    pub fn block_entity(&self, at: [i32; 3]) -> Option<Value> {
        self.world.block_entity_in(self.dimension, at)
    }

    /// 见 [`World::entities`]。 / See [`World::entities`].
    pub fn entities(&self) -> Vec<Entity> {
        self.world.entities_in(self.dimension)
    }

    /// 见 [`World::spawn`]。 / See [`World::spawn`].
    #[track_caller]
    pub fn spawn(&mut self, kind: &str, at: [f64; 3]) -> Entity {
        self.spawn_with(kind, at, "{}")
    }

    /// 见 [`World::spawn_with`]。 / See [`World::spawn_with`].
    #[track_caller]
    pub fn spawn_with(&mut self, kind: &str, [x, y, z]: [f64; 3], data: &str) -> Entity {
        let dimension = self.dimension;
        let id = registries::entity_type::by_name(&namespaced(kind));
        let id = id.unwrap_or_else(|| panic!("no entity is called `{kind}`"));
        let data = mc_bamboo_nbt::parse_snbt_compound(data)
            .unwrap_or_else(|error| panic!("`{data}` is not entity data: {error:?}"));
        let pos = cell(dimension, [x, y, z].map(|v| v.floor() as i32))
            .unwrap_or_else(|error| panic!("{error}"));
        let at = abi::Location {
            dimension: dimension.handle(),
            x,
            y,
            z,
        };
        let spawned = self
            .world
            .drive("spawning an entity", move |core, progress| {
                core.load(progress, dimension, pos);
                let spawn =
                    |call: Call<'_>| call.spawn_entity_data(id, at, 0.0, 0.0, Tag::Compound(data));
                let result = core.harness.on_block(dimension.id(), pos, spawn);
                core.collect();
                result
            });
        let handle = match spawned {
            Some(Ok(handle)) => handle,
            Some(Err(status)) => panic!("cannot spawn {kind}: {status}"),
            None => panic!("the chunk to spawn {kind} in did not load"),
        };
        let mut entities = self.entities().into_iter();
        entities
            .find(|entity| entity.handle == handle)
            .unwrap_or_else(|| panic!("{kind} was gone as soon as it spawned"))
    }

    /// 见 [`World::teleport`]；从别的维度过来也行。
    /// See [`World::teleport`]; coming from another dimension works too.
    #[track_caller]
    pub fn teleport(&mut self, player: Player, to: [f64; 3]) {
        let (dimension, world) = (self.dimension, &mut *self.world);
        let name = world.name(player);
        let pos = cell(dimension, to.map(|v| v.floor() as i32));
        let pos = pos.unwrap_or_else(|error| panic!("{error}"));
        world.drive("loading the destination", move |core, progress| {
            core.load(progress, dimension, pos);
        });
        let [x, y, z] = to;
        let key = dimension.id().key();
        let said = world.console(&format!("execute in {key} run tp {name} {x} {y} {z}"));
        for _ in 0..LOAD_PATIENCE {
            let near = |at: [f64; 3]| (0..3).all(|i| (at[i] - to[i]).abs() < 1.0);
            let there = world.core().dimension_of(player.index) == dimension;
            if there && world.position(player).is_some_and(near) {
                // 客户端确认以后才能动。 / Moving works once the client has confirmed.
                world.tick(1);
                return;
            }
            world.tick(1);
        }
        panic!(
            "{name} did not arrive at {to:?}, now at {:?}; the console said {said:?}{}",
            world.position(player),
            world.trouble()
        );
    }
}

impl Core {
    /// 加载一格所在的区块并留住。 / Load a cell's chunk and keep it.
    pub(crate) fn load(&mut self, progress: &Progress, dimension: Dimension, pos: BlockPos) {
        for _ in 0..LOAD_PATIENCE {
            if self.harness.load(dimension.id(), pos.chunk()) {
                return;
            }
            self.tick();
            progress.step();
            std::thread::yield_now();
        }
    }
}

fn position(pos: BlockPos) -> abi::BlockPos {
    abi::BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    }
}

/// 照 `stone` 或 `oak_log[axis=x]` 找方块状态。 / Find a state from `stone` or `oak_log[axis=x]`.
fn state(name: &str) -> Result<u32, String> {
    mc_bamboo_plugin::parse_state(name)
        .map(|state| state as u32)
        .map_err(|_| format!("`{name}` is no block state; write it like `oak_log[axis=x]`"))
}

fn cell(dimension: Dimension, at: [i32; 3]) -> Result<BlockPos, String> {
    let inside = match dimension {
        Dimension::Overworld => overworld_pos(at),
        Dimension::Nether | Dimension::End => {
            overworld_pos(at).filter(|pos| (0..256).contains(&pos.y))
        }
    };
    inside.ok_or_else(|| format!("{at:?} is outside the {dimension:?}"))
}

/// 官方的状态拼成监听器看到的那段 JSON，问完再读回来。字段和连接层的一样。
/// Build the JSON listeners see, ask them, and read it back. The fields match the connection
/// layer's.
fn ping(core: &mut Core, progress: &Progress, hooks: Option<HookTable>) -> Option<Listing> {
    let online = core.harness.online();
    let sample: Vec<_> = online
        .iter()
        .take(12)
        .map(|(uuid, name)| json!({ "id": uuid.to_string(), "name": name }))
        .collect();
    let (motd, max) = ("A Minecraft Server", core.harness.max_players());
    let listing = json!({
        "motd": motd,
        "description": motd,
        "online": online.len(),
        "max": max,
        "sample": sample,
        "version": version::GAME_VERSION,
        "protocol": version::PROTOCOL_VERSION,
        "client_protocol": version::PROTOCOL_VERSION,
        "host": "play.example.com",
        "address": "127.0.0.1",
    });
    let answer = match hooks.filter(|hooks| hooks.listens(abi::SERVER_LIST_PING)) {
        Some(hooks) => core.aside(progress, move || {
            hooks.server_list(listing.to_string(), &merge, &Lease::default())
        })?,
        None => listing.to_string(),
    };
    let answer: Value = serde_json::from_str(&answer).ok()?;
    let number = |key: &str| answer[key].as_i64().unwrap_or_default() as i32;
    let names = answer["sample"].as_array().into_iter().flatten();
    Some(Listing {
        motd: Text::new(answer["description"].clone()),
        online: number("online"),
        max: number("max"),
        sample: names
            .filter_map(|player| player["name"].as_str().map(str::to_owned))
            .collect(),
        version: answer["version"].as_str().unwrap_or_default().to_owned(),
    })
}

/// 收下监听器写回的一份，规则和连接层的一样：缺的和 `null` 不改，一项不合格整份不收。
/// Take in what a listener wrote back by the connection layer's rules: missing and `null` fields
/// stay, one bad field refuses it all.
fn merge(shown: &str, current: &str, reply: &str) -> Option<String> {
    let shown: Value = serde_json::from_str(shown).ok()?;
    let mut merged: Value = serde_json::from_str(current).ok()?;
    let reply: Value = serde_json::from_str(reply).ok()?;
    let given = |key: &str| reply.get(key).filter(|value| !value.is_null());
    // 两种写法指的是同一行字，改了哪一样算哪一样。
    // Two ways to write the same line; the changed one counts.
    let description = given("description").filter(|new| **new != shown["description"]);
    let motd = given("motd").filter(|new| **new != shown["motd"]);
    if let Some(text) = description
        .cloned()
        .or_else(|| Some(json!({ "text": motd?.as_str()? })))
    {
        let tag = crate::wire::tag(&text);
        let valid = mc_bamboo_protocol::components::text::checked_component(&tag).is_some();
        tag.release();
        if !valid {
            return None;
        }
        merged["motd"] = Value::String(crate::wire::plain(&text));
        merged["description"] = text;
    }
    for key in ["online", "max"] {
        if let Some(value) = given(key) {
            merged[key] = json!(u32::try_from(value.as_i64()?).ok()?);
        }
    }
    if let Some(sample) = given("sample") {
        for player in sample.as_array()? {
            Uuid::parse_str(player["id"].as_str()?).ok()?;
            player["name"].as_str()?;
        }
        merged["sample"] = sample.clone();
    }
    if let Some(version) = given("version") {
        merged["version"] = json!(version.as_str()?);
    }
    if let Some(protocol) = given("protocol") {
        merged["protocol"] = json!(protocol.as_i64()?);
    }
    if let Some(icon) = given("favicon") {
        merged["favicon"] = json!(icon.as_str()?);
    }
    Some(merged.to_string())
}
