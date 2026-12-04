//! `execute-oracle` 三维度题的 Rust 侧重放（`DimensionCommandCases.java` 的对照）。
//!
//! 主世界是 `replay_execute` 那样的无限超平坦小世界（玩家 Kitten、观察者、两头牛）；下界和末地
//! 各一份无限的全空气区块表（高度、天空光照维度事实表），实体编号和主世界共用一个分配器；
//! 下界 (2.5, 64, 2.5) 有一头牛。每条命令在借了三个维度的 [`CommandWorld`] 上执行，给别的维度
//! 的投递照主控那样收集、做完交过去。
//!
//! The Rust side of `execute-oracle`'s three-dimension cases (against
//! `DimensionCommandCases.java`). The overworld is `replay_execute`'s infinite superflat world
//! (player Kitten, an observer, two cows); the nether and the end are infinite all-air chunk
//! stores shaped by their fact tables, sharing the overworld's entity-id allocator, with a cow
//! at (2.5, 64, 2.5) in the nether. Every command runs on a [`CommandWorld`] lending the three
//! dimensions, and deliveries for other dimensions are collected and handed over as on the
//! master.

use std::collections::BTreeSet;

use mc_bamboo_blocks::entity::{Entity, EntityUid, KindPublic};
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use uuid::Uuid;

use crate::{
    command::{CommandWorld, on_player_command},
    global::Global,
    global_port::GlobalPort,
    inbound::{PlayerId, PlayerSink},
    outgoing::Outgoing,
    player::Player,
    region::Region,
};

/// 收下包的出口（只是让链路是开着的）。
///
/// A sink that accepts packets (only to keep the link open).
struct Sink;

impl PlayerSink for Sink {
    fn send(&mut self, _frames: Outgoing) -> bool {
        true
    }

    fn close(&mut self) {}
}

/// 一份无限、全空气的别的维度。
///
/// An infinite all-air share of another dimension.
pub(super) fn other_dimension(dim: DimId, like: &Region) -> Region {
    let mut region = Region::new(2, 20, false);
    let facts = DimensionFacts::of(dim);
    region.dim = dim;
    region.facts = facts;
    let height = mc_bamboo_world::LevelHeight::of(facts);
    let template = mc_bamboo_world::chunk::Chunk::empty_in(
        height,
        mc_bamboo_data::registries::biome::PLAINS as u32,
    );
    region.chunks = mc_bamboo_world::store::ChunkStore::new_in(template, facts.has_skylight);
    region.poi = mc_bamboo_world::poi::PoiStore::with_height(height);
    region.tick_levels.disable();
    region.entities =
        mc_bamboo_blocks::entity::Entities::with_ids(like.entities.ids_handle().clone());
    region
}

/// 在三个维度上执行一条命令（主控那样收集、交付别的维度的投递）。
///
/// Run one command on the three dimensions (collecting and delivering other dimensions'
/// deliveries as the master does).
pub(super) fn run(global: &mut Global, shares: &mut [Region; 3], id: PlayerId, command: &str) {
    {
        let [overworld, nether, end] = shares;
        let mut world = CommandWorld::lent([overworld, nether, end], DimId::Overworld);
        world.begin_collecting(BTreeSet::new());
        on_player_command(
            &mut GlobalPort::Direct(global),
            &mut world,
            id,
            command,
            None,
        );
        world.finish_collecting();
    }
    for region in shares.iter_mut() {
        global.publish(region);
        region.links.flush();
    }
}

fn stone(region: &Region, pos: BlockPos) -> i32 {
    i32::from(region.chunks.block(pos) == Some(mc_bamboo_data::blocks::STONE))
}

fn alive(region: &Region, uid: EntityUid) -> bool {
    region.entities.public_at(uid).is_some_and(|public| {
        !public.removed && matches!(&public.kind, KindPublic::Mob(mob) if mob.health > 0.0)
    })
}

/// 重放一道三维度题，返回和 Java 侧同样顺序的九个观测值：主世界 (4, -60, 6)、主世界两头牛
/// 头顶（位组）、下界三格（位组）、末地 (4, 64, 6)、三头牛活着没有（位组）、下界的牛数、
/// 强制加载区块数（主世界 + 100 × 下界）、计分板、反馈哈希。
///
/// Replay one three-dimension case and return the nine observations in the Java order:
/// overworld (4, -60, 6), above the two overworld cows (bits), three nether cells (bits),
/// end (4, 64, 6), which cows are alive (bits), the nether's cow count, force-loaded chunks
/// (overworld + 100 × nether), the scoreboard and the feedback hash.
pub fn replay_dimension_command(line: &str) -> [i32; 9] {
    let mut global = Global::default();
    let mut overworld = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128(1),
        "Kitten".to_owned(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(8.5, -60.0, 8.5),
    );
    player.permission_level = 2;
    player.is_op = true;
    overworld.links.add(id, Box::new(Sink));
    overworld.insert_player(player);
    let cow_a = overworld
        .entities
        .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
    let cow_b = overworld
        .entities
        .spawn(Entity::cow(Vec3::new(6.5, -60.0, 6.5)));
    let mut nether = other_dimension(DimId::Nether, &overworld);
    let end = other_dimension(DimId::End, &overworld);
    let cow_nether = nether
        .entities
        .spawn(Entity::cow(Vec3::new(2.5, 64.0, 2.5)));
    let mut shares = [overworld, nether, end];
    for region in &mut shares {
        global.publish(region);
    }
    run(
        &mut global,
        &mut shares,
        id,
        "scoreboard objectives add result dummy",
    );
    run(
        &mut global,
        &mut shares,
        id,
        "scoreboard players set #total result 0",
    );
    let (setups, measured) = match line.rsplit_once(" ;; ") {
        Some((setups, measured)) => (setups, measured),
        None => ("", line),
    };
    for setup in setups.split(" ;; ").filter(|setup| !setup.is_empty()) {
        run(&mut global, &mut shares, id, setup);
    }
    let before = crate::chat::oracle_feedback::len();
    run(&mut global, &mut shares, id, measured);
    let feedback: Vec<String> = crate::chat::oracle_feedback::from(before)
        .iter()
        .map(super::decompose_component)
        .collect();
    if std::env::var_os("EXECUTE_ORACLE_TRACE").is_some() {
        eprintln!("rust feedback: {line} => {feedback:?}");
    }
    let [overworld, nether, end] = &shares;
    let netherite_cows = nether
        .entities
        .iter_public()
        .filter(|public| {
            !public.removed
                && public.kind.entity_type() == mc_bamboo_data::registries::entity_type::COW
        })
        .count();
    [
        stone(overworld, BlockPos::new(4, -60, 6)),
        stone(overworld, BlockPos::new(2, -59, 2))
            | stone(overworld, BlockPos::new(6, -59, 6)) << 1,
        stone(nether, BlockPos::new(4, 64, 6))
            | stone(nether, BlockPos::new(2, 65, 2)) << 1
            | stone(nether, BlockPos::new(2, 64, 2)) << 2,
        stone(end, BlockPos::new(4, 64, 6)),
        i32::from(alive(overworld, cow_a))
            | i32::from(alive(overworld, cow_b)) << 1
            | i32::from(alive(nether, cow_nether)) << 2,
        i32::try_from(netherite_cows).unwrap_or(i32::MAX),
        i32::try_from(
            global.forced_in(DimId::Overworld).len() + 100 * global.forced_in(DimId::Nether).len(),
        )
        .unwrap_or(i32::MAX),
        global
            .scoreboard()
            .score_value("#total", "result")
            .unwrap_or(0),
        feedback_hash(&feedback),
    ]
}

/// 和 Java 侧 `ExecuteOracle.hash` 一样的哈希（FNV-1a，逐行带换行）。
///
/// The same hash as the Java side's `ExecuteOracle.hash` (FNV-1a, each line with a newline).
fn feedback_hash(lines: &[String]) -> i32 {
    let mut hash: u32 = 0x811c_9dc5;
    for line in lines {
        for byte in line.bytes().chain(*b"\n") {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
    }
    hash as i32
}
