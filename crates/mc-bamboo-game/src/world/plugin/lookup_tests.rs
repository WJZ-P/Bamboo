//! 没有世界的地方——装载时、后台任务里、插件自己开的线程上——也能查编在程序里的表。随数据包的
//! 表那里没有，启用以后在世界的回调里才查得到。
//!
//! Compiled-in tables can be looked up where there is no world: while loading, in background tasks
//! and on a plugin's own threads. Tables from data packs do not exist there; they work in the
//! callbacks of a world, from `on_enable` on.

use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Plugin, Registrar, Status, abi};
use mc_bamboo_data::items;
use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

static LOG: Mutex<Vec<&str>> = Mutex::new(Vec::new());
static TURN: Mutex<()> = Mutex::new(());

const COMPILED: [u8; 6] = [
    abi::REGISTRY_BLOCK,
    abi::REGISTRY_ITEM,
    abi::REGISTRY_ENTITY_TYPE,
    abi::REGISTRY_EFFECT,
    abi::REGISTRY_SOUND,
    abi::REGISTRY_ATTRIBUTE,
];

/// 编在程序里的，在哪儿查都一样。 / Compiled-in tables answer the same everywhere.
fn compiled(a: Api) {
    for name in ["minecraft:diamond", "diamond", ":diamond"] {
        assert_eq!(a.registry_id(abi::REGISTRY_ITEM, name), Ok(items::DIAMOND));
    }
    for kind in COMPILED {
        let first = a.registry_key(kind, 0).unwrap();
        assert_eq!(a.registry_id(kind, &first), Ok(0), "{first}");
        let short = first.strip_prefix("minecraft:").unwrap();
        assert_eq!(a.registry_id(kind, short), Ok(0), "{short}");
        assert_eq!(a.registry_id(kind, "no_such"), Err(Status::NOT_FOUND));
        assert_eq!(a.registry_key(kind, -1), Err(Status::NOT_FOUND));
    }
    assert_eq!(a.registry_id(200, "stone"), Err(Status::INVALID));
    assert_eq!(a.registry_id(abi::REGISTRY_ITEM, ""), Err(Status::INVALID));

    let log = a.parse_state("oak_log[axis=x]").unwrap();
    assert_eq!(a.format_state(log).unwrap(), "minecraft:oak_log[axis=x]");
    assert_eq!(a.block_name(log).unwrap(), "minecraft:oak_log");
    assert_ne!(a.find_block("oak_log"), Ok(log));
    assert_eq!(a.find_block("stone"), a.parse_state("minecraft:stone[]"));
    assert_eq!(a.parse_state("oak_log[axis=n]"), Err(Status::INVALID));
    assert_eq!(a.find_block("no_such"), Err(Status::NOT_FOUND));
}

/// 随数据包的。 / Tables from data packs.
fn from_packs(a: Api) -> [Result<bool, Status>; 4] {
    [
        a.registry_id(abi::REGISTRY_BIOME, "plains").map(|_| true),
        a.registry_id(abi::REGISTRY_DAMAGE_TYPE, "fall")
            .map(|_| true),
        a.registry_key(abi::REGISTRY_BIOME, 0).map(|_| true),
        a.in_tag(abi::REGISTRY_ITEM, items::OAK_PLANKS, "planks"),
    ]
}

/// 没有世界：别的接口照旧不给用。 / Without a world everything else stays refused.
fn without_world(a: Api, place: &'static str) {
    compiled(a);
    assert_eq!(from_packs(a), [Err(Status::UNAVAILABLE); 4]);
    assert_eq!(a.game_tick(), Err(Status::NO_CONTEXT));
    let origin = abi::BlockPos { x: 0, y: 0, z: 0 };
    assert_eq!(a.read_block(0, origin), Err(Status::NO_CONTEXT));
    LOG.lock().unwrap().push(place);
}

struct Lookup(Api);

impl Plugin for Lookup {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        let api = reg.api();
        without_world(api, "load");
        let own = std::thread::spawn(move || without_world(api, "own thread"));
        own.join().unwrap();
        Ok(Self(api))
    }
    fn on_enable(&self) -> Status {
        compiled(self.0);
        assert_eq!(from_packs(self.0), [Ok(true); 4]);
        LOG.lock().unwrap().push("enable");
        self.0.run_async(0).unwrap();
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_task(&self, _: u64, _: u64) -> Result<(), Status> {
        without_world(self.0, "background");
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Lookup, static_when = test);

#[test]
fn names_and_ids_can_be_looked_up_before_there_is_a_world() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for threads in [0, 2] {
        LOG.lock().unwrap().clear();
        let mut h = Harness::new_islands(2, threads);
        // 装载的线程上碰巧绑着世界也一样。 / Loading on a thread bound to a world changes nothing.
        let bound = (threads == 0).then(|| h.world.bind_data());
        install_fixture(&mut h, bamboo_plugin_v1);
        drop(bound);
        let started = Instant::now();
        while LOG.lock().unwrap().len() < 4 && started.elapsed() < Duration::from_secs(10) {
            h.tick();
        }
        let seen = LOG.lock().unwrap().clone();
        let everywhere = ["load", "own thread", "enable", "background"];
        assert_eq!(seen, everywhere, "{threads} threads");
    }
}
