//! 用官方 `SerializableChunkData`、`RegionFile` 和 `NbtIo` 检查存档编解码层。
//!
//! `StorageOracle.java` 在 JVM 里加载官方类（不启动服务端、不接受 EULA），
//! 从 stdin 收一行一个 JSON 请求，stdout 回一行一个 JSON 结果。这里负责出题、
//! 在 Bamboo 里重放，按键比较两个 NBT 复合标签：官方的 `CompoundTag` 用
//! `HashMap`，键序由哈希决定，不能逐字节比。
//!
//! 命令：`cargo run -p mc-bamboo-vanilla -- storage <java 路径>`。

use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer, sign::SignContent};
use mc_bamboo_data::{blocks, version};
use mc_bamboo_nbt::{Accounter, Compression, Tag, read_compressed, read_named};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionPos, open_region},
    chunk_nbt::{ChunkEncodeExtra, decode_bytes, encode_bytes, field},
};
use mc_bamboo_world::{MIN_Y, SECTION_COUNT, WORLD_HEIGHT, store::ChunkStore};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: storage <java> [--show N]";
/// 一次运行里出错时最多打印几条差异。
const DEFAULT_SHOW: usize = 5;

#[derive(Debug, Deserialize)]
struct Response {
    #[allow(dead_code, reason = "the command name is part of the oracle protocol")]
    command: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    canonical: Option<Value>,
    #[serde(default)]
    original: Option<Value>,
    #[serde(default)]
    written: Option<Value>,
    #[serde(default)]
    #[serde(rename = "writtenNbt")]
    written_nbt: Option<String>,
    #[serde(default)]
    nbt: Option<String>,
    #[serde(default)]
    gzip: Option<String>,
    #[serde(default)]
    chunks: Vec<RegionChunk>,
    #[serde(default)]
    status: Option<String>,
    /// 官方容器 codec 严格解码每一段时报的错（`parse` 自己只记日志）。
    #[serde(default)]
    #[serde(rename = "paletteErrors")]
    palette_errors: Vec<String>,
    /// 官方解出来的每个方块段的状态 ID（请求带 `states: true` 时才有）。
    #[serde(default)]
    states: Vec<SectionStates>,
}

/// 一个方块段的 4096 个状态 ID，下标 `(y << 8) | (z << 4) | x`。
#[derive(Debug, Deserialize)]
struct SectionStates {
    y: i32,
    ids: Vec<u32>,
}

#[derive(Debug, Deserialize)]
struct RegionChunk {
    #[allow(dead_code, reason = "coordinates are part of the oracle response")]
    x: i32,
    #[allow(dead_code, reason = "coordinates are part of the oracle response")]
    z: i32,
    #[serde(default)]
    exists: bool,
    #[serde(default)]
    data: Option<String>,
}

#[derive(Debug, Default)]
struct Report {
    checks: usize,
    failures: Vec<String>,
    show: usize,
}

impl Report {
    fn check(&mut self, condition: bool, what: impl Into<String>) {
        self.checks += 1;
        if !condition {
            self.failures.push(what.into());
        }
    }

    fn finish(&self) -> Result<(), String> {
        for failure in self.failures.iter().take(self.show.max(1)) {
            eprintln!("  {failure}");
        }
        if self.failures.is_empty() {
            println!("storage oracle: {} checks passed", self.checks);
            Ok(())
        } else {
            Err(format!(
                "storage oracle: {} of {} checks failed",
                self.failures.len(),
                self.checks
            ))
        }
    }
}

/// 启动官方进程并跑完所有题目。`command` 已经是能运行 `StorageOracle.java` 的命令。
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let show = parse_show(args)?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let logs = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut stdin = child.stdin.take().ok_or("java has no stdin")?;
    let mut report = Report {
        show,
        ..Default::default()
    };

    let mut lines = BufReader::new(stdout).lines();
    let result = run_cases(&mut stdin, &mut lines, &mut report);
    drop(stdin);
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let logs = logs.recv().unwrap_or_default().join("\n");
    if let Err(error) = &result {
        return Err(format!("{error}\n{logs}"));
    }
    if !status.success() {
        return Err(format!("StorageOracle.java failed: {status}\n{logs}"));
    }
    report.finish()
}

/// 测试用的区域目录，结束时删掉，不留大文件在磁盘上。
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!(
            "bamboo-storage-oracle-{name}-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("main")
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn parse_show(args: &[&str]) -> Result<usize, String> {
    match args {
        [] => Ok(DEFAULT_SHOW),
        ["--show", value] => value.parse().map_err(|_| USAGE.to_owned()),
        _ => Err(USAGE.to_owned()),
    }
}

fn ask(
    stdin: &mut impl Write,
    lines: &mut impl Iterator<Item = Result<String, std::io::Error>>,
    request: Value,
) -> Result<Response, String> {
    let mut line = serde_json::to_string(&request).map_err(|error| error.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .map_err(|error| format!("cannot write to java: {error}"))?;
    stdin
        .flush()
        .map_err(|error| format!("cannot flush java stdin: {error}"))?;
    let answer = lines
        .next()
        .ok_or("StorageOracle.java closed stdout unexpectedly")?
        .map_err(|error| format!("cannot read from java: {error}"))?;
    let response: Response =
        serde_json::from_str(&answer).map_err(|error| format!("bad oracle response: {error}"))?;
    if let Some(error) = &response.error {
        return Err(format!("StorageOracle.java: {error}"));
    }
    Ok(response)
}

fn run_cases(
    stdin: &mut impl Write,
    lines: &mut impl Iterator<Item = Result<String, std::io::Error>>,
    report: &mut Report,
) -> Result<(), String> {
    // 1. 官方 `NbtIo.writeCompressed` 写出的 gzip 文件，Bamboo 能读。
    let compressed = ask(stdin, lines, json!({"command": "nbt-io"}))?;
    let gzip = decode_b64(compressed.gzip.as_deref().unwrap_or_default())?;

    let (name, entries) = read_compressed(&gzip, Compression::Gzip, Accounter::unlimited())
        .map_err(|error| format!("Bamboo cannot read official gzip NBT: {error}"))?;
    report.check(name.is_empty(), "official NBT root name is not empty");
    let level = Tag::Compound(entries);
    report.check(
        field(&level, "LevelName") == Some(&Tag::String("竹 bamboo".to_owned())),
        "official LevelName did not survive",
    );
    report.check(
        field(&level, "DataVersion") == Some(&Tag::Int(version::DATA_VERSION)),
        "official DataVersion did not survive",
    );
    report.check(
        field(&level, "words") == Some(&Tag::LongArray(vec![-1, 0, i64::MAX])),
        "official long array did not survive",
    );
    let canonical = canonical_tag(&level);
    report.check(
        compressed.canonical.as_ref() == Some(&canonical),
        format!(
            "official NbtIo canonical JSON differs: {canonical} vs {:?}",
            compressed.canonical
        ),
    );

    // 1b. `/data` 的 `command_storage.dat`：官方 `CommandStorage` 能读回 Bamboo
    //     写出的 `contents`，并按官方 codec 比对整份 NBT。
    let command_storage = Tag::Compound(vec![(
        "contents".to_owned(),
        Tag::Compound(vec![
            (
                "test".to_owned(),
                Tag::Compound(vec![
                    ("Value".to_owned(), Tag::Int(7)),
                    ("Name".to_owned(), Tag::String("hi".to_owned())),
                ]),
            ),
            (
                "alpha".to_owned(),
                Tag::Compound(vec![("Other".to_owned(), Tag::Int(3))]),
            ),
        ]),
    )]);
    let mut nbt_bytes = Vec::new();
    mc_bamboo_nbt::write_named("", &command_storage, &mut nbt_bytes);
    let answer = ask(
        stdin,
        lines,
        json!({"command": "command-storage", "nbt": encode_b64(&nbt_bytes)}),
    )?;
    report.check(
        answer.error.is_none(),
        format!(
            "official CommandStorage rejected Bamboo data: {:?}",
            answer.error
        ),
    );
    report.check(
        answer.canonical.as_ref() == Some(&canonical_tag(&command_storage)),
        "official CommandStorage canonical JSON differs",
    );
    // 官方写出的 `data/<ns>/command_storage.dat` 字节，Bamboo 侧能读回 contents。
    let official_bytes = decode_b64(answer.gzip.as_deref().unwrap_or_default())?;
    let (_name, entries) = mc_bamboo_nbt::read_compressed(
        &official_bytes,
        mc_bamboo_nbt::Compression::Gzip,
        mc_bamboo_nbt::Accounter::uncompressed_quota(),
    )
    .map_err(|error| error.to_string())?;
    let envelope = Tag::Compound(entries);
    let data = mc_bamboo_storage::chunk_nbt::field(&envelope, "data")
        .ok_or("official command storage file has no data")?;
    report.check(
        canonical_tag(data) == canonical_tag(&command_storage),
        "official-written command_storage.dat does not decode to the same contents",
    );

    // 2. Bamboo 写出的区块 NBT，官方 `SerializableChunkData.parse` 能读，
    //    `write()` 回来后按键比较内容。
    for (label, seed) in [("flat", None), ("rich-1", Some(1u64)), ("rich-9", Some(9))] {
        let column = match seed {
            None => flat_column(),
            Some(seed) => rich_column(seed),
        };
        let options = ChunkEncodeExtra {
            chunk_pos: ChunkPos::new(3, -9),
            last_update: 1234,
            inhabited_time: 99,
            ..Default::default()
        };
        let bytes = encode_bytes(&column, &options).map_err(|error| error.to_string())?;
        let answer = ask(
            stdin,
            lines,
            json!({"command": "chunk-read", "nbt": encode_b64(&bytes)}),
        )?;
        report.check(
            answer.status.as_deref() == Some("minecraft:full"),
            format!("{label}: official parse did not report a full chunk"),
        );
        report.check(
            answer.palette_errors.is_empty(),
            format!(
                "{label}: official container codecs rejected Bamboo data: {:?}",
                answer.palette_errors
            ),
        );
        report.check(
            answer.original.as_ref() == answer.written.as_ref(),
            format!("{label}: official parse -> write changed the NBT content"),
        );
        let canonical = canonical_tag(&decode_nbt(&bytes)?);
        report.check(
            answer.original.as_ref() == Some(&canonical),
            format!("{label}: official and Bamboo canonical JSON differ"),
        );

        // 官方再写出的字节，Bamboo 也能读回来，再写出来内容相同。
        let written = decode_b64(answer.written_nbt.as_deref().unwrap_or_default())?;
        let decoded = decode_bytes(&written).map_err(|error| error.to_string())?;
        let again =
            encode_bytes(&decoded.column, &decoded.extra()).map_err(|error| error.to_string())?;
        report.check(
            canonical_tag(&decode_nbt(&written)?) == canonical_tag(&decode_nbt(&again)?),
            format!("{label}: official bytes -> Bamboo -> bytes changed the content"),
        );
    }

    // 3. 官方写出的区块 NBT，Bamboo 读成 ChunkColumn 再写出来按键一致。
    for (label, light_on, entities, sections) in [
        ("full", true, true, json!([])),
        ("dark", false, false, json!([])),
        (
            "lit-edges",
            true,
            false,
            json!([
                {"y": -5, "blocks": [], "sky": encode_b64(&[0x55; 2048])},
                {"y": 20, "blocks": [], "sky": encode_b64(&[0x33; 2048])}
            ]),
        ),
    ] {
        let answer = ask(
            stdin,
            lines,
            json!({
                "command": "chunk-write",
                "x": 3, "z": -9,
                "lightOn": light_on,
                "blockEntities": entities,
                "sections": sections,
            }),
        )?;
        let bytes = decode_b64(answer.nbt.as_deref().unwrap_or_default())?;
        let decoded = decode_bytes(&bytes).map_err(|error| error.to_string())?;
        let mut extra = decoded.extra();
        extra.preserved.extend(decoded.unknown.clone());
        let again = encode_bytes(&decoded.column, &extra).map_err(|error| error.to_string())?;
        // 官方的样例区块只写 `{ id, x/y/z, Items }`；Bamboo 按
        // `LevelChunk.getBlockEntityNbtForSaving` 补 `components` 和 `keepPacked`，
        // 所以比之前把这两个键规范化到官方那一份里，其它键一个都不能变。
        let expected = with_required_block_entity_metadata(&decode_nbt(&bytes)?);
        report.check(
            canonical_tag(&expected) == canonical_tag(&decode_nbt(&again)?),
            format!("{label}: official chunk -> Bamboo -> bytes changed the content"),
        );
        report.check(
            answer.canonical.as_ref() == Some(&canonical_tag(&decode_nbt(&bytes)?)),
            format!("{label}: official canonical JSON differs from Bamboo's"),
        );
        report.check(
            decoded.light_on == light_on,
            format!("{label}: isLightOn was lost"),
        );
        // 放进 ChunkStore 后按世界坐标读数和原来一致。
        let mut store = ChunkStore::flat();
        store
            .insert_column(decoded.chunk_pos, decoded.column)
            .map_err(|_| format!("{label}: cannot insert the decoded column"))?;
        let original = decode_bytes(&bytes).map_err(|error| error.to_string())?;
        for x in 0..16 {
            for y in [-64, -61, -60, 0, 319] {
                for z in 0..16 {
                    let pos = BlockPos::new(
                        decoded.chunk_pos.x * 16 + x,
                        y,
                        decoded.chunk_pos.z * 16 + z,
                    );
                    let local_x = x as usize;
                    let local_z = z as usize;
                    report.check(
                        store.block(pos)
                            == Some(original.column.chunk().block(local_x, y, local_z)),
                        format!("{label}: block differs at {pos:?}"),
                    );
                }
            }
        }
    }

    // 3b. 带属性的非默认方块状态，两个方向都比到每一格。
    // 3b. Non-default block states, checked cell by cell in both directions.
    check_block_state_palettes(stdin, lines, report)?;
    check_lenient_palette_entries(stdin, lines, report)?;

    // 4. 三种压缩的内置／外置区块，双向对拍。
    // 4. Cross-read inline and external chunks with all three compression modes.
    let external_pos = ChunkPos::new(-35, 7);
    let external_payload = padded_full_chunk(external_pos)?;
    for compression in RegionCompression::ALL {
        let id = i32::from(compression.id());
        let case = format!("compression {id}");

        // Bamboo 写、官方读。
        let dir = TempDir::new(&format!("bamboo-write-{id}"))?;
        let payload_a = sample_bytes(1);
        let payload_b = sample_bytes(2);
        {
            let mut region = open_region(&dir.0, RegionPos { x: 0, z: 0 }, compression)
                .map_err(|error| error.to_string())?;
            region
                .write(ChunkPos::new(1, 2), Some(&payload_a), 100)
                .map_err(|error| error.to_string())?;
            region
                .write(ChunkPos::new(3, 4), Some(&payload_b), 200)
                .map_err(|error| error.to_string())?;
            // 改大第一个区块：验证新扇区不会盖住第二个区块。
            let bigger = sample_bytes(3);
            region
                .write(ChunkPos::new(1, 2), Some(&bigger), 300)
                .map_err(|error| error.to_string())?;
            report.check(
                region
                    .read(ChunkPos::new(3, 4), 1 << 20)
                    .map_err(|error| error.to_string())?
                    == Some(payload_b.clone()),
                format!("{case}: sector resize overwrote its neighbor"),
            );
            let answer = ask(
                stdin,
                lines,
                json!({
                    "command": "region-read",
                    "dir": dir.0.to_string_lossy(),
                    "x": 0, "z": 0,
                    "positions": [
                        {"x": 1, "z": 2}, {"x": 3, "z": 4}, {"x": 9, "z": 9}
                    ]
                }),
            )?;
            report.check(
                answer.chunks.len() == 3,
                format!(
                    "{case}: official region-read returned {} chunks",
                    answer.chunks.len()
                ),
            );
            report.check(
                answer.chunks.first().is_some_and(|chunk| chunk.exists),
                format!("{case}: official RegionFile does not see chunk (1, 2)"),
            );
            report.check(
                answer
                    .chunks
                    .first()
                    .and_then(|chunk| chunk.data.as_deref())
                    .and_then(|data| decode_b64(data).ok())
                    == Some(bigger),
                format!("{case}: official RegionFile read different bytes"),
            );
            report.check(
                answer.chunks.get(2).is_some_and(|chunk| !chunk.exists),
                format!("{case}: official RegionFile invented an empty chunk"),
            );
        }

        // 官方写、Bamboo 读。
        let dir = TempDir::new(&format!("official-write-{id}"))?;
        let payload = sample_bytes(4);
        ask(
            stdin,
            lines,
            json!({
                "command": "region-write",
                "dir": dir.0.to_string_lossy(),
                "x": 5, "z": -33,
                "compression": id,
                "chunks": [
                    {"x": 5, "z": -33, "data": encode_b64(&payload)},
                    {"x": 6, "z": -33, "data": encode_b64(&sample_bytes(5))}
                ]
            }),
        )?;
        {
            let mut region = open_region(&dir.0, RegionPos::of(ChunkPos::new(5, -33)), compression)
                .map_err(|error| error.to_string())?;
            report.check(
                region
                    .read(ChunkPos::new(5, -33), 1 << 20)
                    .map_err(|error| error.to_string())?
                    == Some(payload),
                format!("{case}: Bamboo cannot read the official region file"),
            );
            report.check(
                region
                    .read(ChunkPos::new(6, -33), 1 << 20)
                    .map_err(|error| error.to_string())?
                    == Some(sample_bytes(5)),
                format!("{case}: Bamboo cannot read the second official chunk"),
            );
        }
        check_external_region(
            stdin,
            lines,
            report,
            compression,
            external_pos,
            &external_payload,
        )?;
    }

    Ok(())
}

/// 一柱的全部方块，下标 `段 * 4096 + ((y << 8) | (z << 4) | x)`，从世界最低段往上。
///
/// Every block of a column, indexed `section * 4096 + ((y << 8) | (z << 4) | x)`.
type ColumnCells = Vec<u32>;

const SECTION_CELLS: usize = 4096;

/// 区块调色板里的方块状态（`BlockState.CODEC`）：Bamboo 写、官方读，官方写、Bamboo 读，
/// 以前 Bamboo 写的 `{ Name, Properties }` 还能读。三个区块：
///
/// - `every-state`：35723 个状态每个一格，覆盖全部非默认状态；
/// - `terrain`：真实噪声地形跑完全部地物（树、草、花、矿……），上面再摆一层楼梯、
///   台阶、含水方块、红石线、朝向方块；
/// - `rich-1`：上面已有的随机区块，只有默认状态，作对照。
///
/// 每一格都比状态 ID，同时要求官方容器 codec 严格解码不报任何错（`parse` 本身对
/// 调色板错误只写日志、用部分结果继续）。
///
/// Block states in chunk palettes (`BlockState.CODEC`) in both directions, plus old
/// Bamboo `{ Name, Properties }` palettes. Every cell is compared by state id and the
/// official container codecs must decode every section strictly without errors.
fn check_block_state_palettes(
    stdin: &mut impl Write,
    lines: &mut impl Iterator<Item = Result<String, std::io::Error>>,
    report: &mut Report,
) -> Result<(), String> {
    let terrain = terrain_with_showcase()?;
    let cases: [(&str, ColumnCells); 2] =
        [("every-state", every_state_cells()), ("terrain", terrain)];
    for (label, cells) in &cases {
        let column = column_from_cells(cells)?;
        let non_default = cells
            .iter()
            .filter(|&&state| {
                mc_bamboo_data::block_of_state(state)
                    .is_some_and(|block| block.default_state != state)
            })
            .count();
        report.check(
            non_default > 0,
            format!("{label}: the case has no non-default states"),
        );
        let options = ChunkEncodeExtra {
            chunk_pos: ChunkPos::new(-6, 11),
            ..Default::default()
        };
        let bytes = encode_bytes(&column, &options).map_err(|error| error.to_string())?;

        // Bamboo 写、官方读：严格解码无错，每一格的状态 ID 相同，`write()` 回来内容不变。
        // Bamboo writes, vanilla reads: no strict-decode errors, same id in every cell.
        let answer = ask(
            stdin,
            lines,
            json!({"command": "chunk-read", "nbt": encode_b64(&bytes), "states": true}),
        )?;
        report.check(
            answer.palette_errors.is_empty(),
            format!(
                "{label}: official codecs rejected {} Bamboo sections, first: {:?}",
                answer.palette_errors.len(),
                answer.palette_errors.first()
            ),
        );
        report.check(
            answer.original.as_ref() == answer.written.as_ref(),
            format!("{label}: official parse -> write changed the NBT content"),
        );
        let differing = differing_cells(cells, &answer.states);
        report.check(
            differing.0 == 0,
            format!(
                "{label}: {} cells differ after the official parse, first {:?}",
                differing.0, differing.1
            ),
        );

        // 官方再写出的字节，Bamboo 读回每一格都相同。
        // Vanilla's rewrite reads back into the same cells in Bamboo.
        let written = decode_b64(answer.written_nbt.as_deref().unwrap_or_default())?;
        let decoded = decode_bytes(&written).map_err(|error| error.to_string())?;
        let back = cells_of(&decoded.column);
        let mismatched = back.iter().zip(cells).filter(|(a, b)| a != b).count();
        report.check(
            mismatched == 0,
            format!("{label}: {mismatched} cells differ after official write -> Bamboo read"),
        );

        // 官方从同样的状态 ID 自己造区块写出来，Bamboo 读回每一格相同，再写出来和官方
        // 写的内容按键一致（调色板项的形状也一样）。
        // Vanilla builds the same cells from scratch; Bamboo reads them back and its
        // rewrite matches vanilla's NBT key by key, palette entry shapes included.
        let sections: Vec<Value> = cells
            .chunks(SECTION_CELLS)
            .enumerate()
            .filter(|(_, ids)| ids.iter().any(|&id| id != blocks::AIR))
            .map(|(index, ids)| json!({"y": index as i32 + MIN_Y / 16, "ids": ids}))
            .collect();
        let official = ask(
            stdin,
            lines,
            json!({"command": "chunk-from-states", "x": -6, "z": 11, "sections": sections}),
        )?;
        report.check(
            official.palette_errors.is_empty(),
            format!("{label}: official chunk fails its own strict decode"),
        );
        let official_bytes = decode_b64(official.nbt.as_deref().unwrap_or_default())?;
        let decoded = decode_bytes(&official_bytes).map_err(|error| error.to_string())?;
        let back = cells_of(&decoded.column);
        let mismatched = back.iter().zip(cells).filter(|(a, b)| a != b).count();
        report.check(
            mismatched == 0,
            format!("{label}: {mismatched} cells differ after official build -> Bamboo read"),
        );
        let mut extra = decoded.extra();
        extra.preserved.extend(decoded.unknown.clone());
        let again = encode_bytes(&decoded.column, &extra).map_err(|error| error.to_string())?;
        report.check(
            official.canonical.as_ref() == Some(&canonical_tag(&decode_nbt(&again)?)),
            format!("{label}: official chunk -> Bamboo -> bytes changed the content"),
        );

        // 以前 Bamboo 写的 `{ Name, Properties }`：官方不认（证明上面的检查抓得住），
        // Bamboo 照样读回每一格，重新写盘换成官方认的写法。
        // Old Bamboo `{ Name, Properties }` palettes: vanilla rejects them (so the checks
        // above can fail), Bamboo still reads every cell and rewrites them in the 26.3 form.
        let mut legacy = decode_nbt(&bytes)?;
        let renamed = rename_palette_keys(&mut legacy);
        report.check(
            renamed > 0,
            format!("{label}: no compound palette entries to rename"),
        );
        let mut legacy_bytes = Vec::new();
        mc_bamboo_nbt::write_named("", &legacy, &mut legacy_bytes);
        let rejected = ask(
            stdin,
            lines,
            json!({"command": "chunk-read", "nbt": encode_b64(&legacy_bytes),
                   "includeCanonical": false, "states": true}),
        )?;
        // 官方 `parse` 不抛异常，用部分结果继续：看它实际读错了多少格。
        // Vanilla `parse` does not throw and keeps partial results: count the damage.
        let damaged = differing_cells(cells, &rejected.states).0;
        report.check(
            !rejected.palette_errors.is_empty(),
            format!("{label}: official codecs accepted the old Name/Properties palette"),
        );
        let old = decode_bytes(&legacy_bytes).map_err(|error| error.to_string())?;
        let back = cells_of(&old.column);
        let mismatched = back.iter().zip(cells).filter(|(a, b)| a != b).count();
        report.check(
            mismatched == 0,
            format!("{label}: {mismatched} cells differ reading the old Bamboo palette"),
        );
        let resaved = encode_bytes(&old.column, &old.extra()).map_err(|error| error.to_string())?;
        report.check(
            resaved == bytes,
            format!("{label}: re-saving an old Bamboo chunk did not give the 26.3 bytes"),
        );
        println!(
            "block states {label}: cells={}, non_default={non_default}, renamed_entries={renamed}, \
             official_errors_on_old_keys={}, official_cells_wrong_on_old_keys={damaged}",
            cells.len(),
            rejected.palette_errors.len()
        );
        if let Some(first) = rejected.palette_errors.first() {
            println!("  old keys, first official error: {first:.160}");
        }
    }
    Ok(())
}

/// 一种改写过的调色板项：原状态、怎么改、期望读成什么。
///
/// One rewritten palette entry: the original state, the edit, and the expected result.
struct LenientCase {
    label: &'static str,
    state: u32,
    edit: fn(&mut Vec<(String, Tag)>),
    expected: u32,
}

/// 方块默认状态上改几个属性（取值是规范写法）。
///
/// The block's default state with some properties set to canonical values.
fn state_with(default: u32, properties: &[(&str, &str)]) -> Result<u32, String> {
    properties
        .iter()
        .try_fold(
            mc_bamboo_blocks::BlockState(default),
            |state, (name, value)| {
                state
                    .try_with_text(name, value)
                    .ok_or_else(|| format!("no {name}={value} on state {default}"))
            },
        )
        .map(|state| state.0)
}

/// 调色板项里某个属性的值换掉；`None` 表示删掉这个属性。
///
/// Replace (or with `None`, remove) one property of a palette entry.
fn set_property(entry: &mut [(String, Tag)], name: &str, value: Option<Tag>) {
    let Some(properties) = entry
        .iter_mut()
        .find_map(|(key, properties)| match properties {
            Tag::Compound(properties) if key == "properties" => Some(properties),
            _ => None,
        })
    else {
        return;
    };
    properties.retain(|(key, _)| key != name);
    if let Some(value) = value {
        properties.push((name.to_owned(), value));
    }
}

fn text(value: &str) -> Tag {
    Tag::String(value.to_owned())
}

/// 官方 `BlockState.CODEC` 的宽松读法：每段只放一个非默认状态，把它的调色板项改成手写
/// 数据里会出现的样子（整数带前导零或正号、超出范围、缺属性、枚举值不认识、值不是字符串、
/// 多余的键、没有命名空间、`properties` 不是复合标签），官方和 Bamboo 读出来的每一格必须
/// 相同，并且等于期望的状态；官方严格解码也不能报错（这些都是 `orElseGet` 取默认值）。
///
/// The lenient side of `BlockState.CODEC`: one non-default state per section, its palette
/// entry rewritten the way hand-edited data might be (leading zero or plus sign on an
/// integer, out of range, missing property, unknown enum value, non-string value, extra
/// key, no namespace, non-compound `properties`). Vanilla and Bamboo must agree on every
/// cell and match the expected state, and the strict official decode must not report errors.
fn check_lenient_palette_entries(
    stdin: &mut impl Write,
    lines: &mut impl Iterator<Item = Result<String, std::io::Error>>,
    report: &mut Report,
) -> Result<(), String> {
    let wheat = |age: &str| state_with(blocks::WHEAT, &[("age", age)]);
    let stairs = |properties: &[(&str, &str)]| state_with(blocks::OAK_STAIRS, properties);
    let log = |axis: &str| state_with(blocks::OAK_LOG, &[("axis", axis)]);
    let wire = |power: &str| state_with(blocks::REDSTONE_WIRE, &[("power", power)]);
    let cases = [
        LenientCase {
            label: "integer with a leading zero",
            state: wheat("7")?,
            edit: |entry| set_property(entry, "age", Some(text("07"))),
            expected: wheat("7")?,
        },
        LenientCase {
            label: "integer with a plus sign",
            state: wheat("5")?,
            edit: |entry| set_property(entry, "age", Some(text("+5"))),
            expected: wheat("5")?,
        },
        LenientCase {
            label: "integer out of range",
            state: wheat("7")?,
            edit: |entry| set_property(entry, "age", Some(text("8"))),
            expected: blocks::WHEAT,
        },
        LenientCase {
            label: "integer with a space",
            state: wheat("3")?,
            edit: |entry| set_property(entry, "age", Some(text(" 3"))),
            expected: blocks::WHEAT,
        },
        LenientCase {
            label: "zero-padded redstone power",
            state: wire("9")?,
            edit: |entry| set_property(entry, "power", Some(text("009"))),
            expected: wire("9")?,
        },
        LenientCase {
            label: "missing property",
            state: log("x")?,
            edit: |entry| set_property(entry, "axis", None),
            expected: blocks::OAK_LOG,
        },
        LenientCase {
            label: "enum value in the wrong case",
            state: log("z")?,
            edit: |entry| set_property(entry, "axis", Some(text("Z"))),
            expected: blocks::OAK_LOG,
        },
        LenientCase {
            label: "unknown enum value",
            state: stairs(&[("facing", "east"), ("half", "top")])?,
            edit: |entry| set_property(entry, "facing", Some(text("up"))),
            expected: stairs(&[("half", "top")])?,
        },
        LenientCase {
            label: "non-string enum value",
            state: stairs(&[("facing", "east"), ("half", "top")])?,
            edit: |entry| set_property(entry, "half", Some(Tag::Byte(1))),
            expected: stairs(&[("facing", "east")])?,
        },
        LenientCase {
            label: "boolean written as a byte",
            state: stairs(&[("facing", "west"), ("waterlogged", "true")])?,
            edit: |entry| set_property(entry, "waterlogged", Some(Tag::Byte(1))),
            expected: stairs(&[("facing", "west")])?,
        },
        LenientCase {
            label: "extra property key",
            state: wire("15")?,
            edit: |entry| set_property(entry, "bogus", Some(text("x"))),
            expected: wire("15")?,
        },
        LenientCase {
            label: "name without a namespace",
            state: stairs(&[("facing", "east")])?,
            edit: |entry| {
                for (key, value) in entry.iter_mut() {
                    if key == "id" {
                        *value = text("oak_stairs");
                    }
                }
            },
            expected: stairs(&[("facing", "east")])?,
        },
        LenientCase {
            label: "properties that are not a compound",
            state: stairs(&[("facing", "east")])?,
            edit: |entry| {
                for (key, value) in entry.iter_mut() {
                    if key == "properties" {
                        *value = text("facing=east");
                    }
                }
            },
            expected: blocks::OAK_STAIRS,
        },
    ];

    // 第 i 个题放在第 i 段的第 0 格，其余是空气，调色板里只有这一个复合项。
    // Case i sits in cell 0 of section i; everything else is air, so each palette has
    // exactly one compound entry.
    let mut cells = vec![blocks::AIR; SECTION_COUNT * SECTION_CELLS];
    let mut expected = cells.clone();
    for (index, case) in cases.iter().enumerate() {
        cells[index * SECTION_CELLS] = case.state;
        expected[index * SECTION_CELLS] = case.expected;
    }
    let column = column_from_cells(&cells)?;
    let options = ChunkEncodeExtra {
        chunk_pos: ChunkPos::new(4, -2),
        ..Default::default()
    };
    let bytes = encode_bytes(&column, &options).map_err(|error| error.to_string())?;
    let mut root = decode_nbt(&bytes)?;
    let mut edited = 0;
    for (index, case) in cases.iter().enumerate() {
        let y = (MIN_Y / 16) as i8 + index as i8;
        let entries = section_palette_compounds(&mut root, y);
        report.check(
            entries.len() == 1,
            format!(
                "lenient {}: section {y} has {} compound palette entries, want 1",
                case.label,
                entries.len()
            ),
        );
        for entry in entries {
            (case.edit)(entry);
            edited += 1;
        }
    }
    let mut edited_bytes = Vec::new();
    mc_bamboo_nbt::write_named("", &root, &mut edited_bytes);

    let answer = ask(
        stdin,
        lines,
        json!({"command": "chunk-read", "nbt": encode_b64(&edited_bytes),
               "includeCanonical": false, "states": true}),
    )?;
    report.check(
        answer.palette_errors.is_empty(),
        format!(
            "lenient: official codecs reported {} errors, first: {:?}",
            answer.palette_errors.len(),
            answer.palette_errors.first()
        ),
    );
    let bamboo = decode_bytes(&edited_bytes).map_err(|error| error.to_string())?;
    let bamboo_cells = cells_of(&bamboo.column);
    for (index, case) in cases.iter().enumerate() {
        let slot = index * SECTION_CELLS;
        let official = answer
            .states
            .iter()
            .find(|section| section.y == MIN_Y / 16 + index as i32)
            .and_then(|section| section.ids.first().copied());
        report.check(
            official == Some(case.expected),
            format!(
                "lenient {}: vanilla read {official:?}, expected {}",
                case.label, case.expected
            ),
        );
        report.check(
            bamboo_cells[slot] == case.expected,
            format!(
                "lenient {}: Bamboo read {}, expected {}",
                case.label, bamboo_cells[slot], case.expected
            ),
        );
    }
    let (vanilla_differs, first) = differing_cells(&expected, &answer.states);
    report.check(
        vanilla_differs == 0,
        format!("lenient: {vanilla_differs} cells differ in the official read, first {first:?}"),
    );
    let bamboo_differs = bamboo_cells
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .count();
    report.check(
        bamboo_differs == 0,
        format!("lenient: {bamboo_differs} cells differ in the Bamboo read"),
    );
    println!(
        "lenient palette entries: cases={}, edited_entries={edited}, official_errors={}",
        cases.len(),
        answer.palette_errors.len()
    );
    Ok(())
}

/// 第 `y` 段方块调色板里的复合项。
///
/// The compound entries of section `y`'s block palette.
fn section_palette_compounds(root: &mut Tag, y: i8) -> Vec<&mut Vec<(String, Tag)>> {
    let mut out = Vec::new();
    let Tag::Compound(entries) = root else {
        return out;
    };
    for (key, value) in entries.iter_mut() {
        let (true, Tag::List(sections)) = (key == "sections", value) else {
            continue;
        };
        for section in sections {
            let Tag::Compound(fields) = section else {
                continue;
            };
            if !fields
                .iter()
                .any(|(name, value)| name == "Y" && *value == Tag::Byte(y))
            {
                continue;
            }
            for (name, container) in fields.iter_mut() {
                let (true, Tag::Compound(container)) = (name == "block_states", container) else {
                    continue;
                };
                for (name, palette) in container.iter_mut() {
                    let (true, Tag::List(items)) = (name == "palette", palette) else {
                        continue;
                    };
                    out.extend(items.iter_mut().filter_map(|item| match item {
                        Tag::Compound(state) => Some(state),
                        _ => None,
                    }));
                }
            }
        }
    }
    out
}

/// 35723 个状态各占一格，从最低段的第 0 格往上依次排，剩下的是空气。
fn every_state_cells() -> ColumnCells {
    let mut cells = vec![blocks::AIR; SECTION_COUNT * SECTION_CELLS];
    for state in 0..blocks::TOTAL_STATES {
        cells[state as usize] = state;
    }
    cells
}

/// 一个跑完全部地物的真实噪声地形区块（种子 2026，取第一个树叶够多的区块），再在
/// y = 200 往上摆一批带属性的方块：每种方块的全部状态（最多 400 个）依次铺开。
///
/// A real noise-terrain chunk with every feature placed (seed 2026, the first chunk with
/// enough leaves), with a showcase of property-heavy blocks laid out from y = 200 up.
fn terrain_with_showcase() -> Result<ColumnCells, String> {
    use mc_bamboo_game::world_options::{LevelType, WorldGenConfig};
    const ALL_STEPS: i32 = (1 << 11) - 1;
    let config = WorldGenConfig {
        seed: 2026,
        level_type: LevelType::Normal,
        generate_structures: false,
        ..WorldGenConfig::default()
    };
    let mut found = None;
    for (cx, cz) in [
        (0, 0),
        (3, -2),
        (-5, 4),
        (8, 8),
        (-12, -7),
        (20, 3),
        (-30, 15),
        (40, -40),
    ] {
        let result = mc_bamboo_game::worldgen_features::game_features_with_mask(
            &config, cx, cz, None, ALL_STEPS,
        )
        .map_err(|error| format!("terrain ({cx}, {cz}): {error}"))?;
        let layers = &result.blocks[mc_bamboo_worldgen::feature::CENTER];
        let leaves = layers
            .iter()
            .flatten()
            .filter(|&&state| {
                mc_bamboo_data::block_of_state(u32::from(state))
                    .is_some_and(|block| block.name.ends_with("_leaves"))
            })
            .count();
        if leaves >= 40 {
            found = Some((cx, cz, layers.clone(), leaves));
            break;
        }
    }
    let (cx, cz, layers, leaves) = found.ok_or("no candidate chunk of seed 2026 has trees")?;
    println!("block states terrain: seed 2026 chunk ({cx}, {cz}), {leaves} leaf blocks");
    let mut cells = vec![blocks::AIR; SECTION_COUNT * SECTION_CELLS];
    for (layer, row) in layers.iter().enumerate() {
        let (section, local_y) = (layer / 16, layer % 16);
        for x in 0..16 {
            for z in 0..16 {
                cells[section * SECTION_CELLS + (local_y << 8 | z << 4 | x)] =
                    u32::from(row[x * 16 + z]);
            }
        }
    }
    let showcase = [
        "minecraft:oak_stairs",
        "minecraft:stone_brick_stairs",
        "minecraft:oak_slab",
        "minecraft:cobblestone_wall",
        "minecraft:redstone_wire",
        "minecraft:repeater",
        "minecraft:comparator",
        "minecraft:observer",
        "minecraft:piston",
        "minecraft:sticky_piston",
        "minecraft:furnace",
        "minecraft:chest",
        "minecraft:oak_leaves",
        "minecraft:oak_log",
        "minecraft:oak_door",
        "minecraft:oak_trapdoor",
        "minecraft:oak_fence",
        "minecraft:glass_pane",
        "minecraft:lantern",
        "minecraft:water",
        "minecraft:wheat",
        "minecraft:note_block",
        "minecraft:rail",
        "minecraft:ladder",
    ];
    let mut next = (200 - MIN_Y) as usize * 256;
    for name in showcase {
        let block =
            mc_bamboo_data::block_by_name(name).ok_or_else(|| format!("no block {name}"))?;
        let id = mc_bamboo_data::block_id_of_state(block.first_state).ok_or("block has no id")?;
        let count = mc_bamboo_data::state_count(id).min(400);
        for state in block.first_state..block.first_state + count {
            let layer = next / 256;
            let (x, z) = (next % 16, next / 16 % 16);
            cells[layer / 16 * SECTION_CELLS + ((layer % 16) << 8 | z << 4 | x)] = state;
            next += 1;
        }
    }
    Ok(cells)
}

/// 按格子数组拼一个区块束：每段的调色板按首次出现的顺序，群系全是平原，不带光照。
fn column_from_cells(cells: &[u32]) -> Result<Box<mc_bamboo_world::column::ChunkColumn>, String> {
    use mc_bamboo_world::{
        column::{ChunkColumn, ChunkColumnParts, SectionParts},
        palette::{disk_bits, disk_data_len, write_disk_index},
    };
    let mut parts = ChunkColumnParts::default();
    for section in cells.chunks(SECTION_CELLS) {
        let mut palette: Vec<u32> = Vec::new();
        let mut indices = Vec::with_capacity(SECTION_CELLS);
        for &state in section {
            let index = match palette.iter().position(|&known| known == state) {
                Some(index) => index,
                None => {
                    palette.push(state);
                    palette.len() - 1
                }
            };
            indices.push(index as u32);
        }
        let bits = disk_bits(palette.len(), false);
        let mut data = vec![0u64; disk_data_len(SECTION_CELLS, bits)];
        if bits != 0 {
            for (cell, &index) in indices.iter().enumerate() {
                write_disk_index(&mut data, bits, cell, index);
            }
        }
        parts.sections.push(SectionParts {
            block_palette: palette,
            block_data: data,
            biome_palette: vec![mc_bamboo_data::registries::biome::PLAINS as u32],
            biome_data: Vec::new(),
        });
    }
    ChunkColumn::from_parts(parts)
        .map(Box::new)
        .map_err(|error| format!("cannot build the column: {error}"))
}

/// 区块束的全部方块，下标同 [`ColumnCells`]。
fn cells_of(column: &mc_bamboo_world::column::ChunkColumn) -> ColumnCells {
    let mut cells = vec![blocks::AIR; SECTION_COUNT * SECTION_CELLS];
    for (index, cell) in cells.iter_mut().enumerate() {
        let (section, local) = (index / SECTION_CELLS, index % SECTION_CELLS);
        let y = MIN_Y + (section * 16 + (local >> 8)) as i32;
        *cell = column.chunk().block(local & 15, y, local >> 4 & 15);
    }
    cells
}

/// 官方导出的段和期望的格子比：返回不同的格数和第一处 `(段 y, 下标, 期望, 官方)`。
fn differing_cells(
    cells: &[u32],
    states: &[SectionStates],
) -> (usize, Option<(i32, usize, u32, u32)>) {
    let mut count = 0;
    let mut first = None;
    let mut seen = 0;
    for section in states {
        let Some(slot) = usize::try_from(section.y - MIN_Y / 16)
            .ok()
            .filter(|&slot| slot < SECTION_COUNT)
        else {
            count += section.ids.len();
            continue;
        };
        seen += 1;
        let expected = &cells[slot * SECTION_CELLS..(slot + 1) * SECTION_CELLS];
        if section.ids.len() != SECTION_CELLS {
            count += SECTION_CELLS;
            continue;
        }
        for (index, (&want, &got)) in expected.iter().zip(&section.ids).enumerate() {
            if want != got {
                count += 1;
                first.get_or_insert((section.y, index, want, got));
            }
        }
    }
    if seen != SECTION_COUNT {
        count += (SECTION_COUNT - seen.min(SECTION_COUNT)) * SECTION_CELLS;
    }
    (count, first)
}

/// 把调色板里复合标签项的 `id` / `properties` 改回以前 Bamboo 写的 `Name` / `Properties`，
/// 返回改了几项。
fn rename_palette_keys(root: &mut Tag) -> usize {
    let mut renamed = 0;
    let Tag::Compound(entries) = root else {
        return 0;
    };
    for (key, value) in entries.iter_mut() {
        let (true, Tag::List(sections)) = (key == "sections", value) else {
            continue;
        };
        for section in sections {
            let Tag::Compound(fields) = section else {
                continue;
            };
            for (name, container) in fields.iter_mut() {
                let (true, Tag::Compound(container)) = (name == "block_states", container) else {
                    continue;
                };
                for (name, palette) in container.iter_mut() {
                    let (true, Tag::List(items)) = (name == "palette", palette) else {
                        continue;
                    };
                    for item in items {
                        let Tag::Compound(state) = item else {
                            continue;
                        };
                        for (key, _) in state.iter_mut() {
                            match key.as_str() {
                                "id" => *key = "Name".to_owned(),
                                "properties" => *key = "Properties".to_owned(),
                                _ => {}
                            }
                        }
                        renamed += 1;
                    }
                }
            }
        }
    }
    renamed
}

fn padded_full_chunk(pos: ChunkPos) -> Result<Vec<u8>, String> {
    let padding = sample_bytes_with_len(42, 1 << 20);
    let extra = ChunkEncodeExtra {
        chunk_pos: pos,
        preserved: vec![(
            "BambooOraclePadding".to_owned(),
            Tag::ByteArray(padding.into_iter().map(|byte| byte as i8).collect()),
        )],
        ..Default::default()
    };
    encode_bytes(&rich_column(7), &extra).map_err(|error| error.to_string())
}

fn check_external_region(
    stdin: &mut impl Write,
    lines: &mut impl Iterator<Item = Result<String, std::io::Error>>,
    report: &mut Report,
    compression: RegionCompression,
    pos: ChunkPos,
    payload: &[u8],
) -> Result<(), String> {
    let id = compression.id();
    let path = format!("c.{}.{}.mcc", pos.x, pos.z);
    let bamboo = TempDir::new(&format!("bamboo-external-{id}"))?;
    let official = TempDir::new(&format!("official-external-{id}"))?;

    let open = |dir: &TempDir| {
        open_region(&dir.0, RegionPos::of(pos), compression).map_err(|error| error.to_string())
    };
    {
        let mut region = open(&bamboo)?;
        region
            .write(pos, Some(payload), 1)
            .and_then(|()| region.sync())
            .map_err(|error| error.to_string())?;
    }
    report.check(
        bamboo.0.join(&path).is_file(),
        format!("{id}: Bamboo .mcc missing"),
    );
    let response = ask(
        stdin,
        lines,
        json!({"command": "region-read", "dir": bamboo.0.to_string_lossy(),
               "x": pos.x, "z": pos.z, "positions": [{"x": pos.x, "z": pos.z}]}),
    )?;
    let java_read = response
        .chunks
        .first()
        .and_then(|chunk| chunk.data.as_deref());
    report.check(
        java_read.and_then(|data| decode_b64(data).ok()).as_deref() == Some(payload),
        format!("{id}: official RegionFile did not read the Bamboo .mcc payload"),
    );
    ask(
        stdin,
        lines,
        json!({"command": "region-write", "dir": official.0.to_string_lossy(),
               "x": pos.x, "z": pos.z, "compression": id,
               "chunks": [{"x": pos.x, "z": pos.z, "data": encode_b64(payload)}]}),
    )?;
    report.check(
        official.0.join(path).is_file(),
        format!("{id}: official .mcc missing"),
    );
    report.check(
        open(&official)?
            .read(pos, 2 << 20)
            .ok()
            .flatten()
            .as_deref()
            == Some(payload),
        format!("{id}: Bamboo did not read the official .mcc payload"),
    );
    if compression == RegionCompression::Zlib {
        let serialized = ask(
            stdin,
            lines,
            json!({"command": "chunk-read", "nbt": java_read.ok_or("official .mcc read returned no NBT")?,
                   "includeCanonical": false}),
        )?;
        check_reserialized_external_chunk(report, pos, payload, &serialized)?;
    }
    Ok(())
}

fn check_reserialized_external_chunk(
    report: &mut Report,
    pos: ChunkPos,
    original: &[u8],
    serialized: &Response,
) -> Result<(), String> {
    let written = decode_b64(
        serialized
            .written_nbt
            .as_deref()
            .ok_or("missing official chunk NBT")?,
    )?;
    let before = decode_bytes(original).map_err(|error| error.to_string())?;
    let after = decode_bytes(&written).map_err(|error| error.to_string())?;
    report.check(
        serialized.status.as_deref() == Some("minecraft:full")
            && after.persisted_status == before.persisted_status
            && after.chunk_pos == pos,
        "official external chunk changed its status or position",
    );
    report.check(
        before.light_on && after.light_on,
        "external chunk lost isLightOn",
    );
    let mut differing = [0_u64; 3];
    let mut lit = [0_u64; 2];
    for y in MIN_Y..MIN_Y + WORLD_HEIGHT {
        for x in 0..16 {
            for z in 0..16 {
                let at = BlockPos::new(pos.x * 16 + x, y, pos.z * 16 + z);
                let (a, b) = (&before.column, &after.column);
                differing[0] += u64::from(
                    a.chunk().block(x as usize, y, z as usize)
                        != b.chunk().block(x as usize, y, z as usize),
                );
                for (index, layer) in [LightLayer::Sky, LightLayer::Block].into_iter().enumerate() {
                    let expected = a.light_value(layer, at);
                    lit[index] += u64::from(expected != 0);
                    differing[index + 1] += u64::from(expected != b.light_value(layer, at));
                }
            }
        }
    }
    report.check(
        lit.iter().all(|&cells| cells > 0),
        "external fixture must carry both kinds of light",
    );
    report.check(
        differing == [0; 3],
        format!("official external chunk differs: {differing:?}"),
    );
    println!(
        "external FULL: payload_bytes={}, cells_per_layer={}, lit={lit:?}, differing={differing:?}",
        original.len(),
        WORLD_HEIGHT as usize * 256
    );
    Ok(())
}

/// 超平坦模板的区块束。
fn flat_column() -> Box<mc_bamboo_world::column::ChunkColumn> {
    let mut store = ChunkStore::flat();
    store.finish_light_updates();
    store.take_column(ChunkPos::new(0, 0)).expect("光照算完了")
}

/// 一个内容丰富、固定种子的区块束。
fn rich_column(seed: u64) -> Box<mc_bamboo_world::column::ChunkColumn> {
    let mut store = ChunkStore::flat();
    let mut state = seed | 1;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for index in 0..900 {
        let x = (next() % 16) as i32;
        let z = (next() % 16) as i32;
        let y = -64 + (next() % 64) as i32;
        let place = [
            blocks::STONE,
            blocks::DIRT,
            blocks::GLOWSTONE,
            blocks::OAK_SIGN,
        ][index % 4];
        store.set_block(BlockPos::new(x, y, z), place);
    }
    store.set_block(BlockPos::new(3, -60, 5), blocks::CHEST);
    store.set_block(BlockPos::new(7, -60, 9), blocks::OAK_SIGN);
    let mut content = SignContent::BLANK;
    content.front.messages[0] = mc_bamboo_nbt::Tag::String("竹 hello".to_owned());
    content.waxed = true;
    store.set_sign(BlockPos::new(7, -60, 9), content);
    store.finish_light_updates();
    store.take_column(ChunkPos::new(0, 0)).expect("光照算完了")
}

fn sample_bytes(seed: u64) -> Vec<u8> {
    sample_bytes_with_len(seed, 8192)
}

fn sample_bytes_with_len(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

pub(crate) fn encode_b64(bytes: &[u8]) -> String {
    use base64_stub::encode;
    encode(bytes)
}

pub(crate) fn decode_b64(text: &str) -> Result<Vec<u8>, String> {
    base64_stub::decode(text)
}

/// 自带的 base64，避免为这个开发工具再引入一个依赖。
mod base64_stub {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(input: &[u8]) -> String {
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let a = chunk[0] as u32;
            let b = chunk.get(1).copied().unwrap_or(0) as u32;
            let c = chunk.get(2).copied().unwrap_or(0) as u32;
            let value = a << 16 | b << 8 | c;
            out.push(ALPHABET[(value >> 18) as usize & 63] as char);
            out.push(ALPHABET[(value >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 {
                ALPHABET[(value >> 6) as usize & 63] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                ALPHABET[value as usize & 63] as char
            } else {
                '='
            });
        }
        out
    }

    pub fn decode(input: &str) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut buffer = 0u32;
        let mut bits = 0;
        for byte in input.bytes() {
            if byte == b'=' {
                break;
            }
            let value = ALPHABET
                .iter()
                .position(|&candidate| candidate == byte)
                .ok_or_else(|| format!("bad base64 byte {byte}"))? as u32;
            buffer = buffer << 6 | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buffer >> bits) as u8);
            }
        }
        Ok(out)
    }
}

/// 把 `Tag` 转成按键排序的规范 JSON，和 `StorageOracle.java` 的 `canonical` 一致。
fn canonical_tag(tag: &Tag) -> Value {
    match tag {
        Tag::Byte(value) => json!({"type": 1, "value": value.to_string()}),
        Tag::Short(value) => json!({"type": 2, "value": value.to_string()}),
        Tag::Int(value) => json!({"type": 3, "value": value.to_string()}),
        Tag::Long(value) => json!({"type": 4, "value": value.to_string()}),
        Tag::Float(value) => json!({"type": 5, "value": value.to_string()}),
        Tag::Double(value) => json!({"type": 6, "value": value.to_string()}),
        Tag::String(value) => json!({"type": 8, "value": value}),
        Tag::ByteArray(values) => json!({"type": 7, "values": values}),
        Tag::IntArray(values) => json!({"type": 11, "values": values}),
        Tag::LongArray(values) => json!({"type": 12, "values": values}),
        Tag::List(values) => json!({
            "type": 9,
            "values": values.iter().map(canonical_tag).collect::<Vec<_>>()
        }),
        Tag::Compound(entries) => {
            let mut sorted: Vec<_> = entries.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            // 同名键取最后一个，官方 `HashMap` 的行为。
            let mut map = serde_json::Map::new();
            for (key, value) in sorted {
                map.insert(key.clone(), canonical_tag(value));
            }
            json!({"type": 10, "values": Value::Object(map)})
        }
    }
}

/// 在官方样例的每条 `block_entities` 上补 Bamboo 必写的两个键（Q9）。
fn with_required_block_entity_metadata(root: &Tag) -> Tag {
    let Tag::Compound(entries) = root else {
        return root.clone();
    };
    let mut out = Vec::with_capacity(entries.len());
    for (key, value) in entries {
        if key != "block_entities" {
            out.push((key.clone(), value.clone()));
            continue;
        }
        let Tag::List(entities) = value else {
            out.push((key.clone(), value.clone()));
            continue;
        };
        let mut patched = Vec::with_capacity(entities.len());
        for entity in entities {
            let Tag::Compound(fields) = entity else {
                patched.push(entity.clone());
                continue;
            };
            let mut fields = fields.clone();
            for (name, tag) in [
                ("components", Tag::Compound(Vec::new())),
                ("keepPacked", Tag::Byte(0)),
            ] {
                if !fields.iter().any(|(existing, _)| existing == name) {
                    fields.push((name.to_owned(), tag));
                }
            }
            patched.push(Tag::Compound(fields));
        }
        out.push((key.clone(), Tag::List(patched)));
    }
    Tag::Compound(out)
}

fn decode_nbt(bytes: &[u8]) -> Result<Tag, String> {
    let (_, entries) =
        read_named(bytes, Accounter::unlimited()).map_err(|error| error.to_string())?;
    Ok(Tag::Compound(entries))
}
