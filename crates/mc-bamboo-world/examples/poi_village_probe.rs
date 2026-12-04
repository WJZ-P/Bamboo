//! 村庄距离维护的固定工作量探针：区块柱装卸时 POI 表要付多少代价。
//!
//! ```text
//! cargo run --release -p mc-bamboo-world --example poi_village_probe -- [重复次数]
//! ```
//!
//! 2048 个没有 POI 的区块柱装进一张表，另放 0 / 1 / 4 / 16 个被占用的床（各自一个村庄源段，
//! 16 个的那组挤在相邻的区块里），然后对和源段不相干的柱子做 96 次「收回再装回」，每次之后
//! 查一次 `sections_to_village`。最后一组换成每次收回再装回一根带源的柱（源离开再回来）。
//! 每组重复给定次数（缺省 1），打印每次的耗时和校验和；校验和只由查询结果决定，
//! 改前改后必须相同。
//!
//! Fixed-workload probe for village-distance upkeep: 2048 empty columns, 0/1/4/16
//! occupied beds, 96 reclaim-and-reinstall rounds of unrelated columns, one
//! `sections_to_village` query per round. The checksum depends only on the
//! query results and must not change between builds.

use std::{env, hint::black_box, time::Instant};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_world::{
    light::SectionPos,
    poi::{PoiColumn, PoiStore, type_from_name},
};

const COLUMNS: i32 = 2048;
const ROUNDS: i32 = 96;

/// 第 `i` 个源床的位置。不超过 4 个时相隔 12 个区块（各自的距离立方体不重叠）；
/// 16 个的那组挤在 4×4 个相邻区块的同一高度段里，模拟一座村庄的密集源段。
fn source_pos(sources: i32, i: i32) -> BlockPos {
    if sources <= 4 {
        BlockPos::new(i * 192, 64, 0)
    } else {
        BlockPos::new((i % 4) * 16 + 1, 64, (i / 4) * 16 + 1)
    }
}

fn main() {
    let repeat: u32 = env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .clamp(1, 1000);
    let home = type_from_name("home").expect("home 是官方 POI 类型");
    // (源数, 收回装回的是不是带源的柱)。最后一组每次都让一个源段离开再回来。
    for (sources, churn_sources) in [(0, false), (1, false), (4, false), (16, false), (16, true)] {
        let mut store = PoiStore::new();
        for i in 0..COLUMNS {
            store.install_column(ChunkPos::new(i % 64, i / 64), PoiColumn::default());
        }
        for i in 0..sources {
            let at = source_pos(sources, i);
            store.add(at, home);
            assert_eq!(store.take(|_| true, |_, _| true, at, 1), Some(at));
        }
        let label = if churn_sources {
            "source-columns"
        } else {
            "unrelated"
        };
        for run in 0..repeat {
            let start = Instant::now();
            let mut checksum = 0i64;
            for i in 0..ROUNDS {
                let pos = if churn_sources {
                    ChunkPos::new(i % 4, (i / 4) % 4)
                } else {
                    ChunkPos::new(i % 64, 24)
                };
                let column = store.take_column(pos);
                store.install_column(pos, column);
                checksum += i64::from(store.sections_to_village(SectionPos::new(1, 4, 0)));
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            println!(
                "sources={sources} churn={label} run={run} rounds={ROUNDS} time_ms={elapsed:.4} checksum={}",
                black_box(checksum)
            );
        }
    }
}
