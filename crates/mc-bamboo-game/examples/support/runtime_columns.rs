//! 固定 256 柱，分别测初始天空光、放挖、增量光照、存盘加载及生成段打包。
//! Measure initial skylight, edits, incremental lighting, disk loads and section packing separately.

use std::{fs, hint::black_box, path::Path};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, scope_profile};
use mc_bamboo_data::blocks;
use mc_bamboo_game::{
    chunk_codec::{ChunkCodec, InlineCodec, PackedChunk},
    region::{RegionColumn, RegionColumnParts},
};
use mc_bamboo_storage::anvil::{RegionCompression, RegionFile};
use mc_bamboo_world::{column::ChunkColumn, palette::packed_worldgen_section, store::ChunkStore};

fn columns() -> impl Iterator<Item = ChunkPos> {
    (0..256).map(|i| ChunkPos::new(i % 16, i / 16))
}

fn edit(store: &mut ChunkStore, remove: bool) {
    for chunk in columns() {
        for i in 0..512 {
            let pos = BlockPos::new(
                chunk.x * 16 + (i & 15),
                i >> 8,
                chunk.z * 16 + ((i >> 4) & 15),
            );
            let state = if remove {
                blocks::AIR
            } else if i == 511 {
                blocks::GLOWSTONE
            } else {
                i as u32 + 1
            };
            assert!(store.set_block(pos, state));
        }
    }
}

fn sources(store: &mut ChunkStore, remove: bool) {
    let state = if remove {
        blocks::AIR
    } else {
        blocks::GLOWSTONE
    };
    let label = if remove {
        "runtime.source_remove"
    } else {
        "runtime.source_add"
    };
    {
        let _scope = scope_profile::scope(label);
        for chunk in columns() {
            let pos = BlockPos::new(chunk.x * 16 + 15, 80, chunk.z * 16 + 8);
            assert!(store.set_block(pos, state));
        }
        store.finish_light_updates();
    }
    for chunk in columns() {
        let edge = BlockPos::new(chunk.x * 16 + 15, 80, chunk.z * 16 + 8);
        assert_eq!(
            store.light_value(LightLayer::Block, edge),
            if remove { 0 } else { 15 }
        );
        if chunk.x < 15 {
            let next = BlockPos::new(edge.x + 1, edge.y, edge.z);
            assert_eq!(
                store.light_value(LightLayer::Block, next),
                if remove { 0 } else { 14 }
            );
        }
    }
}

fn region(root: &Path) -> RegionFile {
    RegionFile::open(root.join("r.0.0.mca"), root, RegionCompression::Zlib).expect("打开临时区域")
}

fn save(store: &mut ChunkStore, root: &Path) -> Result<(), String> {
    let mut file = region(root);
    for pos in columns() {
        let column = store.take_column(pos).expect("光照已完成");
        let parts = RegionColumnParts {
            column,
            ticks: None,
            block_entities: Default::default(),
            redstone: Default::default(),
            containers: Default::default(),
            block_items: Default::default(),
            command_blocks: Default::default(),
            books: Default::default(),
            entities: Default::default(),
            poi: Default::default(),
            poi_version_changed: false,
        };
        let packed = InlineCodec.encode(pos, &RegionColumn::from_parts(parts))?;
        file.write(pos, Some(&packed.chunk.expect("方块数据")), 0)
            .expect("写临时区域");
    }
    file.sync().expect("同步临时区域");
    Ok(())
}

fn load(store: &mut ChunkStore, root: &Path) -> Result<(), String> {
    let mut file = region(root);
    for pos in columns() {
        let packed = PackedChunk {
            chunk: file.read(pos, 1 << 24).expect("读临时区域"),
            entities: None,
            poi: None,
        };
        let decoded = InlineCodec.decode(pos, &packed)?;
        store.load(pos, Box::new(decoded.column.chunk_column().clone()));
    }
    Ok(())
}

fn verify(store: &ChunkStore) {
    assert_eq!(store.loaded_count(), Some(256));
    for pos in columns() {
        let chunk = store.chunk(pos);
        assert_eq!(chunk.sections()[4].blocks().bits(), 16);
        for i in 0..512 {
            let expected = if i == 511 {
                blocks::GLOWSTONE
            } else {
                i as u32 + 1
            };
            assert_eq!(
                chunk.block(i & 15, (i >> 8) as i32, (i >> 4) & 15),
                expected
            );
        }
        let emitter = BlockPos::new(pos.x * 16 + 15, 1, pos.z * 16 + 15);
        assert_eq!(store.light_value(LightLayer::Block, emitter), 15);
    }
}

fn measure(root: &Path) -> Result<(), String> {
    let mut store = ChunkStore::loaded();
    for pos in columns() {
        store.load(pos, Box::new(ChunkColumn::from_template()));
    }
    let mut loaded = ChunkStore::loaded();
    scope_profile::reset();
    {
        let _scope = scope_profile::scope("runtime.initial_light");
        for _ in 0..64 {
            black_box(ChunkStore::flat());
        }
    }
    {
        let _scope = scope_profile::scope("runtime.uniform_pack");
        for i in 0..6144 {
            let packed = packed_worldgen_section(black_box(&[i; 4096]), black_box(&[1; 64]));
            assert_eq!(packed.0, [i]);
            assert!(packed.1.is_empty());
            black_box(packed);
        }
    }
    {
        let _scope = scope_profile::scope("runtime.place");
        edit(&mut store, false);
    }
    {
        let _scope = scope_profile::scope("runtime.place_light");
        store.finish_light_updates();
    }
    verify(&store);
    save(&mut store, root)?;
    {
        let _scope = scope_profile::scope("runtime.load");
        load(&mut loaded, root)?;
    }
    verify(&loaded);
    {
        let _scope = scope_profile::scope("runtime.dig");
        edit(&mut loaded, true);
    }
    {
        let _scope = scope_profile::scope("runtime.dig_light");
        loaded.finish_light_updates();
    }
    for pos in columns() {
        let emitter = BlockPos::new(pos.x * 16 + 15, 1, pos.z * 16 + 15);
        assert_eq!(loaded.block(emitter), Some(blocks::AIR));
        assert_eq!(loaded.light_value(LightLayer::Block, emitter), 0);
        assert_eq!(loaded.light_value(LightLayer::Sky, emitter), 15);
    }
    sources(&mut loaded, false);
    sources(&mut loaded, true);
    mc_bamboo_game::pipeline_bench::LoadedColumns::default().measure_delivery_light()?;
    Ok(())
}

/// 仅使用本次创建的临时目录，拒绝覆盖已有区域。
/// Use a fresh directory and never overwrite an existing region.
pub(super) fn run() -> Result<(), String> {
    let root = Path::new("target").join(format!("runtime-columns-{}", std::process::id()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    scope_profile::set_instruction_counter(Some(super::instructions));
    let result = measure(&root);
    scope_profile::disable();
    fs::remove_dir_all(&root).map_err(|e| e.to_string())?;
    result?;
    println!("scope,allocs,bytes,instructions,nanos");
    for row in scope_profile::snapshot()
        .into_iter()
        .filter(|r| r.name.starts_with("runtime."))
    {
        println!(
            "{},{},{},{},{}",
            row.name, row.allocs, row.bytes, row.instructions, row.nanos
        );
    }
    Ok(())
}
