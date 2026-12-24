//! 教程「你的代码会在哪条线程上跑」里的两张表和几条保证，跑一遍核对。
//! Runs what the tutorial says about threads: both of its tables and its guarantees.
use bamboo_plugin::{
    Api, Event, EventData, IslandLocal, PermissionPlayer, Plugin, Registrar, Slot, Status, Tag,
    Trade, Window, abi,
};
use bamboo_plugin_test::{Click, Face, Mode, Player, World};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    thread::ThreadId,
    time::Duration,
};

type Table = BTreeMap<String, BTreeSet<String>>;
/// 回调 → 「能碰到什么 @ 哪条线程」。 / Callback to what it reaches and the thread it is on.
static PLACES: Mutex<Table> = Mutex::new(BTreeMap::new());
/// 宿主函数 → 它返回之前进来过的回调。 / Host function to the callbacks that ran inside it.
static INSIDE: Mutex<Table> = Mutex::new(BTreeMap::new());
/// 正在跑的回调：玩家 → 线程和层数。 / Running callbacks: player to thread and depth.
static BUSY: Mutex<Option<HashMap<u64, (ThreadId, u32)>>> = Mutex::new(None);
static OVERLAPS: AtomicUsize = AtomicUsize::new(0);
static RUNNING: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);
/// 主控线程：测试里就是调用 `tick` 的那条。 / The main thread: here, the one calling `tick`.
static MAIN: Mutex<Option<ThreadId>> = Mutex::new(None);
/// 每个玩家最后一次的包序。 / The last sequence number each player sent.
static ORDER: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// 每个事件多待一会儿，重叠了就看得见。 / Lingers in every event so that overlaps show.
static LINGER: AtomicBool = AtomicBool::new(false);

const SCORE: IslandLocal<i64> = IslandLocal::new(1);
/// 合岛时插件自己并的。 / Combined by the plugin when islands merge.
const JOINED: IslandLocal<i64> = IslandLocal::new(2);

thread_local! {
    static CALLING: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// 一次回调。析构时记下它结束了。 / One callback, which ends when this drops.
struct Entered(u64);
impl Entered {
    fn new(api: Api, callback: &str, player: u64) -> Self {
        let thread = std::thread::current();
        let name = if Some(thread.id()) == *MAIN.lock().unwrap() {
            "bamboo-world".to_owned()
        } else {
            let name = thread.name().unwrap_or("?");
            format!("{}*", name.trim_end_matches(|c: char| c.is_ascii_digit()))
        };
        let reach = match api.context_kind() {
            Ok(abi::CONTEXT_GLOBAL) => "全局",
            Ok(abi::CONTEXT_ISLAND) => "本岛",
            Ok(abi::CONTEXT_WORLD) => "全世界",
            Ok(abi::CONTEXT_SUBJECT) => "这个玩家",
            Ok(abi::CONTEXT_ENTITY) => "这个实体",
            Ok(abi::CONTEXT_BLOCKS) => "本岛方块，只读",
            Ok(abi::CONTEXT_PLACING) => "这次放置",
            _ => "都碰不到",
        };
        let place = format!("{reach} @ {name}");
        let mut places = PLACES.lock().unwrap();
        places.entry(callback.to_owned()).or_default().insert(place);
        drop(places);
        if let Some(function) = CALLING.get() {
            let mut inside = INSIDE.lock().unwrap();
            let seen = inside.entry(function.to_owned()).or_default();
            seen.insert(callback.to_owned());
        }
        MOST.fetch_max(RUNNING.fetch_add(1, SeqCst) + 1, SeqCst);
        if player != 0 {
            let me = thread.id();
            let mut busy = BUSY.lock().unwrap();
            let all = busy.get_or_insert_with(HashMap::new);
            let (owner, depth) = all.entry(player).or_insert((me, 0));
            if *depth > 0 && *owner != me {
                OVERLAPS.fetch_add(1, SeqCst);
            }
            (*owner, *depth) = (me, *depth + 1);
        }
        Self(player)
    }
}
impl Drop for Entered {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, SeqCst);
        let mut busy = BUSY.lock().unwrap();
        if self.0 != 0
            && let Some((_, depth)) = busy.as_mut().and_then(|all| all.get_mut(&self.0))
        {
            *depth -= 1;
        }
    }
}

/// 调一个宿主函数，期间进来的回调都记在它名下。
/// Calls one host function and files every callback that runs meanwhile under its name.
fn during<T>(
    function: &'static str,
    call: impl FnOnce() -> Result<T, Status>,
) -> Result<T, Status> {
    let outer = CALLING.replace(Some(function));
    let result = call();
    CALLING.set(outer);
    result
}

struct Watch(Api);
impl Watch {
    /// 会在返回之前触发回调的宿主函数，每个都真的触发一遍。
    /// Every host function that runs callbacks before it returns, made to do so.
    fn calls(&self, player: u64) -> Result<(), Status> {
        let api = self.0;
        let me = api.player(player)?;
        let dim = me.dimension;
        let (x, z) = (me.x.floor() as i32, me.z.floor() as i32);
        let at = |dx: i32, dy: i32, dz: i32| abi::BlockPos {
            x: x + dx,
            y: -60 + dy,
            z: z + dz,
        };
        let spot = |dx: f64| abi::Location {
            dimension: dim,
            x: me.x + dx,
            y: -60.,
            z: me.z + 2.,
        };
        let kind = |name: &str| api.registry_id(abi::REGISTRY_ENTITY_TYPE, name);
        let write = |pos, state: &str| {
            let state = api.parse_state(state)?;
            during("write_block", || api.write_block(dim, pos, state))
        };

        during("has_permission", || {
            api.has_permission(player, "watch.node")
        })?;
        let answer = during("call_service", || api.call_service("watch.echo", 1, "hi"))?;
        assert_eq!(answer, "hi");

        let zombie = during("spawn_entity", || {
            api.spawn_entity(kind("minecraft:zombie")?, spot(3.))
        })?;
        let boat = api.spawn_entity(kind("minecraft:oak_boat")?, spot(5.))?;
        during("ride_entity", || api.ride_entity(zombie, boat))?;
        during("set_entity_target", || {
            api.set_entity_target(zombie, me.uuid)
        })?;
        during("clear_entity_target", || api.clear_entity_target(zombie))?;
        during("remove_entity", || api.remove_entity(boat))?;
        during("set_entity_health", || api.set_entity_health(zombie, 0.))?;
        // 牛死了掉肉。 / A cow that dies drops beef.
        let cow = api.spawn_entity(kind("minecraft:cow")?, spot(3.))?;
        during("set_entity_health", || api.set_entity_health(cow, 0.))?;

        let cow = during("spawn_entity_data", || {
            api.spawn_entity_data(
                kind("minecraft:cow")?,
                spot(3.),
                0.,
                0.,
                &Tag::Compound(Vec::new()),
            )
        })?;
        let cart = api.spawn_entity(kind("minecraft:minecart")?, spot(5.))?;
        let rider = abi::DataTarget::entity(cow);
        during("mount", || api.mount(rider, Some(cart)))?;
        during("mount", || api.mount(rider, None))?;
        api.remove_entity(cart)?;
        let hit = |target, amount| {
            let spec = abi::DamageSpec {
                damage_type: api
                    .registry_id(abi::REGISTRY_DAMAGE_TYPE, "minecraft:player_attack")?,
                attacker: player,
                flags: abi::DAMAGE_IGNORE_COOLDOWN,
                ..Default::default()
            };
            during("damage", || api.damage(target, amount, spec))
        };
        hit(rider, 1.)?;
        hit(rider, 100.)?;
        // 旁边有监守者和幽匿感测体在听。 / A warden and a sculk sensor listen nearby.
        let warden = api.spawn_entity(kind("minecraft:warden")?, spot(2.))?;
        write(at(4, 0, 4), "minecraft:sculk_sensor")?;
        // 拆掉火把下面的方块，火把掉下来。 / A torch falls once its support is gone.
        write(at(2, 0, 0), "minecraft:stone")?;
        write(at(2, 1, 0), "minecraft:torch")?;
        write(at(2, 0, 0), "minecraft:air")?;
        // 岩浆碰水变成石头。 / Lava meets water and turns to stone.
        write(at(-3, 0, 0), "minecraft:water")?;
        write(at(-2, 0, 0), "minecraft:lava")?;
        write(at(-3, 0, 2), "minecraft:lava")?;
        write(at(-2, 0, 2), "minecraft:water")?;
        // 换掉装着东西的箱子。 / Replace a chest that holds something.
        write(at(0, 0, 3), "minecraft:chest")?;
        let stone = api.registry_id(abi::REGISTRY_ITEM, "minecraft:stone")?;
        let stack = abi::Item {
            id: stone,
            count: 3,
        };
        during("set_container_slot", || {
            api.set_container_slot(dim, at(0, 0, 3), 0, stack)
        })?;
        let data = api.read_block_entity(dim, at(0, 0, 3))?;
        during("write_block_entity", || {
            api.write_block_entity(dim, at(0, 0, 3), &data)
        })?;
        write(at(0, 0, 3), "minecraft:air")?;
        let boat = api.spawn_entity(kind("minecraft:oak_boat")?, spot(5.))?;
        let cow = api.spawn_entity(kind("minecraft:cow")?, spot(3.))?;
        during("ride_entity", || api.ride_entity(cow, boat))?;
        during("remove_entity", || api.remove_entity(boat))?;
        during("set_entity_health", || api.set_entity_health(cow, 0.))?;

        during("set_food", || {
            api.set_food(
                player,
                abi::Food {
                    level: 9,
                    saturation: 0.,
                },
            )
        })?;
        during("set_experience", || {
            api.set_experience(
                player,
                abi::Experience {
                    level: 4,
                    total: 40,
                    progress: 0.,
                },
            )
        })?;
        let speed = api.registry_id(abi::REGISTRY_EFFECT, "minecraft:speed")?;
        during("add_effect", || {
            api.add_effect(
                player,
                abi::MobEffect {
                    id: speed,
                    duration: 200,
                    ..Default::default()
                },
            )
        })?;
        during("remove_effect", || api.remove_effect(player, speed))?;
        during("open_chest", || {
            api.open_chest(player, "chest", &[None; 9], 1)
        })?;
        during("open_chest", || {
            api.open_chest(player, "again", &[None; 9], 1)
        })?;
        during("set_entity_velocity", || {
            api.set_entity_velocity(
                player,
                abi::Velocity {
                    x: 0.,
                    y: 0.1,
                    z: 0.,
                },
            )
        })?;
        during("set_inventory_slot", || {
            api.set_inventory_slot(player, 0, stack)
        })?;
        during("set_held_slot", || api.set_held_slot(player, 3))?;
        let bed = abi::SpawnPoint {
            at: spot(0.),
            ..Default::default()
        };
        during("set_player_spawn", || {
            api.set_player_spawn(player, Some(bed), true)
        })?;
        // 存和还都先关掉开着的窗口。 / Capturing and restoring both close an open window first.
        let parts = abi::PART_INVENTORY | abi::PART_GAME_MODE;
        api.open_chest(player, "capture", &[None; 9], 1)?;
        let saved = during("capture_player", || api.capture_player(player, parts))?;
        api.set_game_mode(player, 1)?;
        api.open_chest(player, "restore", &[None; 9], 1)?;
        during("restore_player", || {
            api.restore_player(player, &saved, parts, 30)
        })?;
        during("set_game_mode", || api.set_game_mode(player, 1))?;
        during("set_game_mode", || api.set_game_mode(player, 0))?;
        self.stacks(player, dim, at(0, 0, 5), spot(4.))?;
        self.edits(dim, at(4, 0, -3), spot(4.))?;
        let up = abi::Velocity {
            y: 0.1,
            ..Default::default()
        };
        let person = abi::DataTarget::player(player);
        during("push", || api.push(person, up))?;
        hit(person, 1.)?;
        during("set_health", || api.set_health(player, 0.))?;
        api.run_on_player(me.uuid, 1, 31)?;
        api.remove_entity(warden)
    }
    /// 物品、窗口和商人。 / Items, windows and merchants.
    fn stacks(
        &self,
        player: u64,
        dim: u64,
        pos: abi::BlockPos,
        spot: abi::Location,
    ) -> Result<(), Status> {
        let api = self.0;
        let person = abi::DataTarget::player(player);
        let item = |name: &str, count| {
            let id = api.registry_id(abi::REGISTRY_ITEM, name)?;
            api.new_item(id, count)
        };
        let gems = item("minecraft:diamond", 3)?;
        api.write_block(dim, pos, api.parse_state("minecraft:chest")?)?;
        let chest = abi::DataTarget::block_entity(dim, pos);
        for target in [chest, person] {
            during("give_item", || api.give_item(target, gems, 3, 0))?;
            during("take_items", || api.take_items(target, gems, 3, 0))?;
        }
        during("drop_item", || api.drop_item(spot, gems, None, None))?;
        during("give_experience", || api.give_experience(player, 5))?;
        api.write_slot(person, 1, item("minecraft:diamond_pickaxe", 1)?)?;
        during("damage_item", || api.damage_item(player, 1, 1))?;
        api.write_slot(person, 1, item("minecraft:diamond_pickaxe", 1)?)?;
        during("damage_item", || api.damage_item(player, 1, 9_999))?;
        // 第二次开先关掉第一个。 / Opening the second closes the first.
        let window = Window {
            title: "\"w\"",
            kind: abi::WINDOW_HOPPER,
            flags: 0,
            slots: &[Slot::EMPTY; 5],
            user: 1,
        };
        for _ in 0..2 {
            during("open_window", || api.open_window(player, window))?;
        }
        let trade = Trade {
            first: gems,
            second: None,
            result: gems,
            max_uses: 1,
            experience: 0,
        };
        for _ in 0..2 {
            during("open_merchant", || {
                api.open_merchant(player, "\"m\"", &[trade], 1)
            })?;
        }
        during("open_window", || api.open_window(player, window))?;
        during("close_window", || api.close_window(player, None))?;
        api.open_chest(player, "close", &[None; 9], 1)?;
        during("close_window", || api.close_window(player, None))
    }
    /// 批量写方块和当场放结构。 / Bulk block writes and structures placed at once.
    fn edits(&self, dim: u64, base: abi::BlockPos, cow: abi::Location) -> Result<(), Status> {
        let api = self.0;
        let at = |dx: i32, dy: i32| abi::BlockPos {
            x: base.x + dx,
            y: base.y + dy,
            z: base.z,
        };
        let cell = |pos: abi::BlockPos| abi::Area {
            dimension: dim,
            min: pos,
            max: abi::BlockPos {
                x: pos.x + 1,
                y: pos.y + 1,
                z: pos.z + 1,
            },
        };
        let all = abi::EDIT_ALL;
        let write = |name, pos, state| match name {
            "fill_blocks" => api.fill_blocks(cell(pos), state, &[], all),
            "write_area" => api.write_area(cell(pos), &[state], all),
            _ => {
                let cells = [abi::BlockWrite {
                    pos,
                    state,
                    ..Default::default()
                }];
                api.write_blocks(dim, &cells, all)
            }
        };
        for name in ["fill_blocks", "write_area", "write_blocks"] {
            // 火把掉下来，岩浆碰水变石头。 / A torch falls, then lava meets water.
            for (pos, state) in [
                (at(0, 0), "stone"),
                (at(0, 1), "torch"),
                (at(0, 0), "air"),
                (at(2, 0), "water"),
                (at(1, 0), "lava"),
                (at(2, 0), "air"),
                (at(1, 0), "air"),
            ] {
                let state = api.parse_state(state)?;
                during(name, || write(name, pos, state))?;
            }
        }
        // 模板里有一头牛和一支火把，放第二次时清掉第一次放的牛。
        // The structure holds a cow and a torch; the second placement clears the first one's cow.
        let kind = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?;
        api.spawn_entity(kind, cow)?;
        let (x, y, z) = (
            cow.x.floor() as i32,
            cow.y.floor() as i32,
            cow.z.floor() as i32,
        );
        let area = abi::Area {
            dimension: dim,
            min: abi::BlockPos { x, y, z },
            max: abi::BlockPos {
                x: x + 1,
                y: y + 2,
                z: z + 1,
            },
        };
        let structure = api.capture_structure(area, true)?;
        let spec = abi::PlaceSpec {
            dimension: dim,
            at: area.min,
            edit: all,
            flags: abi::PLACE_NOW | abi::PLACE_ENTITIES | abi::PLACE_CLEAR_ENTITIES,
            ..Default::default()
        };
        for _ in 0..2 {
            during("place_structure", || {
                api.place_structure(structure, spec, 0)
            })?;
        }
        api.free_structure(structure)
    }
    fn tasks(&self, player: u64) -> Result<(), Status> {
        let api = self.0;
        let me = api.player(player)?;
        let (cx, cz) = (me.x.floor() as i32 >> 4, me.z.floor() as i32 >> 4);
        api.run_global(1, 1)?;
        api.run_exclusive(1, 2)?;
        api.run_on_player(me.uuid, 1, 3)?;
        api.run_at(me.dimension, cx, cz, 1, 4)?;
        // 没有载入的地方。 / A place that is not loaded.
        api.run_at(me.dimension, 500_000, 0, 1, 5)?;
        let zombie = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?;
        let here = abi::Location {
            dimension: me.dimension,
            x: me.x + 3.,
            y: me.y,
            z: me.z,
        };
        api.when_loaded(me.dimension, cx, cz, 0, 200, 13)?;
        api.read_chunk(me.dimension, cx, cz, 0, 15)?;
        api.regenerate_chunk(me.dimension, 3_000, 0, 16)?;
        api.open_player(me.uuid, 17)?;
        api.run_together(&[me.uuid], 1, 14)?;
        let ahead = me.x.floor() as i32 + 2;
        let gate = abi::Area {
            dimension: me.dimension,
            min: abi::BlockPos {
                x: ahead,
                y: -64,
                z: -1000,
            },
            max: abi::BlockPos {
                x: ahead + 1,
                y: 320,
                z: 1000,
            },
        };
        api.watch_region(gate, abi::WATCH_CROSSING, 0)?;
        let cow = api.spawn_entity(zombie, here)?;
        let corner = abi::BlockPos {
            x: here.x as i32,
            y: here.y as i32 + 3,
            z: here.z as i32,
        };
        let one = abi::Area {
            dimension: me.dimension,
            min: corner,
            max: abi::BlockPos {
                x: corner.x + 1,
                y: corner.y + 1,
                z: corner.z + 1,
            },
        };
        let spec = abi::PlaceSpec {
            dimension: me.dimension,
            at: corner,
            ..Default::default()
        };
        api.place_structure(api.capture_structure(one, false)?, spec, 12)?;
        api.run_on_entity(api.entity_subject(cow)?.uuid, 1, 7)?;
        api.teleport(abi::DataTarget::entity(cow), here, 0., 0., 0, 11)?;
        api.run_async(6)
    }
    /// 一个跟着玩家、一个留在区块上的周期任务。 / Repeating tasks: one per player, one per chunk.
    fn plan(&self, player: u64) -> Result<(), Status> {
        let me = self.0.player(player)?;
        let plan = abi::TaskPlan {
            kind: abi::TASK_CHUNK,
            dimension: me.dimension,
            chunk_x: me.x.floor() as i32 >> 4,
            chunk_z: me.z.floor() as i32 >> 4,
            delay: 10,
            period: 10,
            ..Default::default()
        };
        self.0.schedule(plan, 20)?;
        let plan = abi::TaskPlan {
            kind: abi::TASK_PLAYER,
            uuid: me.uuid,
            ..plan
        };
        self.0.schedule(plan, 21).map(drop)
    }
}
impl Plugin for Watch {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in 0..abi::EVENT_COUNT as u16 {
            // 这几种在自己的线程上，由服务端的测试和实测核对。
            // These have their own threads and are checked against a real server.
            if !matches!(
                kind,
                abi::PRE_LOGIN | abi::LOGIN_VERDICT | abi::SERVER_LIST_PING
            ) {
                reg.event(kind, abi::NORMAL, false, 0)?;
            }
        }
        reg.watch_blocks((2 << abi::CAUSE_COMMAND) - 2)?;
        reg.command("go", 0, 0)?;
        reg.permission_provider(0)?;
        reg.on_islands_merged(2, 0)?;
        reg.api().provide_call("watch.echo", 1, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        drop(Entered::new(self.0, "on_enable", 0));
        Status::OK
    }
    fn on_disable(&self) -> Status {
        drop(Entered::new(self.0, "on_disable", 0));
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let text = format!("{:?}", event.data);
        let name = text.split([' ', '(']).next().unwrap();
        let _in = Entered::new(self.0, name, event.player);
        if let EventData::Chat(text) = event.data
            && let Ok(sequence) = text.parse()
        {
            ORDER.lock().unwrap().push((event.player, sequence));
        }
        if LINGER.load(SeqCst) {
            std::thread::sleep(Duration::from_micros(200));
        }
        Ok(())
    }
    fn on_service_call(&self, _: &str, request: &str, _: u64) -> Result<String, Status> {
        drop(Entered::new(self.0, "on_service_call", 0));
        Ok(request.to_owned())
    }
    fn on_permission(&self, who: PermissionPlayer<'_>, _: &str, _: u64) -> Result<bool, Status> {
        drop(Entered::new(self.0, "on_permission", who.player));
        Ok(true)
    }
    fn on_command(&self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        let _in = Entered::new(self.0, "on_command", player);
        let api = self.0;
        let (verb, number) = args.split_once(' ').unwrap_or((args, "0"));
        let number: i64 = number.parse().unwrap();
        match verb {
            "calls" => self.calls(player),
            "tasks" => self.tasks(player),
            "open" => api.open_player(api.find_player("P2")?.uuid, 18),
            "plan" => self.plan(player),
            "set" => {
                JOINED.set(api, &number)?;
                SCORE.set(api, &number)
            }
            "get" => {
                let score = SCORE.get(api)?;
                let joined = JOINED.get(api)?;
                let mut log = LOG.lock().unwrap();
                log.extend([format!("read {score}"), format!("joined {joined}")]);
                Ok(())
            }
            "bridge" => {
                let dim = api.player(player)?.dimension;
                api.acquire_chunk_ticket_at(dim, 13, 0, 13, abi::TICKET_LOAD, false)?;
                Ok(())
            }
            "tp" => {
                let mut at = api.player(player)?;
                at.x = number as f64;
                let there = abi::Location {
                    dimension: at.dimension,
                    x: at.x,
                    y: at.y,
                    z: at.z,
                };
                api.request_teleport(player, there, 0., 0., 10)
            }
            _ => {
                ORDER.lock().unwrap().push((player, number as u64));
                Ok(())
            }
        }
    }
    fn on_task(&self, player: u64, user: u64) -> Result<(), Status> {
        let name = match user {
            1 => "run_global",
            2 => "run_exclusive",
            3 => "run_on_player",
            4 => "run_at",
            6 => "run_async",
            7 => "run_on_entity",
            10 => "request_teleport",
            11 => "teleport",
            12 => "place_structure",
            13 => "when_loaded",
            14 => "run_together",
            16 => "regenerate_chunk",
            17 | 18 => "open_player",
            30 => "restore_player",
            31 => "run_on_player",
            20 | 21 => "schedule",
            _ => panic!("task {user}"),
        };
        // 存档句柄不是玩家，不参加「同一个玩家不重叠」。 / The handle of a save is not a player.
        let who = if name == "open_player" { 0 } else { player };
        let _in = Entered::new(self.0, name, who);
        if matches!(user, 17 | 18) {
            self.0.close_player(player, true)?;
        }
        if user == 31 {
            during("respawn", || self.0.respawn(player, None))?;
        }
        if matches!(user, 20 | 21) {
            LOG.lock()
                .unwrap()
                .push(format!("task {user} {}", SCORE.get(self.0)?));
        }
        Ok(())
    }
    fn on_islands_merged(
        &self,
        _: u64,
        kept: &str,
        dropped: &str,
        _: u64,
    ) -> Result<String, Status> {
        drop(Entered::new(self.0, "on_islands_merged", 0));
        let value = |text: &str| text.parse::<i64>().map_err(|_| Status::INVALID);
        Ok((value(kept)? + value(dropped)?).to_string())
    }
    fn on_chunk(&self, _: Option<bamboo_plugin::ChunkCopy<'_>>, _: u64) -> Result<(), Status> {
        drop(Entered::new(self.0, "on_chunk", 0));
        Ok(())
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        drop(Entered::new(self.0, "on_retired", 0));
        LOG.lock().unwrap().push(format!("retired {user}"));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Watch, static_when = test);

fn open(mode: Mode, root: &Path) -> World {
    *MAIN.lock().unwrap() = Some(std::thread::current().id());
    let mut b = World::builder().mode(mode);
    unsafe { b.register("watch", root, bamboo_plugin_v1) };
    b.build().unwrap()
}
fn go(w: &mut World, player: Player, step: &str) {
    let sent = w.command(player, &format!("watch:go {step}"));
    assert!(sent, "{step}: {:?}", w.take_output(player));
}
fn dump(title: &str, table: &Table) {
    if std::env::var_os("BAMBOO_THREADS_DUMP").is_some() {
        for (name, seen) in table {
            println!("{title} {name} {seen:?}");
        }
    }
}

/// 一个静态登记的插件同一时间只能在一个世界里，所以全放进一个测试。
/// One statically registered plugin lives in one world at a time, hence a single test.
#[test]
fn the_tutorial_tells_the_truth_about_threads() {
    let root = tempfile::tempdir().unwrap();
    where_callbacks_run(root.path());
    one_player_never_overlaps(root.path());
    merging_keeps_one_side(root.path());
    merging_asks_the_plugin(root.path());

    let (places, inside) = (PLACES.lock().unwrap(), INSIDE.lock().unwrap());
    dump("PLACE", &places);
    dump("INSIDE", &inside);
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plugin-guide.md");
    let Ok(docs) = std::fs::read_to_string(docs) else {
        // 打包出去的 SDK 不带这份文档。 / The exported SDK does not carry this document.
        return;
    };
    let mut wrong = Vec::new();

    let told = table(&docs, "### 每种回调在哪条线程");
    for (callback, seen) in &*places {
        let Some(row) = told.get(callback) else {
            wrong.push(format!("{callback} is not in the table: {seen:?}"));
            continue;
        };
        for place in seen {
            if row[0] == "和调用方一样" && row[1] == row[0] {
                continue;
            }
            let (reach, thread) = place.split_once(" @ ").unwrap();
            if row[0].split('或').all(|told| told != reach)
                || !row[1].contains(&format!("`{thread}`"))
            {
                wrong.push(format!("{callback} ran as {place}, the table says {row:?}"));
            }
        }
    }
    // 事件看运气，任务和生命周期回调一个都不能少。
    // Events depend on luck; no task or lifecycle callback may be missing.
    let elsewhere = ["on_suggestion"];
    for callback in told.keys().filter(|name| {
        name.contains('_') && !elsewhere.contains(&name.as_str()) && !places.contains_key(*name)
    }) {
        wrong.push(format!("{callback} never ran"));
    }

    let told: Table = table(&docs, "### 别拿着自己的锁调宿主")
        .into_iter()
        .map(|(function, row)| (function, names(&row[0])))
        .collect();
    if told != *inside {
        wrong.push(format!(
            "before returning: told {told:#?}, seen {inside:#?}"
        ));
    }
    assert!(wrong.is_empty(), "docs/plugin-guide.md: {wrong:#?}");
}

/// 一格里反引号括起来的名字。 / The backquoted names in a cell.
fn names(cell: &str) -> BTreeSet<String> {
    let quoted = cell.split('`').skip(1).step_by(2);
    quoted.map(str::to_owned).collect()
}
/// 标题下面第一张表：第一格里的每个名字 → 后面几格。
/// The first table under a heading: every name in the first cell to the cells after it.
fn table(docs: &str, heading: &str) -> BTreeMap<String, Vec<String>> {
    let (_, section) = docs.split_once(heading).unwrap();
    let rows = section.lines().skip_while(|line| !line.starts_with('|'));
    let mut table = BTreeMap::new();
    for row in rows.take_while(|line| line.starts_with('|')).skip(2) {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        for name in names(cells[0]) {
            let rest = cells[1..].iter().map(|&cell| cell.to_owned()).collect();
            assert!(table.insert(name.clone(), rest).is_none(), "{name} twice");
        }
    }
    table
}

/// 六个人跑来跑去、同时说话和发命令：各岛同时跑，同一个玩家的一次只跑一个，按发送的顺序。
/// Six players teleport, talk and send commands at once. Islands run together, one player's
/// callbacks never do, and they keep the order the player sent things in.
fn one_player_never_overlaps(root: &Path) {
    LINGER.store(true, SeqCst);
    for mode in [Mode::Lockstep, Mode::ParallelIslands(4)] {
        MOST.store(0, SeqCst);
        ORDER.lock().unwrap().clear();
        let mut w = open(mode, root);
        let players: Vec<_> = (0..6).map(|i| w.join(&format!("P{i}")).unwrap()).collect();
        w.tick(5);
        let (mut state, mut sequence) = (7u64, 0u64);
        // 发得太快会当成刷屏被踢。 / Sending faster would be kicked as spam.
        for round in 0..15 {
            for (i, &p) in players.iter().enumerate() {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                if round % 5 == i % 5 {
                    go(&mut w, p, &format!("tp {}", (state >> 33) % 6 * 400 + 8));
                }
                if let Some([x, y, z]) = w.position(p) {
                    w.move_player(p, [x + 0.4, y, z], true);
                }
                sequence += 2;
                w.chat(p, &sequence.to_string());
                go(&mut w, p, &format!("order {}", sequence + 1));
            }
            w.tick(12);
        }
        drop(w);
        assert_eq!(OVERLAPS.load(SeqCst), 0);
        let mut last = HashMap::new();
        let order = ORDER.lock().unwrap();
        assert_eq!(order.len(), 15 * 6 * 2);
        for &(player, sequence) in &*order {
            let before = last.insert(player, sequence).unwrap_or(0);
            assert!(before < sequence, "{player}: {before}, then {sequence}");
        }
        if mode != Mode::Lockstep {
            // 不同的岛真的同时在跑。 / Different islands really do run at once.
            assert!(MOST.load(SeqCst) > 1);
        }
    }
    LINGER.store(false, SeqCst);
}

/// 合岛只留一边的岛内状态；跟着玩家的周期任务接着跑，留在区块上的等区块卸载就结束。
/// A merge keeps one side's island state. A task that follows a player goes on; one on a chunk
/// ends when the chunk unloads.
fn merging_keeps_one_side(root: &Path) {
    let log = || std::mem::take(&mut *LOG.lock().unwrap());
    let count = |log: &[String], line: &str| log.iter().filter(|l| *l == line).count();
    let mut w = open(Mode::MultiIsland, root);
    let (alice, bob) = (w.join("Alice").unwrap(), w.join("Bob").unwrap());
    w.tick(5);
    assert_ne!(w.island(alice), w.island(bob));
    go(&mut w, alice, "set 100");
    go(&mut w, bob, "set 200");
    go(&mut w, bob, "plan");
    log();
    w.tick(35);
    let before = log();
    assert!(count(&before, "task 20 200") >= 2 && count(&before, "task 21 200") >= 2);

    let x = w.position(alice).unwrap()[0] as i32 + 4;
    go(&mut w, bob, &format!("tp {x}"));
    for _ in 0..200 {
        // 站着不动也要一直报落地，不然会当成浮空被踢。
        // Keep reporting the ground under him, or he is kicked for floating.
        let at = w.position(bob).unwrap();
        w.move_player(bob, at, true);
        w.tick(1);
    }
    assert_eq!(w.island(alice), w.island(bob));
    let after = log();
    go(&mut w, bob, "get");
    w.tick(2);
    assert_eq!(count(&log(), "read 100"), 1);
    assert!(count(&after, "task 21 100") >= 10, "{after:?}");
    assert_eq!(count(&after, "retired 20"), 1, "{after:?}");
    assert_eq!(count(&after, "retired 21"), 0);
    let ended = after.iter().position(|line| line == "retired 20").unwrap();
    assert!(
        !after[ended..]
            .iter()
            .any(|line| line.starts_with("task 20"))
    );
}

/// 区块票填满两座岛之间的空档，它们就并成一座：登记过的槽两边都算，没登记的只留一边。
/// A ticket fills the gap between two islands and they become one: a registered slot counts both
/// sides, an unregistered one keeps a single side.
fn merging_asks_the_plugin(root: &Path) {
    let mut w = open(Mode::MultiIsland, root);
    let (alice, bob) = (w.join("Alice").unwrap(), w.join("Bob").unwrap());
    w.tick(5);
    go(&mut w, alice, "set 100");
    go(&mut w, bob, "set 200");
    w.tick(2);
    go(&mut w, alice, "bridge");
    for _ in 0..400 {
        for player in [alice, bob] {
            let at = w.position(player).unwrap();
            w.move_player(player, at, true);
        }
        w.tick(1);
        if w.island(alice) == w.island(bob) {
            break;
        }
    }
    assert_eq!(w.island(alice), w.island(bob));
    w.tick(2);
    LOG.lock().unwrap().clear();
    go(&mut w, bob, "get");
    w.tick(2);
    let read = std::mem::take(&mut *LOG.lock().unwrap());
    assert!(read.contains(&"joined 300".to_owned()), "{read:?}");
    assert!(
        read.contains(&"read 100".to_owned()) || read.contains(&"read 200".to_owned()),
        "{read:?}"
    );
}

fn where_callbacks_run(root: &Path) {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(3)] {
        let mut w = open(mode, root);
        let players: Vec<_> = (0..3).map(|i| w.join(&format!("P{i}")).unwrap()).collect();
        w.tick(5);
        for round in 0..5 {
            for (i, &p) in players.iter().enumerate() {
                let [x, y, z] = w.position(p).unwrap();
                w.move_player(p, [x + 0.9, y, z], true);
                w.chat(p, "hi");
                if round == 0 {
                    go(&mut w, p, "tasks");
                }
                let x = x as i32 + 1;
                w.click_block(p, [x, -61, 9], Face::Up, Click::Left);
                w.click_block(p, [x + i as i32, -61, 10], Face::Up, Click::Right);
            }
            w.tick(3);
        }
        for &p in &players {
            go(&mut w, p, "calls");
        }
        w.tick(5);
        w.random_tick([9, -61, 9]);
        w.explode([12., -59., 12.], 3., true);
        w.tick(5);
        w.leave(players[2]);
        w.tick(5);
        go(&mut w, players[0], "open");
        w.tick(20);
        drop(w);
    }
}
