//! Director 交给计算池的区块任务：解析、生成阶段、序列化。
//!
//! 任务里全是拥有的数据，不借用世界状态。回执带回任务里的盒子：生成被取消时
//! 半成品原样回来（Director 再决定丢掉还是停放），序列化不管成败都交还原盒子，
//! 盒子绝不会因为任务失败、取消或 panic 丢在池子里。
//!
//! Chunk jobs handed from the Director host to the compute pool. Jobs own their
//! data; replies always carry the box back, so a failed, cancelled or panicking
//! job never loses a column.

use std::{sync::Arc, time::Instant};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_world::{director::SaveSeq, ticket::ChunkStatus};

use crate::{
    chunk_assemble::{AssembleInputs, assemble},
    chunk_codec::{
        ChunkCodec, DecodedColumn, DimensionCodec, InlineCodec, PackedChunk, encode_unloaded,
    },
    chunk_generator::{CenterSnapshot, ChunkGenerator},
    compute_pool::PoolJob,
    region::{RegionColumn, chunk_content},
    worldgen::GeneratedChunk,
    worldgen_features::GenerateOutput,
};

/// 一个区块任务。`generation` 原样带回，宿主拼 `TaskDone` 用。
pub(crate) struct ChunkJob {
    pub(crate) pos: ChunkPos,
    pub(crate) generation: u64,
    pub(crate) work: ChunkWork,
}

/// 任务的内容。
pub(crate) enum ChunkWork {
    /// 解开容器、解析两份 NBT。`facts` 是区块所在维度（决定世界高度和有没有天空光）。
    /// Unpack and parse the NBT; `facts` is the chunk's dimension (its height
    /// and whether it has sky light).
    Decode {
        bytes: Vec<u8>,
        /// 要不要顺手预热这个区块引用的结构起点（生成结构、会刷怪的噪声世界才带）。
        /// Whether to warm the structure starts this chunk references (only for
        /// noise worlds that generate structures and spawn mobs).
        warmup: Option<crate::structure_spawn::SpawnStartWarmup>,
        facts: &'static DimensionFacts,
    },
    /// 把中心推进到 `stage`。`center_snapshot` 和 `neighbors` 是只读的
    /// `Arc<GeneratedChunk>` 快照（计算线程只读，不碰世界状态）。
    /// Advance the center to `stage`; `center_snapshot` and `neighbors` are
    /// read-only `Arc<GeneratedChunk>` snapshots the compute thread only reads.
    Generate {
        generation_time: crate::worldgen_finalize::GenerationTime,
        stage: ChunkStatus,
        center: Option<Box<RegionColumn>>,
        center_snapshot: CenterSnapshot,
        neighbors: Vec<(ChunkPos, Option<Arc<GeneratedChunk>>)>,
        generator: Arc<dyn ChunkGenerator>,
    },
    /// 把收回的盒子编成两份 NBT。盒子只借来读，回执里原样交还。
    Save {
        seq: SaveSeq,
        /// 只写实体，见 `DirectorHost::unload_write`。 / Entities only, see `DirectorHost::unload_write`.
        entities_only: bool,
        column: Box<RegionColumn>,
    },
    /// 生成的末尾阶段和组装共用一份任务。取消时仍能取回原盒子。
    /// The final generation stages and assembly share one job. Cancellation
    /// can still return the original column.
    Assemble {
        column: Option<Box<RegionColumn>>,
        generate: Option<(ChunkStatus, Arc<dyn ChunkGenerator>)>,
        // 装箱让任务枚举保持小，组装输入只在开跑时取出一次。
        // Boxed so the job enum stays small; the inputs are taken once at run.
        inputs: Option<Box<AssembleInputs>>,
    },
}

/// 计算的产物，`ChunkJob::run` 的输出。
pub(crate) enum ChunkOutput {
    Decoded(Result<(DecodedColumn, Vec<u8>), chunk_content::Error>),
    Generated(GenerateOutput),
    Encoded(Result<PackedChunk, String>),
    Assembled(Box<RegionColumn>),
}

/// 送回世界线程的回执。
pub(crate) struct ChunkReply {
    pub(crate) pos: ChunkPos,
    pub(crate) generation: u64,
    pub(crate) outcome: ChunkOutcome,
}

/// 回执的内容。世界线程把它变成 `TaskResult`。
pub(crate) enum ChunkOutcome {
    /// 解析结果 + 原始盘上字节（用于非 full 区块恢复上层内容，读坏时从里面找回实体）。
    Decoded(Result<(DecodedColumn, Vec<u8>), (chunk_content::Error, Vec<u8>)>),
    Generated {
        stage: ChunkStatus,
        output: GenerateOutput,
    },
    /// 生成失败（panic）：中心的半成品已经交给生成器，拿不回来了。
    GenerateFailed { error: String },
    Saved {
        seq: SaveSeq,
        column: Box<RegionColumn>,
        encoded: Result<PackedChunk, String>,
    },
    /// 组装完成：交付柱子。取消时已经在跑的组装也走这里，Director 按过期结果处理。
    /// Assembly finished: the delivered column. An assembly already running
    /// when cancelled also arrives here; the Director treats it as stale.
    Assembled { column: Box<RegionColumn> },
    /// 组装任务 panic：输入已经交给 `assemble` 取不回来了，按 `BadChunk` 走。
    /// The assembly panicked: its inputs were consumed by `assemble` and are
    /// gone; the host routes this to `BadChunk`.
    AssembleFailed { error: String },
    /// 还没开始就被取消。生成任务的半成品原样带回；组装任务的原盒子也原样带回。
    /// Cancelled before starting. A generation task brings its half-built box
    /// back; an assembly task brings its original box back too.
    Cancelled { column: Option<Box<RegionColumn>> },
}

/// 解开 Director 搬运的容器，按区块所在维度 `facts` 的世界高度和天空光解析。内联执行器和
/// 计算池共用这一份。
///
/// Unpack the Director's container and parse it at the height and sky light
/// of the chunk's dimension `facts`. Shared by the inline executor and the pool.
pub(crate) fn decode_packed(
    pos: ChunkPos,
    bytes: &[u8],
    facts: &'static DimensionFacts,
) -> Result<DecodedColumn, chunk_content::Error> {
    let started = Instant::now();
    let result = DimensionCodec(facts).decode_for_load(pos, bytes);
    crate::director_host::record_codec(started);
    result
}

/// 把盒子编成两份 NBT。内联执行器和计算池共用这一份。
pub(crate) fn encode_column(pos: ChunkPos, column: &RegionColumn) -> Result<PackedChunk, String> {
    let started = Instant::now();
    let result = InlineCodec.encode(pos, column);
    crate::director_host::record_codec(started);
    result
}

/// 从头生成一整块，和 Director 一步步派的结果一样，不进世界、不碰宿主的表。给插件的
/// `read_chunk` 用，在它的后台线程上跑。
///
/// Generate a whole chunk from nothing, the same as the Director's step-by-step result, without
/// entering the world or the host's tables. For plugins' `read_chunk`, on its background threads.
pub(crate) struct WholeChunk {
    pub(crate) generator: Arc<dyn ChunkGenerator>,
    pub(crate) config: Arc<crate::world_options::WorldGenConfig>,
    pub(crate) spawn_mobs: bool,
    pub(crate) spawn_monsters: bool,
    pub(crate) time: crate::worldgen_finalize::GenerationTime,
}

impl WholeChunk {
    pub(crate) fn generate(&self, pos: ChunkPos) -> Box<RegionColumn> {
        // 见 `ChunkWork::Generate`。 / See `ChunkWork::Generate`.
        let _built_in = mc_bamboo_data::world_data::bind_built_in();
        let mut inputs = AssembleInputs {
            pos,
            carvers: None,
            feature_deltas: None,
            disk_saved_after_features: false,
            runs_spawn: false,
            disk_upper_bytes: None,
            saved_entities: None,
            generated_light: None,
            generated_structures: None,
            world_gen_config: (*self.config).clone(),
            spawn_mobs: self.spawn_mobs,
            spawn_monsters: self.spawn_monsters,
            generation_time: self.time,
        };
        let mut column = None;
        for stage in ChunkStatus::ALL {
            let carvers = inputs.carvers.clone();
            let made = self
                .generator
                .generate(stage, pos, column.take(), carvers, &[], self.time);
            inputs.carvers = made.terrain.or(inputs.carvers);
            for (at, deltas) in made.deltas {
                debug_assert_eq!(at, pos, "地物只写自己这一块");
                inputs.feature_deltas = Some(deltas);
            }
            // 副本不带光照，但生成期刷怪要看它。
            // The copy carries no light, but spawning during generation looks at it.
            inputs.generated_light = made.light.or(inputs.generated_light);
            inputs.generated_structures = made.structures.or(inputs.generated_structures);
            column = Some(made.column);
        }
        inputs.runs_spawn = inputs.carvers.is_some();
        assemble(column.expect("每一步都交回盒子"), inputs)
    }
}

impl PoolJob for ChunkJob {
    type Output = ChunkOutput;
    type Reply = ChunkReply;

    fn run(&mut self) -> ChunkOutput {
        let pos = self.pos;
        match &mut self.work {
            ChunkWork::Decode {
                bytes,
                facts,
                warmup,
            } => {
                let _scope = mc_bamboo_core::scope_profile::scope("job.decode");
                ChunkOutput::Decoded(decode_packed(pos, bytes, facts).map(|mut decoded| {
                    // 已完工区块在计算池里顺手预编码网络包体，交付后直接进缓存。
                    // Pre-encode the network body on the compute pool for full
                    // decoded chunks so delivery can populate the cache directly.
                    if decoded.persisted_status == ChunkStatus::Full {
                        decoded.column.preencode_body();
                        // 它引用的外部结构起点也趁现在算好，免得自然刷怪在岛线程上重算。
                        // Generate the external structure starts it references now, so
                        // natural spawning does not recompute them on the island thread.
                        if let Some(warmup) = warmup
                            && let Some(tag) =
                                &decoded.column.chunk_column().chunk().archive().structures
                        {
                            warmup.run(pos, tag);
                        }
                    }
                    (decoded, std::mem::take(bytes))
                }))
            }
            ChunkWork::Generate {
                generation_time,
                stage,
                center,
                center_snapshot,
                neighbors,
                generator,
            } => {
                let _scope = mc_bamboo_core::scope_profile::scope("job.generate_other");
                // 世界生成读内置标签，不读这个世界的包改过的那一份：地形、地物、结构起点的
                // 缓存是进程里各个世界共用的，键里没有世界也没有标签的代，读各自的标签会让
                // 两个世界互相拿到对方的结果。
                // World generation reads the built-in tags, not the ones this world's packs
                // changed: the terrain, feature and structure-start caches are shared by
                // every world of the process and keyed by neither world nor tag generation,
                // so reading per-world tags would hand one world the results of another.
                let _built_in = mc_bamboo_data::world_data::bind_built_in();
                let view: Vec<(ChunkPos, Option<Arc<GeneratedChunk>>)> = neighbors
                    .iter()
                    .map(|(pos, snapshot)| (*pos, snapshot.clone()))
                    .collect();
                ChunkOutput::Generated(generator.generate(
                    *stage,
                    pos,
                    center.take(),
                    center_snapshot.clone(),
                    &view,
                    *generation_time,
                ))
            }
            ChunkWork::Save {
                column,
                entities_only,
                ..
            } => {
                let _scope = mc_bamboo_core::scope_profile::scope("job.save");
                ChunkOutput::Encoded(encode_unloaded(pos, column, *entities_only))
            }
            ChunkWork::Assemble {
                column,
                generate,
                inputs,
            } => {
                let _scope = mc_bamboo_core::scope_profile::scope("job.assemble_other");
                let inputs = *inputs.take().expect("assemble inputs present at run");
                if let Some((first, generator)) = generate {
                    // Spawn 的依赖已满足。它和 Full 只传递中心盒子，实际刷怪在装光后做。
                    // Spawn dependencies are ready. Spawn and Full only pass the
                    // center through. Actual spawning follows light installation.
                    let _built_in = mc_bamboo_data::world_data::bind_built_in();
                    for stage in [ChunkStatus::Spawn, ChunkStatus::Full] {
                        if stage == ChunkStatus::Spawn && *first == ChunkStatus::Full {
                            continue;
                        }
                        let output = generator.generate(
                            stage,
                            pos,
                            column.take(),
                            inputs.carvers.clone(),
                            &[],
                            inputs.generation_time,
                        );
                        debug_assert!(
                            output.terrain.is_none()
                                && output.deltas.is_empty()
                                && output.light.is_none()
                                && output.structures.is_none()
                        );
                        *column = Some(output.column);
                    }
                }
                let mut column = assemble(column.take().expect("完工阶段已交回盒子"), inputs);
                let _scope = mc_bamboo_core::scope_profile::scope("job.preencode");
                // 组装完成在计算池里顺手预编码网络包体，避免岛线程发包尖峰。
                // Pre-encode the network body on the compute pool right after
                // assembly to avoid chunk-sending spikes on the island thread.
                column.preencode_body();
                ChunkOutput::Assembled(column)
            }
        }
    }

    fn finish(self, output: Result<ChunkOutput, String>) -> ChunkReply {
        let outcome = match (self.work, output) {
            (ChunkWork::Decode { bytes, .. }, Ok(ChunkOutput::Decoded(result))) => {
                ChunkOutcome::Decoded(result.map_err(|error| (error, bytes)))
            }
            (ChunkWork::Decode { bytes, .. }, Err(error)) => {
                ChunkOutcome::Decoded(Err((chunk_content::Error::Decode(error), bytes)))
            }
            (ChunkWork::Generate { stage, .. }, Ok(ChunkOutput::Generated(output))) => {
                ChunkOutcome::Generated { stage, output }
            }
            (ChunkWork::Generate { .. }, Err(error)) => ChunkOutcome::GenerateFailed { error },
            (ChunkWork::Save { seq, column, .. }, Ok(ChunkOutput::Encoded(encoded))) => {
                ChunkOutcome::Saved {
                    seq,
                    column,
                    encoded,
                }
            }
            (ChunkWork::Save { seq, column, .. }, Err(error)) => ChunkOutcome::Saved {
                seq,
                column,
                encoded: Err(error),
            },
            // `run` 对每种任务只产出对应的那种输出，走不到这里；真走到了也不丢盒子。
            (ChunkWork::Save { seq, column, .. }, Ok(_)) => ChunkOutcome::Saved {
                seq,
                column,
                encoded: Err("mismatched compute output".to_owned()),
            },
            (ChunkWork::Decode { bytes, .. }, Ok(_)) => ChunkOutcome::Decoded(Err((
                chunk_content::Error::Decode("mismatched compute output".to_owned()),
                bytes,
            ))),
            (ChunkWork::Generate { .. }, Ok(_)) => ChunkOutcome::GenerateFailed {
                error: "mismatched compute output".to_owned(),
            },
            (ChunkWork::Assemble { .. }, Ok(ChunkOutput::Assembled(column))) => {
                ChunkOutcome::Assembled { column }
            }
            (ChunkWork::Assemble { .. }, Err(error)) => ChunkOutcome::AssembleFailed { error },
            (ChunkWork::Assemble { .. }, Ok(_)) => ChunkOutcome::AssembleFailed {
                error: "mismatched compute output".to_owned(),
            },
        };
        ChunkReply {
            pos: self.pos,
            generation: self.generation,
            outcome,
        }
    }

    fn cancelled(self) -> ChunkReply {
        let outcome = match self.work {
            ChunkWork::Decode { .. } => ChunkOutcome::Cancelled { column: None },
            ChunkWork::Generate { center, .. } => ChunkOutcome::Cancelled { column: center },
            // 宿主从不取消存盘；万一取消了，照样编码，盒子和快照都不丢。
            ChunkWork::Save {
                seq,
                column,
                entities_only,
            } => {
                let encoded = encode_unloaded(self.pos, &column, entities_only);
                ChunkOutcome::Saved {
                    seq,
                    column,
                    encoded,
                }
            }
            // 组装还没开始就被取消：`run` 没跑过，`inputs` 必在。原盒子既不能
            // 从盘上重读、也不能纯函数重算出来，必须随 `Cancelled` 回执带回
            // （`compute_event` 的 `Some(column)` 分支交回 Director 停放）。
            // 其余输入要么能从盘上重读（`disk_upper_bytes`），要么能由纯函数
            // 重算（CARVERS 快照 / 增量 / 光照 / 结构标签 / 两个标志 / 规则值），
            // 取消时丢弃不会造成不可恢复的数据丢失（见汇报的疑点清单）。
            //
            // Cancelled before the assembly started: `run` never ran, so the
            // inputs are present. The original box is neither re-readable from
            // disk nor pure-recomputable, so it must travel back in the
            // `Cancelled` reply (the `Some(column)` branch in `compute_event`
            // hands it back to the Director to park). Every other input is
            // either re-readable from disk (`disk_upper_bytes`) or
            // pure-recomputable (CARVERS snapshot / deltas / light / structures
            // tag / two flags / rule value), so dropping them on cancellation
            // loses nothing unrecoverable (see the report's open questions).
            ChunkWork::Assemble { column, .. } => ChunkOutcome::Cancelled { column },
        };
        ChunkReply {
            pos: self.pos,
            generation: self.generation,
            outcome,
        }
    }
}

#[cfg(test)]
mod bench_tests {
    use std::{
        collections::BTreeMap,
        time::{Duration, Instant},
    };

    use mc_bamboo_data::blocks;
    use mc_bamboo_world::column::ChunkColumn;

    use super::*;
    use crate::{
        compute_pool::ComputePool,
        region::{RegionColumn, RegionColumnParts},
    };

    #[test]
    fn decoded_reply_returns_the_original_container() {
        let pos = ChunkPos::new(-2, 3);
        let packed = encode_column(pos, &edited_column(7)).unwrap();
        let bytes = packed.pack();
        let original = bytes.as_ptr();
        let mut job = ChunkJob {
            pos,
            generation: 5,
            work: ChunkWork::Decode {
                warmup: None,
                bytes,
                facts: DimensionFacts::of(mc_bamboo_core::DimId::Overworld),
            },
        };
        let output = job.run();
        let ChunkOutcome::Decoded(Ok((_, bytes))) = job.finish(Ok(output)).outcome else {
            panic!("区块解码失败");
        };
        assert_eq!(bytes.as_ptr(), original);
        assert_eq!(PackedChunk::unpack(&bytes).unwrap(), packed);
    }

    /// 一个改过方块的区块：几层石头里散着几种方块，让调色板和 NBT 都不是模板那份。
    fn edited_column(seed: i32) -> Box<RegionColumn> {
        let mut column = ChunkColumn::from_template();
        let chunk = column.chunk_mut();
        let palette = [
            blocks::STONE,
            blocks::GLOWSTONE,
            blocks::DIAMOND_BLOCK,
            blocks::GOLD_BLOCK,
        ];
        for y in -59..-20 {
            for x in 0..16 {
                for z in 0..16 {
                    let index = (x as i32 * 7 + z as i32 * 13 + y * 3 + seed).rem_euclid(4);
                    chunk.set_block(x, y, z, palette[index as usize]);
                }
            }
        }
        RegionColumn::from_parts(RegionColumnParts {
            column: Box::new(column),
            ticks: None,
            block_entities: Default::default(),
            redstone: Default::default(),
            containers: BTreeMap::new(),
            block_items: BTreeMap::new(),
            command_blocks: BTreeMap::new(),
            books: BTreeMap::new(),
            entities: Default::default(),
            poi: Default::default(),
            poi_version_changed: false,
        })
    }

    /// 跑一批任务。`pool` 为 `None` 时内联。返回（世界线程花在提交和收回上的时间, 总墙钟时间）。
    fn run_batch(
        pool: Option<&mut ComputePool<ChunkJob>>,
        jobs: Vec<ChunkJob>,
    ) -> (Duration, Duration) {
        let started = Instant::now();
        match pool {
            None => {
                for mut job in jobs {
                    let output = job.run();
                    let _ = job.finish(Ok(output));
                }
                let elapsed = started.elapsed();
                (elapsed, elapsed)
            }
            Some(pool) => {
                let count = jobs.len();
                for (id, job) in jobs.into_iter().enumerate() {
                    pool.submit(id as u64, 0, job);
                }
                let mut world = started.elapsed();
                let mut received = 0;
                while received < count {
                    // 等待不算世界线程的时间：正式运行时世界线程不等，下一刻开头才收。
                    let Some(_) = pool.recv_timeout(Duration::from_secs(10)) else {
                        panic!("计算池 10 秒内没有回执");
                    };
                    let collect = Instant::now();
                    received += 1;
                    while pool.try_recv().is_some() {
                        received += 1;
                    }
                    world += collect.elapsed();
                }
                (world, started.elapsed())
            }
        }
    }

    /// 编解码吞吐：一批改过方块的区块，内联 vs 4 线程，序列化和解析各量一次。
    /// 只打印数字，不断言快慢：机器上同时跑别的东西时数字会有噪声。
    ///
    /// `cargo test --release -p mc-bamboo-game --lib codec_throughput -- --ignored --nocapture`
    #[test]
    #[ignore = "基准，手动跑"]
    fn codec_throughput_inline_vs_pool() {
        const CHUNKS: i32 = 512;
        let columns: Vec<Box<RegionColumn>> = (0..CHUNKS).map(edited_column).collect();
        let packed: Vec<Vec<u8>> = columns
            .iter()
            .enumerate()
            .map(|(i, column)| {
                encode_column(ChunkPos::new(i as i32, 0), column)
                    .expect("能编码")
                    .pack()
            })
            .collect();
        let average_bytes = packed.iter().map(Vec::len).sum::<usize>() / packed.len();
        println!("{CHUNKS} 个区块，平均每个 {average_bytes} 字节未压缩 NBT");

        // 盒子不能复制：每一批现造，造的时间不算进计时。
        let encode_jobs = |_: &[Box<RegionColumn>]| -> Vec<ChunkJob> {
            (0..CHUNKS)
                .map(|i| ChunkJob {
                    pos: ChunkPos::new(i, 0),
                    generation: 1,
                    work: ChunkWork::Save {
                        entities_only: false,
                        seq: i as u64,
                        column: edited_column(i),
                    },
                })
                .collect()
        };
        let decode_jobs = |packed: &[Vec<u8>]| -> Vec<ChunkJob> {
            packed
                .iter()
                .enumerate()
                .map(|(i, bytes)| ChunkJob {
                    pos: ChunkPos::new(i as i32, 0),
                    generation: 1,
                    work: ChunkWork::Decode {
                        warmup: None,
                        bytes: bytes.clone(),
                        facts: &mc_bamboo_data::dimension::OVERWORLD,
                    },
                })
                .collect()
        };

        let mut pool = ComputePool::new("bench-chunk-worker", 4, Arc::default()).expect("能起线程");
        for (name, kind) in [("序列化", 0), ("解析", 1)] {
            let build = || {
                if kind == 0 {
                    encode_jobs(&columns)
                } else {
                    decode_jobs(&packed)
                }
            };
            // 先各热身一遍。
            let _ = run_batch(None, build());
            let _ = run_batch(Some(&mut pool), build());
            let (inline_world, inline_wall) = run_batch(None, build());
            let (pool_world, pool_wall) = run_batch(Some(&mut pool), build());
            let per = |d: Duration| d.as_secs_f64() * 1e6 / f64::from(CHUNKS);
            println!(
                "{name}：内联 世界线程 {:.1} ms / 墙钟 {:.1} ms（{:.1} us/区块）；\
                 4 线程 世界线程 {:.1} ms / 墙钟 {:.1} ms（{:.1} us/区块）",
                inline_world.as_secs_f64() * 1e3,
                inline_wall.as_secs_f64() * 1e3,
                per(inline_wall),
                pool_world.as_secs_f64() * 1e3,
                pool_wall.as_secs_f64() * 1e3,
                per(pool_wall),
            );
        }
    }
}
