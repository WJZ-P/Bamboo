//! 龙战的对拍（多维度 D9，龙战第 1 期）。
//!
//! `DragonFightOracle.java` 在假末地里逐刻跑官方 `EnderDragonFight`：每个场景一行描述（地形、
//! 加载情况、水晶、龙、存档），每刻一行（这一刻的玩家和动作、跑完以后的状态字段、`DRAGON` 票、
//! 方块写入、掉落、世界事件、生成和丢掉的龙、发给每名玩家的血条包、水晶状态），最后一行存档；
//! 另有一组 codec 解码题。这里照同样的输入在一个假的 [`FightLevel`] 上重放
//! `mc_bamboo_game::dragon_fight`，逐项比较。
//!
//! 第 3 期加了重生龙的场景（D11）：放水晶 `tryRespawn`、整个五阶段流程（光束、3001 世界事件、
//! 逐根 `removeBlock` + 爆炸 + 重放柱子、收尾的水晶爆炸和新龙）、中途打掉重生水晶中止、读档续上、
//! 出口门位置要先找或者要新放。两边的爆炸都只记下来（来源、中心、强度、带火、交互），不真炸；
//! 柱顶水晶的朝向官方取自一次性的随机源，不比。龙本身不 tick（飞行在 `dragon-oracle` 里比）。
//!
//! `--break-self-test` 把 Bamboo 一侧的结果改坏几处（一格写入的方块、一张票、存档里的折跃门顺序、
//! 血条可见性、一次爆炸），确认都被抓到。
//!
//! Dragon-fight oracle (multi-dimension D9, phase 1): the official fight
//! ticked in a fake end and Bamboo's replayed on the same inputs.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{BlockState, LegacyRandom};
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_game::dragon_fight::{DragonFight, FightLevel, RespawnStage};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::chunk::HeightmapKind;
use serde_json::{Value, json};

use crate::oracle::collect_log;

const USAGE: &str = "usage: dragon-fight-oracle <java> [--break-self-test] [--show N]";
const DEFAULT_SHOW: usize = 8;

#[derive(Debug, Default)]
struct Report {
    checks: usize,
    mismatches: usize,
    shown: usize,
    show: usize,
}

impl Report {
    fn compare(&mut self, what: &str, official: &Value, bamboo: &Value) {
        self.checks += 1;
        if official == bamboo {
            return;
        }
        self.mismatches += 1;
        if self.shown < self.show {
            self.shown += 1;
            eprintln!("{what}:\n  official {official}\n  bamboo   {bamboo}");
        }
    }
}

/// Bamboo 一侧的改坏（`--break-self-test`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    /// 第一处方块写入写成别的方块。
    Write,
    /// 丢掉第一张票。
    Ticket,
    /// 存档里的折跃门倒过来。
    Gateways,
    /// 血条可见性取反。
    Visible,
    /// 丢掉第一次爆炸（重生龙的柱顶和水晶爆炸）。
    Explosion,
}

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let mut show = DEFAULT_SHOW;
    let mut break_self_test = false;
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        match arg {
            "--break-self-test" => break_self_test = true,
            "--show" => {
                show = rest
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or(USAGE)?;
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let lines = read_lines(stdout);
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    if !status.success() {
        return Err(format!("DragonFightOracle.java failed: {status}\n{log}"));
    }
    let lines = lines.map_err(|error| format!("{error}\n{log}"))?;
    if break_self_test {
        let mut caught = Vec::new();
        for which in [
            Break::Write,
            Break::Ticket,
            Break::Gateways,
            Break::Visible,
            Break::Explosion,
        ] {
            let mut report = Report::default();
            compare_all(&lines, &mut report, Some(which))?;
            caught.push(format!("{which:?}={}", report.mismatches));
            if report.mismatches == 0 {
                return Err(format!("dragon-fight break {which:?} was not caught"));
            }
        }
        println!("dragon-fight break checks: {}", caught.join(" "));
        return Ok(());
    }
    let mut report = Report {
        show,
        ..Report::default()
    };
    let (scenes, ticks, decodes) = compare_all(&lines, &mut report, None)?;
    println!(
        "dragon-fight: {scenes} scenes, {ticks} ticks, {decodes} decode cases, {} checks, {} mismatches",
        report.checks, report.mismatches
    );
    if report.mismatches > 0 {
        return Err(format!("{} mismatches", report.mismatches));
    }
    Ok(())
}

fn read_lines<R: Read>(reader: R) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for line in BufReader::new(reader).lines() {
        let line = line.map_err(|error| format!("cannot read java output: {error}"))?;
        let value: Value =
            serde_json::from_str(&line).map_err(|error| format!("bad JSON {line}: {error}"))?;
        if value["type"] == "end" {
            return Ok(out);
        }
        out.push(value);
    }
    Err("java output ended without an end line".to_owned())
}

/// 逐行比较，返回（场景数，刻数，解码题数）。
fn compare_all(
    lines: &[Value],
    report: &mut Report,
    which: Option<Break>,
) -> Result<(usize, usize, usize), String> {
    let mut scene: Option<Replay> = None;
    let (mut scenes, mut ticks, mut decodes) = (0, 0, 0);
    let mut first_tick_broken = false;
    for line in lines {
        match line["type"].as_str() {
            Some("scene") => {
                scenes += 1;
                scene = Some(Replay::start(line)?);
            }
            Some("tick") => {
                ticks += 1;
                let replay = scene.as_mut().ok_or("a tick before any scene")?;
                let mut out = replay.tick(line)?;
                if !first_tick_broken {
                    first_tick_broken = apply_break(&mut out, which);
                }
                let what = format!(
                    "{} tick {}",
                    line["scene"].as_str().unwrap_or("?"),
                    line["index"]
                );
                report.compare(&format!("{what} state"), &line["state"], &out.state);
                let records = &line["records"];
                for key in [
                    "tickets",
                    "writes",
                    "destroyed",
                    "events",
                    "created",
                    "discarded",
                    "explosions",
                    "spawned",
                    "summoned",
                ] {
                    report.compare(&format!("{what} {key}"), &records[key], &out.records[key]);
                }
                report.compare(
                    &format!("{what} packets"),
                    &by_player(&records["packets"]),
                    &by_player(&out.records["packets"]),
                );
                report.compare(
                    &format!("{what} crystals"),
                    &line["crystal_states"],
                    &out.crystal_states,
                );
            }
            Some("save") => {
                let replay = scene.as_ref().ok_or("a save before any scene")?;
                let official = parse(line["snbt"].as_str().ok_or("save without snbt")?)?;
                let mut tag = replay.fight.to_tag();
                if which == Some(Break::Gateways)
                    && let Tag::Compound(entries) = &mut tag
                    && let Some((_, Tag::List(gates))) =
                        entries.iter_mut().find(|(key, _)| key == "gateways")
                {
                    gates.reverse();
                }
                let name = line["scene"].as_str().unwrap_or("?");
                // 龙战自己生成的龙的 UUID 两边各是各的随机数：比标签，存档里去掉这一项。
                // A dragon the fight created has an unrelated UUID on each side:
                // compare the labels and drop the key from the saves.
                let label = replay
                    .fight
                    .dragon_uuid
                    .map(|uuid| replay.level.label(uuid));
                report.compare(
                    &format!("{name} save dragon"),
                    &line["dragon"],
                    &json!(label),
                );
                let (mut official, mut bamboo) = (canonical(&official), canonical(&tag));
                if label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("created:"))
                {
                    for side in [&mut official, &mut bamboo] {
                        if let Value::Object(map) = side {
                            map.remove("dragon_uuid");
                        }
                    }
                }
                report.compare(&format!("{name} save"), &official, &bamboo);
            }
            Some("decode") => {
                decodes += 1;
                let input = line["input"].as_str().ok_or("decode without input")?;
                let tag = parse(input)?;
                let bamboo = DragonFight::from_tag(&tag, 21, boss_uuid(1));
                let official_ok = line["ok"].as_bool().unwrap_or(false);
                report.compare(
                    &format!("decode {input} ok"),
                    &json!(official_ok),
                    &json!(bamboo.is_some()),
                );
                if let (true, Some(fight)) = (official_ok, bamboo) {
                    let official = parse(line["output"].as_str().ok_or("no output")?)?;
                    report.compare(
                        &format!("decode {input}"),
                        &json!(canonical(&official)),
                        &json!(canonical(&fight.to_tag())),
                    );
                }
            }
            other => return Err(format!("unknown line type {other:?}")),
        }
    }
    if scenes != 14 || decodes != 11 {
        return Err(format!(
            "expected 14 scenes and 11 decode cases, got {scenes} and {decodes}"
        ));
    }
    Ok((scenes, ticks, decodes))
}

/// 改坏第一处能改的地方；改了返回真。
fn apply_break(out: &mut TickOut, which: Option<Break>) -> bool {
    match which {
        Some(Break::Write) => {
            if let Some(Value::Array(writes)) = out.records.get_mut("writes")
                && let Some(Value::Array(first)) = writes.first_mut()
            {
                first[3] = json!(blocks::STONE);
                return true;
            }
            false
        }
        Some(Break::Ticket) => {
            if let Some(Value::Array(tickets)) = out.records.get_mut("tickets")
                && !tickets.is_empty()
            {
                tickets.remove(0);
                return true;
            }
            false
        }
        Some(Break::Visible) => {
            let visible = out.state["bar_visible"].as_bool().unwrap_or(false);
            out.state["bar_visible"] = json!(!visible);
            true
        }
        Some(Break::Explosion) => {
            if let Some(Value::Array(explosions)) = out.records.get_mut("explosions")
                && !explosions.is_empty()
            {
                explosions.remove(0);
                return true;
            }
            false
        }
        Some(Break::Gateways) | None => false,
    }
}

/// 血条包按玩家分组：不同玩家之间的先后官方是 `HashSet` 的顺序，不比。
fn by_player(packets: &Value) -> Value {
    let mut grouped: BTreeMap<i64, Vec<Value>> = BTreeMap::new();
    for packet in packets.as_array().into_iter().flatten() {
        grouped
            .entry(packet[0].as_i64().unwrap_or(-1))
            .or_default()
            .push(packet[1].clone());
    }
    json!(grouped)
}

fn parse(snbt: &str) -> Result<Tag, String> {
    mc_bamboo_nbt::snbt::parse_snbt(snbt).map_err(|error| format!("bad SNBT {snbt}: {error:?}"))
}

/// 复合标签的键排好序（官方 `CompoundTag` 是散列表），整体转成可比较的 JSON。
fn canonical(tag: &Tag) -> Value {
    match tag {
        Tag::Byte(value) => json!({ "b": value }),
        Tag::Short(value) => json!({ "s": value }),
        Tag::Int(value) => json!({ "i": value }),
        Tag::Long(value) => json!({ "l": value }),
        Tag::Float(value) => json!({ "f": value }),
        Tag::Double(value) => json!({ "d": value }),
        Tag::ByteArray(values) => json!({ "B": values }),
        Tag::String(value) => json!({ "str": value }),
        Tag::List(items) => Value::Array(items.iter().map(canonical).collect()),
        Tag::Compound(entries) => {
            let sorted: BTreeMap<&str, Value> = entries
                .iter()
                .map(|(key, value)| (key.as_str(), canonical(value)))
                .collect();
            json!(sorted)
        }
        Tag::IntArray(values) => json!({ "I": values }),
        Tag::LongArray(values) => json!({ "L": values }),
    }
}

/// `Mth.createInsecureUUID(level.getRandom())`：Java 一侧 `init` 从假世界的随机源（种子
/// `level_seed`）取的两个 `nextLong`。
fn insecure_uuid(random: &LegacyRandom) -> [u8; 16] {
    let most = (random.next_long() & -61441) | 16384;
    let least = (random.next_long() & 4_611_686_018_427_387_903) | i64::MIN;
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&most.to_be_bytes());
    bytes[8..].copy_from_slice(&least.to_be_bytes());
    bytes
}

/// 解码题的血条 UUID：Java 一侧每题新建一个种子 1 的假世界再 `init`。
fn boss_uuid(level_seed: i64) -> [u8; 16] {
    insecure_uuid(&LegacyRandom::new(level_seed))
}

fn uuid_words(value: &Value) -> Option<[u8; 16]> {
    let words: Vec<i32> = value
        .as_array()?
        .iter()
        .map(|word| word.as_i64().map(|word| word as i32))
        .collect::<Option<_>>()?;
    if words.len() != 4 {
        return None;
    }
    let mut bytes = [0; 16];
    for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    Some(bytes)
}

/// `UUID.toString()`：8-4-4-4-12 位小写十六进制。
fn uuid_text(bytes: [u8; 16]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// `UUID.fromString` 的反过来：只认 `uuid_text` 的写法。
fn uuid_parse(text: &str) -> Result<[u8; 16], String> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return Err(format!("bad uuid {text}"));
    }
    let mut bytes = [0; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
            .map_err(|_| format!("bad uuid {text}"))?;
    }
    Ok(bytes)
}

/// 假末地里的一颗水晶（场景放的，或者重放柱子时造的）。
struct Crystal {
    uuid: [u8; 16],
    position: Vec3,
    invulnerable: bool,
    beam: Option<BlockPos>,
    alive: bool,
    /// 龙战重放柱子时造的（Java 一侧排在场景放的后面）。
    ///
    /// Made by a replayed spike; listed after the scene's own on the Java side.
    spawned: bool,
}

/// 假末地：和 Java 一侧的 `FakeLevel` 同一套规则。
struct Oracle {
    blocks: HashMap<BlockPos, BlockState>,
    not_ticking: BTreeSet<ChunkPos>,
    entities_unloaded: BTreeSet<ChunkPos>,
    players: Vec<(i32, Vec3, bool)>,
    crystals: Vec<Crystal>,
    /// 场景放的龙和龙战生成的龙：(UUID, 还在)。
    dragons: Vec<([u8; 16], bool)>,
    created: Vec<[u8; 16]>,
    random: LegacyRandom,
    tickets: Vec<Value>,
    writes: Vec<Value>,
    destroyed: Vec<Value>,
    events: Vec<Value>,
    packets: Vec<Value>,
    created_now: Vec<Value>,
    discarded: Vec<Value>,
    explosions: Vec<Value>,
    spawned: Vec<Value>,
    summoned: Vec<Value>,
}

impl Oracle {
    fn clear(&mut self) {
        self.explosions.clear();
        self.spawned.clear();
        self.summoned.clear();
        self.tickets.clear();
        self.writes.clear();
        self.destroyed.clear();
        self.events.clear();
        self.packets.clear();
        self.created_now.clear();
        self.discarded.clear();
    }

    fn crystal_box(position: Vec3) -> Aabb {
        Aabb::new(
            position.x - 1.0,
            position.y,
            position.z - 1.0,
            position.x + 1.0,
            position.y + 2.0,
            position.z + 1.0,
        )
    }

    fn label(&self, uuid: [u8; 16]) -> String {
        match self.created.iter().position(|id| *id == uuid) {
            Some(index) => format!("created:{index}"),
            None => uuid_text(uuid),
        }
    }
}

impl FightLevel for Oracle {
    fn min_y(&self) -> i32 {
        0
    }

    fn block_state(&self, pos: BlockPos) -> Option<BlockState> {
        if !(0..256).contains(&pos.y) {
            return Some(BlockState(blocks::VOID_AIR));
        }
        Some(
            self.blocks
                .get(&pos)
                .copied()
                .unwrap_or(BlockState(blocks::AIR)),
        )
    }

    fn heightmap_y(&self, kind: HeightmapKind, x: i32, z: i32) -> i32 {
        (0..256)
            .rev()
            .find(|&y| {
                self.blocks
                    .get(&BlockPos::new(x, y, z))
                    .is_some_and(|state| kind.is_opaque(state.0))
            })
            .map_or(0, |y| y + 1)
    }

    fn end_portal_block_entities(&self, chunk: ChunkPos) -> Vec<BlockPos> {
        let mut found: Vec<BlockPos> = self
            .blocks
            .iter()
            .filter(|(pos, state)| {
                pos.chunk() == chunk
                    && (state.is(blocks::END_PORTAL) || state.is(blocks::END_GATEWAY))
            })
            .map(|(pos, _)| *pos)
            .collect();
        found.sort_by_key(|pos| (pos.y, pos.z, pos.x));
        found
    }

    fn chunk_block_ticking(&self, chunk: ChunkPos) -> bool {
        !self.not_ticking.contains(&chunk)
    }

    fn entities_loaded(&self, chunk: ChunkPos) -> bool {
        !self.entities_unloaded.contains(&chunk)
    }

    fn players(&self) -> Vec<(mc_bamboo_game::PlayerId, Vec3, bool)> {
        self.players
            .iter()
            .map(|&(id, position, alive)| (mc_bamboo_game::PlayerId(id), position, alive))
            .collect()
    }

    fn crystals_in(&self, area: Aabb) -> i32 {
        self.crystals
            .iter()
            .filter(|crystal| crystal.alive && Self::crystal_box(crystal.position).intersects(area))
            .count() as i32
    }

    fn reset_crystals_in(&mut self, area: Aabb) {
        for crystal in &mut self.crystals {
            if crystal.alive && Self::crystal_box(crystal.position).intersects(area) {
                crystal.invulnerable = false;
                crystal.beam = None;
            }
        }
    }

    fn crystals_at(&self, area: Aabb) -> Vec<[u8; 16]> {
        self.crystals
            .iter()
            .filter(|crystal| crystal.alive && Self::crystal_box(crystal.position).intersects(area))
            .map(|crystal| crystal.uuid)
            .collect()
    }

    fn crystal_position(&self, uuid: [u8; 16]) -> Option<Vec3> {
        self.crystals
            .iter()
            .find(|crystal| crystal.alive && crystal.uuid == uuid)
            .map(|crystal| crystal.position)
    }

    fn set_crystal_beam(&mut self, uuid: [u8; 16], target: Option<BlockPos>) {
        for crystal in &mut self.crystals {
            if crystal.alive && crystal.uuid == uuid {
                crystal.beam = target;
            }
        }
    }

    fn explode_crystal(&mut self, uuid: [u8; 16], position: Vec3) {
        self.explosions.push(json!([
            uuid_text(uuid),
            position.x,
            position.y,
            position.z,
            6.0,
            false,
            "NONE"
        ]));
    }

    fn discard_crystal(&mut self, uuid: [u8; 16]) {
        for crystal in &mut self.crystals {
            if crystal.uuid == uuid {
                crystal.alive = false;
            }
        }
    }

    fn explode_pillar(&mut self, center: Vec3) {
        self.explosions.push(json!([
            Value::Null,
            center.x,
            center.y,
            center.z,
            5.0,
            false,
            "BLOCK"
        ]));
    }

    fn remove_blocks(&mut self, positions: &[BlockPos]) {
        // 假末地里没有流体：`removeBlock` 都换成空气。
        // No fluids in the fake end: every `removeBlock` writes air.
        for &pos in positions {
            self.set_block_and_update(pos, BlockState(blocks::AIR));
        }
    }

    fn summoned_dragon(&mut self, player: mc_bamboo_game::PlayerId) {
        self.summoned.push(json!(player.0));
    }

    fn spawn_spike_crystal(&mut self, position: Vec3, beam: Option<BlockPos>, invulnerable: bool) {
        let mut uuid = [0; 16];
        uuid[0] = 0x5C;
        uuid[15] = self.crystals.len() as u8;
        self.spawned.push(json!([
            position.x,
            position.y,
            position.z,
            invulnerable,
            beam.map(|pos| json!([pos.x, pos.y, pos.z]))
        ]));
        self.crystals.push(Crystal {
            uuid,
            position,
            invulnerable,
            beam,
            alive: true,
            spawned: true,
        });
    }

    fn dragons(&self) -> Vec<[u8; 16]> {
        self.dragons
            .iter()
            .filter(|(_, alive)| *alive)
            .map(|(uuid, _)| *uuid)
            .collect()
    }

    fn discard_dragon(&mut self, uuid: [u8; 16]) {
        for dragon in &mut self.dragons {
            if dragon.0 == uuid && dragon.1 {
                dragon.1 = false;
                self.discarded.push(json!(uuid_text(uuid)));
            }
        }
    }

    fn create_dragon(
        &mut self,
        position: Vec3,
        yaw: f32,
        _origin: BlockPos,
        _fight: mc_bamboo_blocks::entity::mob::ender_dragon::FightView,
    ) -> Option<[u8; 16]> {
        let uuid = [
            0xD0,
            self.created.len() as u8,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            1,
        ];
        self.created.push(uuid);
        self.dragons.push((uuid, true));
        self.created_now
            .push(json!([position.x, position.y, position.z, f64::from(yaw)]));
        Some(uuid)
    }

    fn random_float(&mut self) -> f32 {
        self.random.next_float()
    }

    fn set_dragon_ticket(&mut self, add: bool) {
        self.tickets.push(json!([i32::from(add), 0, 0, 9]));
    }

    fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState) {
        if !(0..256).contains(&pos.y) {
            return;
        }
        self.writes.push(json!([pos.x, pos.y, pos.z, state.0]));
        if state.is_air() {
            self.blocks.remove(&pos);
        } else {
            self.blocks.insert(pos, state);
        }
    }

    fn destroy_block(&mut self, pos: BlockPos) {
        self.destroyed.push(json!([pos.x, pos.y, pos.z]));
        self.blocks.remove(&pos);
    }

    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.events.push(json!([event, pos.x, pos.y, pos.z, data]));
    }

    fn send(&mut self, player: mc_bamboo_game::PlayerId, frame: &[u8]) {
        // 去掉帧长和包号，只比包体（Java 一侧 `STREAM_CODEC.encode` 出的就是包体）。
        let mut at = 0;
        for _ in 0..2 {
            while frame.get(at).is_some_and(|byte| byte & 0x80 != 0) {
                at += 1;
            }
            at += 1;
        }
        let hex: String = frame[at.min(frame.len())..]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.packets.push(json!([player.0, hex]));
    }
}

/// 一个场景的重放。
struct Replay {
    level: Oracle,
    fight: DragonFight,
}

/// 一刻的输出，和 Java 的同名字段一一对应。
struct TickOut {
    state: Value,
    records: serde_json::Map<String, Value>,
    crystal_states: Value,
}

impl Replay {
    fn start(line: &Value) -> Result<Self, String> {
        let seed = line["seed"].as_i64().ok_or("scene without seed")?;
        let level_seed = line["level_seed"]
            .as_i64()
            .ok_or("scene without level seed")?;
        let mut blocks = HashMap::new();
        for entry in line["blocks"].as_array().ok_or("scene without blocks")? {
            let get = |index: usize| entry[index].as_i64().unwrap_or(0) as i32;
            blocks.insert(
                BlockPos::new(get(0), get(1), get(2)),
                BlockState(get(3) as u32),
            );
        }
        let chunks = |key: &str| -> BTreeSet<ChunkPos> {
            line[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(|pair| {
                    ChunkPos::new(
                        pair[0].as_i64().unwrap_or(0) as i32,
                        pair[1].as_i64().unwrap_or(0) as i32,
                    )
                })
                .collect()
        };
        let mut crystals = Vec::new();
        let states = line["crystal_states"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (index, entry) in line["crystals"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let uuid = uuid_words(&entry[0]).ok_or("bad crystal uuid")?;
            let position = Vec3::new(
                entry[1].as_f64().unwrap_or(0.0),
                entry[2].as_f64().unwrap_or(0.0),
                entry[3].as_f64().unwrap_or(0.0),
            );
            let state = states.get(index).cloned().unwrap_or(Value::Null);
            let invulnerable = state[0].as_bool().unwrap_or(false);
            let beam = state[1].as_array().map(|pos| {
                BlockPos::new(
                    pos[0].as_i64().unwrap_or(0) as i32,
                    pos[1].as_i64().unwrap_or(0) as i32,
                    pos[2].as_i64().unwrap_or(0) as i32,
                )
            });
            crystals.push(Crystal {
                uuid,
                position,
                invulnerable,
                beam,
                alive: true,
                spawned: false,
            });
        }
        let dragons = line["dragons"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|words| uuid_words(words).map(|uuid| (uuid, true)))
            .collect::<Option<Vec<_>>>()
            .ok_or("bad dragon uuid")?;
        let random = LegacyRandom::new(level_seed);
        let boss = insecure_uuid(&random);
        let fight = match line["saved"].as_str() {
            Some(saved) => DragonFight::from_tag(&parse(saved)?, seed, boss)
                .ok_or_else(|| format!("Bamboo cannot read the saved fight {saved}"))?,
            None => DragonFight::create(seed, boss),
        };
        Ok(Self {
            level: Oracle {
                blocks,
                not_ticking: chunks("not_ticking"),
                entities_unloaded: chunks("entities_unloaded"),
                players: Vec::new(),
                crystals,
                dragons,
                created: Vec::new(),
                random,
                tickets: Vec::new(),
                writes: Vec::new(),
                destroyed: Vec::new(),
                events: Vec::new(),
                packets: Vec::new(),
                created_now: Vec::new(),
                discarded: Vec::new(),
                explosions: Vec::new(),
                spawned: Vec::new(),
                summoned: Vec::new(),
            },
            fight,
        })
    }

    fn tick(&mut self, line: &Value) -> Result<TickOut, String> {
        self.level.players = line["players"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                (
                    entry[0].as_i64().unwrap_or(0) as i32,
                    Vec3::new(
                        entry[1].as_f64().unwrap_or(0.0),
                        entry[2].as_f64().unwrap_or(0.0),
                        entry[3].as_f64().unwrap_or(0.0),
                    ),
                    entry[4].as_bool().unwrap_or(false),
                )
            })
            .collect();
        if let Some(actions) = line["action"].as_str() {
            for action in actions.split(';') {
                self.act(action)?;
            }
        }
        self.fight.tick(&mut self.level);
        let state = self.state();
        let records = json!({
            "tickets": self.level.tickets,
            "writes": self.level.writes,
            "destroyed": self.level.destroyed,
            "events": self.level.events,
            "packets": self.level.packets,
            "created": self.level.created_now,
            "discarded": self.level.discarded,
            "explosions": self.level.explosions,
            "spawned": self.level.spawned,
            "summoned": self.level.summoned,
        });
        // 场景放的在前、重放柱子造的在后，和 Java 一侧一样。
        // The scene's own first, then the spawned ones, as on the Java side.
        let (spawned, placed): (Vec<&Crystal>, Vec<&Crystal>) = self
            .level
            .crystals
            .iter()
            .partition(|crystal| crystal.spawned);
        let crystal_states = Value::Array(
            placed
                .into_iter()
                .chain(spawned)
                .map(|crystal| {
                    json!([
                        crystal.invulnerable,
                        crystal.beam.map(|pos| json!([pos.x, pos.y, pos.z])),
                        crystal.alive
                    ])
                })
                .collect(),
        );
        self.level.clear();
        let Value::Object(records) = records else {
            unreachable!("json! 出来的是对象")
        };
        Ok(TickOut {
            state,
            records,
            crystal_states,
        })
    }

    fn act(&mut self, action: &str) -> Result<(), String> {
        if let Some(label) = action.strip_prefix("kill:") {
            let uuid = self.resolve(label)?;
            self.fight.set_dragon_killed(&mut self.level, uuid);
        } else if let Some(text) = action.strip_prefix("crystal_destroyed:") {
            let uuid = uuid_parse(text)?;
            for crystal in &mut self.level.crystals {
                if crystal.uuid == uuid {
                    crystal.alive = false;
                }
            }
            self.fight.on_crystal_destroyed(
                &mut self.level,
                &mc_bamboo_game::dragon_fight::CrystalDeath {
                    uuid,
                    uid: 0,
                    pos: BlockPos::new(0, 0, 0),
                    position: Vec3::default(),
                    attacker: None,
                },
            );
        } else if let Some(rest) = action.strip_prefix("add_crystal:") {
            let parts: Vec<&str> = rest.split(':').collect();
            let [uuid, x, y, z] = parts[..] else {
                return Err(format!("bad action {action}"));
            };
            let number = |text: &str| {
                text.parse::<f64>()
                    .map_err(|_| format!("bad action {action}"))
            };
            let position = Vec3::new(number(x)?, number(y)?, number(z)?);
            // 场景放的水晶排在龙战造的前面（Java 一侧的列表就是这样）。
            // Scene crystals come before the spawned ones, as on the Java side.
            let at = self
                .level
                .crystals
                .iter()
                .position(|crystal| crystal.spawned)
                .unwrap_or(self.level.crystals.len());
            self.level.crystals.insert(
                at,
                Crystal {
                    uuid: uuid_parse(uuid)?,
                    position,
                    invulnerable: false,
                    beam: None,
                    alive: true,
                    spawned: false,
                },
            );
        } else if action == "try_respawn" {
            self.fight.try_respawn(&mut self.level);
        } else if let Some(chunk) = action.strip_prefix("ticking:") {
            self.level.not_ticking.remove(&chunk_of(chunk)?);
        } else if let Some(chunk) = action.strip_prefix("entities:") {
            self.level.entities_unloaded.remove(&chunk_of(chunk)?);
        } else {
            return Err(format!("unknown action {action}"));
        }
        Ok(())
    }

    fn resolve(&self, label: &str) -> Result<[u8; 16], String> {
        if let Some(index) = label.strip_prefix("created:") {
            let index: usize = index.parse().map_err(|_| format!("bad label {label}"))?;
            return self
                .level
                .created
                .get(index)
                .copied()
                .ok_or_else(|| format!("no created dragon {index}"));
        }
        uuid_parse(label)
    }

    fn state(&self) -> Value {
        let fight = &self.fight;
        json!({
            "needs_state_scanning": fight.needs_state_scanning,
            "dragon_killed": fight.dragon_killed,
            "previously_killed": fight.previously_killed,
            "respawn_stage": fight.respawn_stage.map(stage_name),
            "respawn_time": fight.respawn_time,
            "dragon": fight.dragon_uuid.map(|uuid| self.level.label(uuid)),
            "exit_portal_location": fight.exit_portal_location.map(|pos| json!([pos.x, pos.y, pos.z])),
            "gateways": fight.gateways,
            "ticks_since_dragon_seen": fight.ticks_since_dragon_seen,
            "alive_crystals": fight.alive_crystals,
            "ticks_since_crystals_scanned": fight.ticks_since_crystals_scanned,
            "ticks_since_last_player_scan": fight.ticks_since_last_player_scan,
            "bar_visible": fight.boss.visible,
            "bar_progress": fight.boss.progress,
            "bar_players": fight.boss.players.iter().map(|player| player.0).collect::<Vec<_>>(),
        })
    }
}

/// `DragonRespawnStage.toString()`：枚举名。
fn stage_name(stage: RespawnStage) -> String {
    stage.name().to_uppercase()
}

fn chunk_of(text: &str) -> Result<ChunkPos, String> {
    let (x, z) = text
        .split_once(':')
        .ok_or_else(|| format!("bad chunk {text}"))?;
    Ok(ChunkPos::new(
        x.parse().map_err(|_| format!("bad chunk {text}"))?,
        z.parse().map_err(|_| format!("bad chunk {text}"))?,
    ))
}
