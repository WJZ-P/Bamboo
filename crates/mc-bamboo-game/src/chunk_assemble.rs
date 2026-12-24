//! 完工组装：把生成期各张表里的输入合成一柱可交付的盒子。
//!
//! 这是纯函数：全部输入都是拥有的数据（不可变 `Arc` 快照、`Vec` 增量、光照、
//! 结构标签、读盘字节、配置和规则值），不读世界状态、不碰宿主的表。世界线程
//! 组装和计算池组装共用这一份，步骤与先后完全相同，所以结果逐字节一致。
//!
//! Final assembly: fold the generation-time per-chunk tables into one
//! deliverable column. This is a pure function: every input is owned data
//! (immutable `Arc` snapshots, `Vec` deltas, light, structures tag, disk bytes,
//! config and the rule snapshot); it reads no world state and touches none of
//! the host's tables. The world-thread (inline) path and the compute-pool path
//! share it, with identical steps in identical order, so results are
//! byte-identical.

use std::sync::Arc;

use mc_bamboo_core::ChunkPos;
use mc_bamboo_world::{light::generate::GeneratedLight, ticket::ChunkStatus};

use crate::{
    chunk_jobs::decode_packed,
    region::RegionColumn,
    world_options::WorldGenConfig,
    worldgen::GeneratedChunk,
    worldgen_features::{FeatureWrites, assemble_feature_column, merge_feature_writes},
};

/// 组装要用的全部输入。宿主在派发的那一刻把这个位置在各张表里的条目一次全取出，
/// 任务期间世界 / Director 侧不再持有这些条目，所以 `Forgot` 清表清不到任务手里的数据。
///
/// All inputs for one assembly. The host removes every table entry for this
/// position in one shot at dispatch, so during the task neither the world nor
/// the Director holds them; a `Forgot` table sweep therefore cannot clear data
/// the task owns.
pub(crate) struct AssembleInputs {
    /// 区块坐标。
    ///
    /// Chunk position.
    pub(crate) pos: ChunkPos,
    /// 这个位置的 CARVERS 快照（`partials` 里的 `Arc<GeneratedChunk>`，可能没有）。
    ///
    /// This position's CARVERS snapshot (the `Arc<GeneratedChunk>` in
    /// `partials`), if any.
    pub(crate) carvers: Option<Arc<GeneratedChunk>>,
    /// 这个位置累计的地物写（`feature_deltas` 的那一条，可能没有）。
    ///
    /// This position's accumulated feature writes (the one entry in
    /// `feature_deltas`), if any.
    pub(crate) feature_deltas: Option<Vec<FeatureWrites>>,
    /// `disk_saved_after_features` 的标志：盘上状态已经跑到 FEATURES。
    ///
    /// The `disk_saved_after_features` flag: the on-disk status already passed
    /// FEATURES.
    pub(crate) disk_saved_after_features: bool,
    /// 要不要跑生成期刷怪（宿主按原来的 `runs_spawn` 算式在派发时算好）。
    ///
    /// Whether to run world-generation spawning (computed by the host at
    /// dispatch with the original `runs_spawn` expression).
    pub(crate) runs_spawn: bool,
    /// 读盘带来的上层内容原始字节，完工时 `adopt_upper_content` 装回。
    ///
    /// Raw disk bytes for upper-layer content, re-installed by
    /// `adopt_upper_content` at completion.
    pub(crate) disk_upper_bytes: Option<Vec<u8>>,
    /// 区块本体坏了、重新生成时，`entities/` 里完好的那一份。
    ///
    /// The intact `entities/` part of a chunk regenerated because its blocks were damaged.
    pub(crate) saved_entities: Option<std::sync::Arc<[u8]>>,
    /// `light` 阶段算好的生成期光照。
    ///
    /// Generation-time light from the `light` stage.
    pub(crate) generated_light: Option<GeneratedLight>,
    /// `structure_references` 阶段算好的 `structures` 顶层标签。
    ///
    /// The `structures` top-level tag from `structure_references`.
    pub(crate) generated_structures: Option<mc_bamboo_nbt::Tag>,
    /// 生成配置（种子 / 世界类型）。刷怪读它，和生成器同一个种子。
    ///
    /// World-generation config (seed / level type). Spawning reads it; it is
    /// the same seed as the generator.
    pub(crate) world_gen_config: WorldGenConfig,
    /// 派发那一刻的 `SPAWN_MOBS` 规则值。规则在**派发时**读取并随任务带走，
    /// 而不是组装那一刻读取；切换规则的瞬间两者可能差一次池往返，只影响这一刻
    /// 的可见性，不改刷怪概率（`director-thread-design.md` 第 5 节）。
    ///
    /// The `SPAWN_MOBS` rule value at dispatch. The rule is read at **dispatch**
    /// and travels with the task instead of being read at assembly time; at the
    /// instant the rule flips the two can differ by one pool round trip, which
    /// affects only that instant's visibility, never spawn probability
    /// (`director-thread-design.md` section 5).
    pub(crate) spawn_mobs: bool,
    /// 派发那一刻的 `SPAWN_MONSTERS` 规则值，和 `spawn_mobs` 一样随任务带走。
    ///
    /// The `SPAWN_MONSTERS` rule value at dispatch, carried like `spawn_mobs`.
    pub(crate) spawn_monsters: bool,
    pub(crate) generation_time: crate::worldgen_finalize::GenerationTime,
}

/// 按和原来内联分支完全相同的先后做完整个组装，返回交付盒子。
///
/// 方块层（`disk_after_features` 分支或 `assemble_feature_column`）→
/// `adopt_upper_content` → `set_generated_light` → `spawn_original_mobs` →
/// `set_structures_tag` → 需要时把存档状态抬到 `Full`。
/// `worldgen_cache::chunk_finished` 不在这里：它留在宿主一侧，拿到组装结果之后才调，
/// 保持缓存释放顺序确定（5.2 方案 B）。
///
/// Run the whole assembly in exactly the same order as the original inline
/// branch and return the deliverable box: block layer (`disk_after_features`
/// branch or `assemble_feature_column`) → `adopt_upper_content` →
/// `set_generated_light` → `spawn_original_mobs` → `set_structures_tag` →
/// bump the persisted status to `Full` when needed. `chunk_finished` is not
/// here: it stays on the host side and is called after the result arrives, to
/// keep cache-release ordering deterministic (plan B, section 5.2).
pub(crate) fn assemble(mut column: Box<RegionColumn>, inputs: AssembleInputs) -> Box<RegionColumn> {
    #[cfg(feature = "pipeline-bench")]
    use crate::pipeline_bench::{Phase, enter};
    #[cfg(feature = "pipeline-bench")]
    let _assemble = enter(Phase::Assemble);

    let AssembleInputs {
        pos,
        carvers,
        feature_deltas,
        disk_saved_after_features,
        runs_spawn,
        disk_upper_bytes,
        saved_entities,
        generated_light,
        generated_structures,
        world_gen_config,
        spawn_mobs,
        spawn_monsters,
        generation_time,
    } = inputs;

    // 盘上状态已经跑到 FEATURES 时，方块层是「地物写完之后」的视图，不能拿
    // CARVERS + 新算的写再覆盖一遍（官方 `ChunkStep.apply` 会跳过已完成的阶段）；
    // 只把续跑阶段交回的增量合进去。没有这份快照时 flat / 读盘路径原盒子照旧。
    // When the on-disk status passed FEATURES the block layer is already the
    // post-features view, so it must not be rebuilt from CARVERS + fresh writes
    // (vanilla `ChunkStep.apply` skips completed stages); only merge the
    // increments handed back by resumed stages. Without the snapshot, flat /
    // disk paths keep the original box.
    let disk_after_features = disk_saved_after_features && carvers.is_some();
    column = if disk_after_features {
        // 这里 `carvers` 必为 `Some`（`disk_after_features` 已经判过），
        // 但保留原分支的 `if let (Some, Some)` 形状，逐条对照内联版本。
        // `carvers` is `Some` here (`disk_after_features` checked it), but keep
        // the original `if let (Some, Some)` shape to mirror the inline version.
        if let (Some(snapshot), Some(mut groups)) = (carvers, feature_deltas) {
            let mut assembled = (*snapshot.as_ref()).clone();
            merge_feature_writes(&mut assembled, groups.drain(..));
            crate::worldgen::build_region_column_in(&assembled, world_gen_config.biome_count())
                .unwrap_or(column)
        } else {
            column
        }
    } else {
        match carvers {
            Some(snapshot) => {
                let mut deltas = feature_deltas.unwrap_or_default();
                assemble_feature_column(&world_gen_config, snapshot.as_ref(), &mut deltas)
                    .unwrap_or(column)
            }
            None => column,
        }
    };

    // 读盘带来的上层内容（方块实体 / 计划刻 / 实体 / 四张表）装回完工盒子；
    // 阶段函数只换了方块层，不该丢掉这些内容。
    // Re-install disk upper-layer content (block entities / scheduled ticks /
    // entities / four tables); stage functions only replaced the block layer.
    if let Some(bytes) = disk_upper_bytes
        && let Ok(disk) = decode_packed(pos, &bytes, world_gen_config.facts())
    {
        column.adopt_upper_content(*disk.column);
    }
    if let Some(bytes) = saved_entities
        && let Some(saved) =
            crate::chunk_codec::decode_saved_entities(pos, &bytes, world_gen_config.facts())
    {
        column.adopt_saved_entities(*saved);
    }

    // `light` 阶段算好的天空光 + 方块光装进交付盒子并标记 `isLightOn=true`；
    // flat / 读盘路径没有这份光照，盒子照旧。
    // Install the `light` stage's sky + block light with `isLightOn=true`;
    // flat/disk paths keep theirs.
    if let Some(light) = generated_light {
        #[cfg(feature = "pipeline-bench")]
        let _measure = enter(Phase::InstallLight);
        let _scope = mc_bamboo_core::scope_profile::scope("assemble.install_light");
        column.set_generated_light(light);
    }

    // `ChunkStatus.SPAWN`：方块和光照都装好之后跑生成期刷怪。
    // `ChunkStatus.SPAWN`: world-generation spawning once blocks and light are in.
    if runs_spawn {
        #[cfg(feature = "pipeline-bench")]
        let _measure = enter(Phase::Spawn);
        let _scope = mc_bamboo_core::scope_profile::scope("assemble.spawn");
        crate::worldgen_mobs::spawn_original_mobs_with_rules(
            &world_gen_config,
            pos,
            &mut column,
            spawn_mobs,
            spawn_monsters,
            generation_time,
        );
    }

    // `structures` 标签最后装：它只覆盖 `archive.structures`，不动光照或方块。
    // Install `structures` last: it only replaces `archive.structures`, leaving
    // light/blocks intact.
    if let Some(tag) = generated_structures {
        crate::worldgen_structures::set_structures_tag(&mut column, &tag);
    }

    // 盘上非 full 的区块完工后把 persisted status 抬到 Full；生成器新造的盒子
    // 默认就是 Full，不能在这里动它的 archive，否则 `chunk_mut()` 会把 pristine
    // 标记清掉、卸载时全被停放。
    // Only decoded non-full chunks need the bump; touching archive on a freshly
    // generated box would clear its pristine flag.
    if column.chunk_column().chunk().archive().status != ChunkStatus::Full {
        let mut archive = column.chunk_column().chunk().archive().clone();
        archive.status = ChunkStatus::Full;
        column.set_archive(archive);
    }

    column
}
