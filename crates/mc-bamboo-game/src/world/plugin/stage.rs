//! 物品和窗口测试共用的台子：两个插件听同一个闭包，外加数全世界有多少件东西。
//! Shared by the item and window tests: two plugins feeding one closure, and a world-wide count.
use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Event, Plugin, Registrar, Status, abi};
use mc_bamboo_core::dimension::DimId;
use mc_bamboo_protocol::item::ItemStack;
use std::sync::{Mutex, MutexGuard};

type Handler = Arc<dyn Fn(Api, usize, &mut Event<'_>) -> Result<(), Status> + Send + Sync>;
static HANDLER: Mutex<Option<Handler>> = Mutex::new(None);
static KINDS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
static TURN: Mutex<()> = Mutex::new(());

macro_rules! plugin {
    ($name:ident, $index:literal) => {
        mod $name {
            use super::*;
            struct Listener(Api);
            impl Plugin for Listener {
                fn on_load(reg: &Registrar) -> Result<Self, Status> {
                    for &kind in KINDS.lock().unwrap().iter() {
                        reg.event(kind, abi::NORMAL, false, 0)?;
                    }
                    if $index == 0 {
                        reg.command("go", 0, 0)?;
                    }
                    Ok(Self(reg.api()))
                }
                fn on_enable(&self) -> Status {
                    Status::OK
                }
                fn on_disable(&self) -> Status {
                    Status::OK
                }
                fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
                    let handler = HANDLER.lock().unwrap().clone();
                    handler.map_or(Ok(()), |handler| handler(self.0, $index, event))
                }
                fn on_command(&self, player: u64, args: &str, _: u64) -> Result<(), Status> {
                    let here = self.0.player(player)?;
                    let to = match args.trim() {
                        "nether" => abi::Location {
                            dimension: DimId::Nether.index() as u64,
                            x: 24.5,
                            y: 5.0,
                            z: 8.5,
                        },
                        _ => abi::Location {
                            dimension: here.dimension,
                            x: 408.5,
                            y: here.y,
                            z: 8.5,
                        },
                    };
                    self.0.request_teleport(player, to, 0.0, 0.0, 0)
                }
            }
            bamboo_plugin::export_plugin!(Listener, static_when = test);
        }
    };
}
plugin!(first, 0);
plugin!(second, 1);

pub(super) struct Stage {
    pub h: Harness,
    _turn: MutexGuard<'static, ()>,
}

impl std::ops::Deref for Stage {
    type Target = Harness;
    fn deref(&self) -> &Harness {
        &self.h
    }
}
impl std::ops::DerefMut for Stage {
    fn deref_mut(&mut self) -> &mut Harness {
        &mut self.h
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(session) = &self.h.world.plugins {
            session.hooks.disable();
        }
        *HANDLER.lock().unwrap() = None;
    }
}

/// `threads` 是岛线程数，0 是全在主线程上。 / Island threads; zero runs all on the main thread.
pub(super) fn stage(
    threads: usize,
    kinds: &[u16],
    handler: impl Fn(Api, usize, &mut Event<'_>) -> Result<(), Status> + Send + Sync + 'static,
) -> Stage {
    stage_on(|| Harness::new_islands(2, threads), kinds, handler)
}

/// 同上，世界由 `harness` 建，要存盘的用。 / The same on a world built by `harness`, for saving.
pub(super) fn stage_on(
    harness: impl FnOnce() -> Harness,
    kinds: &[u16],
    handler: impl Fn(Api, usize, &mut Event<'_>) -> Result<(), Status> + Send + Sync + 'static,
) -> Stage {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    *KINDS.lock().unwrap() = kinds.to_vec();
    *HANDLER.lock().unwrap() = Some(Arc::new(handler));
    let mut h = harness();
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    let here = std::path::Path::new(".");
    unsafe {
        loader
            .register("first", here, first::bamboo_plugin_v1())
            .unwrap();
        loader
            .register("second", here, second::bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    Stage { h, _turn: turn }
}

impl Stage {
    /// 进来一个生存玩家，背包清空。 / A survival player joins with an empty inventory.
    pub fn guest(&mut self, name: &str) -> super::super::tests::Client {
        let c = self.h.join_and_settle(name);
        let p = self.h.player_region(&c).players.get_mut(&c.id).unwrap();
        p.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        for slot in 0..p.inventory.slots.len() {
            p.inventory.slots[slot] = ItemStack::empty();
        }
        c
    }
    pub fn give(&mut self, c: &super::super::tests::Client, slot: usize, item: i32, count: i32) {
        let r = self.h.player_region(c);
        r.players.get_mut(&c.id).unwrap().inventory.slots[slot] = ItemStack::new(item, count);
    }
    /// 在玩家所在的岛上调接口。 / Call the API on the player's island.
    pub fn call<T>(
        &mut self,
        c: &super::super::tests::Client,
        f: impl FnOnce(&mut Call<'_, '_>, u64) -> T,
    ) -> T {
        let player = crate::plugin::handle(c.id);
        crate::plugin::scoped(self.h.player_region(c), |_, call, _| f(call, player)).unwrap()
    }
    /// 同上，借着整个世界。 / The same with the whole world borrowed.
    pub fn call_world<T>(&mut self, f: impl FnOnce(&mut Call<'_, '_>) -> T) -> T {
        let world = &mut self.h.world;
        let home = world.islands.template().unwrap_or(HOME_REGION);
        let mut out = None;
        let effects = world.on_master_world(home, Borrow::World(BorrowClass::Other), |_, world| {
            crate::plugin::with_world(world, |call| out = Some(f(call)))
        });
        world.apply_plugin_effects(effects);
        out.unwrap()
    }
    /// 全世界这种物品有几件：背包、光标、合成格、窗口、付款格、地上。预览的成品不算。
    /// Every copy of an item anywhere: inventories, cursors, grids, windows, payments, the ground.
    pub fn total(&self, item: i32) -> i64 {
        self.stacks()
            .iter()
            .filter(|stack| stack.item == item)
            .map(|stack| i64::from(stack.count.max(0)))
            .sum()
    }
    pub fn stacks(&self) -> Vec<ItemStack> {
        let mut all = Vec::new();
        for island in self.h.world.islands.iter() {
            let r = &island.region;
            for p in r.players.values() {
                all.extend(p.inventory.slots[1..].iter().cloned());
                all.push(p.inventory_cursor.carried().clone());
                all.extend(p.pending_given_drops.iter().map(|drop| drop.stack.clone()));
            }
            for menu in r.menus.values() {
                all.extend(crate::menu::window::held(menu));
            }
            all.extend(
                r.entities
                    .iter()
                    .filter_map(|e| e.ground().map(|g| g.stack.clone())),
            );
        }
        all
    }
    pub fn slot(&self, c: &super::super::tests::Client, slot: usize) -> (i32, i32) {
        let stack = &self.h.player(c).inventory.slots[slot];
        if stack.is_empty() {
            (0, 0)
        } else {
            (stack.item, stack.count)
        }
    }
    pub fn window(&mut self, c: &super::super::tests::Client) -> Option<i32> {
        let r = self.h.player_region(c);
        r.menus.get(&c.id).map(|menu| menu.container_id)
    }
}
