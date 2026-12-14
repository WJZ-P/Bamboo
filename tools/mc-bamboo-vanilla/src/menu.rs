//! 用官方的菜单代码检查 `mc-bamboo-game` 的容器点击逻辑。
//!
//! `MenuOracle.java` 在 JVM 里给每种容器菜单出题：随机的初始内容、随机的创造模式开关和随机的一串点击。
//! 讲台走 `LecternMenu` 的按钮，不走槽位点击。每一步之后它报告菜单的全部槽位、光标、`state_id`，
//! 讲台再加页码。箱子菜单用 [`Replay`] 重放，讲台用 [`mc_bamboo_game::LecternReplay`]。
//!
//! 随机题是“客户端从不预测”：点击自带的 `changed_slots` 是空的，光标永远是空物品。
//! 最后一道带组件的题改成官方 `MultiPlayerGameMode.handleContainerInput` 的预测，
//! 回传变过的槽和光标的哈希，再比服务端补发了哪些槽。
//!
//! Random cases never predict: `changed_slots` is empty and the carried hash is
//! empty. The last case predicts like `MultiPlayerGameMode.handleContainerInput`
//! and compares which slots the server resends.
//!
//! 题目不落盘，`--case` 可以单独重跑一道。

use std::{
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_data::version;
use mc_bamboo_game::{
    LecternReplay, LecternSnapshot, PlacePacket, Replay, ReplayShape, ReplayWorld, Snapshot,
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, cursor::Cursor},
    item::ItemStack,
    packet::play::ContainerInput,
};
use serde::Deserialize;

use crate::oracle::collect_log;

const USAGE: &str =
    "usage: menu <java> [--cases N] [--seed S] [--case I] [--show N] [--break-self-test X]";
/// `--show` 的默认值。
const DEFAULT_SHOW: usize = 5;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Line {
    Header(Header),
    Case(Box<Case>),
    Place(Box<PlaceCase>),
    End(End),
}

/// 配方书点配方的一道题：工作台菜单、开局、学过的配方（`limited_crafting` 开着时才有）和
/// 三次摆料。
///
/// A recipe book placement case: the workstation menu, its start, the known recipes
/// (only with `limited_crafting` on) and three placements.
#[derive(Debug, Deserialize)]
struct PlaceCase {
    id: u32,
    shape: String,
    creative: bool,
    container: Vec<[i32; 2]>,
    inventory: Vec<[i32; 2]>,
    #[serde(default)]
    data: Vec<i32>,
    #[serde(default)]
    known: Option<Vec<String>>,
    recipe: String,
    open: Outcome,
    steps: Vec<PlaceStep>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaceStep {
    display: i32,
    use_max: bool,
    outcome: Outcome,
    packets: Vec<PlacePacketLine>,
    dropped: Vec<[i32; 2]>,
}

/// 官方发出的一个包：`slot` / `content` / `carried` / `data` / `ghost`。
///
/// One official packet: `slot` / `content` / `carried` / `data` / `ghost`.
#[derive(Debug, Deserialize)]
struct PlacePacketLine {
    t: String,
    #[serde(default)]
    state: i32,
    #[serde(default)]
    slot: i32,
    #[serde(default)]
    stack: Option<(i32, i32, String)>,
    #[serde(default)]
    id: i32,
    #[serde(default)]
    value: i32,
    #[serde(default)]
    hex: String,
}

#[derive(Debug, Deserialize)]
struct Header {
    version: String,
    protocol: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    id: u32,
    shape: String,
    creative: bool,
    /// 讲台才有。箱子题不写这两项。
    ///
    /// Present on lectern cases. Chest cases omit both.
    #[serde(default)]
    page_count: i32,
    #[serde(default)]
    may_build: bool,
    container: Vec<ContainerEntry>,
    inventory: Vec<[i32; 2]>,
    #[serde(default)]
    data: Vec<i32>,
    /// 附魔台和铁砧题里的 `enchantmentSeed`，也用来固定铁砧的实体随机源。
    #[serde(default)]
    seed: i32,
    /// 假世界里的地图比例、锁定状态和书架数。
    /// 固定题的假世界会执行 `access.execute`；随机题仍是 NULL access。
    #[serde(default)]
    fixed_world: bool,
    #[serde(default)]
    map_scale: i32,
    #[serde(default)]
    map_locked: bool,
    #[serde(default)]
    bookshelves: i32,
    /// 附魔成功后官方从玩家随机源换出的新种子。
    #[serde(default)]
    next_seed: Option<i32>,
    /// 假玩家的 `experienceLevel`，附魔台 / 铁砧的等级判定。
    #[serde(default)]
    xp_level: i32,
    /// 每次成功附魔依次换出的新种子。
    #[serde(default)]
    next_seeds: Vec<i32>,
    /// 打开带战利品表的箱子：容器里的东西已经是官方 `LootTable.fill` 填好的。
    ///
    /// A chest with a loot table: its contents were already filled by vanilla.
    #[serde(default)]
    loot_chest: bool,
    open: Outcome,
    steps: Vec<Step>,
    /// 这道题的客户端会按官方预测回传哈希。
    ///
    /// This case's client sends hashes the way the official client predicts.
    #[serde(default)]
    predict: bool,
    /// 打开前盖到容器格上的组件补丁，网络格式。
    ///
    /// Component patches, in the network format, applied before the menu opens.
    #[serde(default)]
    patches: Vec<StoredPatch>,
    /// 商人菜单的固定交易表。每条是
    /// `[itemA, countA, itemB, countB, resultItem, resultCount, maxUses]`，
    /// `itemB == 0` 表示没有第二格付款。
    ///
    /// The merchant menu's fixed trade list. Each entry is
    /// `[itemA, countA, itemB, countB, resultItem, resultCount, maxUses]`;
    /// `itemB == 0` means no second payment.
    #[serde(default)]
    offers: Vec<[i32; 7]>,
    /// 马科坐骑题：坐骑的实体类型（注册表编号）、驯服、幼年和箱子列数。
    ///
    /// Equine mount cases: the mount's entity type (registry id), tamed, baby and the
    /// chest column count.
    #[serde(default)]
    mount_type: i32,
    #[serde(default)]
    tame: bool,
    #[serde(default)]
    baby: bool,
    #[serde(default)]
    columns: u8,
}

/// 初始容器里的一格：老题是 `[物品, 数量]`，收纳袋题多一项补丁十六进制。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ContainerEntry {
    Plain([i32; 2]),
    WithPatch(i32, i32, String),
}

impl ContainerEntry {
    fn pair(&self) -> (i32, i32) {
        match self {
            Self::Plain([item, count]) | Self::WithPatch(item, count, _) => (*item, *count),
        }
    }

    fn patch(&self) -> Option<&str> {
        match self {
            Self::Plain(_) => None,
            Self::WithPatch(_, _, patch) => Some(patch),
        }
    }
}

#[derive(Debug, Deserialize)]
struct StoredPatch {
    index: usize,
    bytes: String,
}

#[derive(Debug, Deserialize)]
struct Step {
    slot: i16,
    button: i8,
    input: u8,
    /// 切石机的 `container_button_click`。别的题不写。
    ///
    /// Stonecutter `container_button_click`. Other cases omit it.
    #[serde(default, rename = "menuButton")]
    menu_button: bool,
    /// 铁砧改名包。别的题不写。
    #[serde(default)]
    rename: Option<String>,
    /// 讲台的 `container_button_click`。箱子题不写，默认 0。
    ///
    /// Lectern `container_button_click`. Chest cases omit it and it defaults to 0.
    #[serde(rename = "buttonId", default)]
    button_id: i32,
    outcome: Outcome,
    /// 这次点击之后服务端补发的槽位。只有预测题才有。
    ///
    /// Slots the server resent after this click. Only predicting cases set it.
    #[serde(default)]
    resent: Vec<i16>,
    /// 光标有没有被补发。
    ///
    /// Whether the carried item was resent.
    #[serde(default)]
    carried_resent: bool,
    /// 商人菜单的 `ServerboundSelectTradePacket`。别的题不写。
    ///
    /// The merchant menu's `ServerboundSelectTradePacket`. Other cases omit it.
    #[serde(default, rename = "selectTrade")]
    select_trade: Option<i32>,
    /// 收纳袋题：点击前依次报上来的 `ServerboundSelectBundleItemPacket`。
    ///
    /// Bundle cases: `ServerboundSelectBundleItemPacket`s sent before the click.
    #[serde(default, rename = "selectBundle")]
    select_bundle: Vec<(i32, i32)>,
}

/// 菜单在某一刻的样子。槽位和光标是 `[物品 ID, 数量, 组件补丁的十六进制]`，空槽是 `[0, 0, ""]`。
/// `data` 是进度条。箱子没有，缺省是空的。
#[derive(Debug, Deserialize)]
struct Outcome {
    state: i32,
    carried: (i32, i32, String),
    slots: Vec<(i32, i32, String)>,
    #[serde(default)]
    data: Vec<i32>,
    /// 讲台的当前页。箱子题不写。
    ///
    /// Lectern page. Chest cases omit it.
    #[serde(default)]
    page: i32,
}

#[derive(Debug, Deserialize)]
struct End {
    cases: u32,
}

#[derive(Debug, Default)]
struct Options {
    forwarded: Vec<String>,
    show: Option<usize>,
    break_test: Option<String>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--cases" | "--seed" | "--case" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = Some(value.parse().map_err(|_| USAGE)?);
                }
                "--break-self-test" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.break_test = Some((*value).to_owned());
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug, Default)]
struct Report {
    break_test: Option<String>,
    cases: u32,
    /// 配方书摆料题数和比过的包数。
    ///
    /// Recipe book placement cases and the packets compared.
    places: u32,
    place_packets: usize,
    steps: usize,
    slots: usize,
    checks: usize,
    mismatches: Vec<String>,
    show: usize,
    ended: bool,
}

/// 启动官方进程，一边读一边比较。`command` 已经是能运行 `MenuOracle.java` 的命令。
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let mut child = command
        .args(&options.forwarded)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;

    let mut report = Report {
        show: options.show.unwrap_or(DEFAULT_SHOW),
        break_test: options.break_test.clone(),
        ..Report::default()
    };
    let read = report.read_lines(BufReader::new(stdout));
    if read.is_err() {
        // 这边不再读了，JVM 会一直等着管道。
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("MenuOracle.java failed: {status}\n{log}"));
    }
    report.finish()
}

impl Report {
    fn read_lines(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            let parsed: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad menu oracle line: {error}"))?;
            match parsed {
                Line::Header(header) => self.check_header(&header)?,
                Line::Case(case) => self.replay(&case)?,
                Line::Place(case) => self.replay_place(&case)?,
                Line::End(end) => {
                    self.ended = true;
                    if end.cases != self.cases {
                        return Err(format!(
                            "java wrote {} cases, {} arrived",
                            end.cases, self.cases
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn check_header(&mut self, header: &Header) -> Result<(), String> {
        if header.version != version::GAME_VERSION || header.protocol != version::PROTOCOL_VERSION {
            return Err(format!(
                "the generated data is for {} (protocol {}), the official jar is {} (protocol {})",
                version::GAME_VERSION,
                version::PROTOCOL_VERSION,
                header.version,
                header.protocol,
            ));
        }
        Ok(())
    }

    /// 重放一道题：打开菜单，然后一步一步点。
    fn replay(&mut self, case: &Case) -> Result<(), String> {
        if case.shape == "lectern" {
            return self.replay_lectern(case);
        }
        if case.shape == "nautilus_mount" {
            return self.replay_nautilus_mount(case);
        }
        if case.shape == "horse_mount" {
            return self.replay_horse_mount(case);
        }
        if case.shape == "merchant" {
            return self.replay_merchant(case);
        }
        let shape = shape_of(&case.shape)
            .ok_or_else(|| format!("case {}: unknown menu shape {:?}", case.id, case.shape))?;
        self.cases += 1;
        // 官方 `createMenu` 先 `unpackLootTable` 再建菜单；Rust 侧收到的容器内容
        // 已经是填好的，这里只检查这道题确实带战利品表，并且至少填了一格。
        // Vanilla `createMenu` unpacks before building the menu. The Rust side receives
        // the filled container; check that the case is marked and is not empty.
        if case.loot_chest
            && case.container.iter().all(|entry| {
                let (item, count) = entry.pair();
                item == 0 || count <= 0
            })
        {
            return Err(format!("case {}: loot chest was left empty", case.id));
        }
        let mut replay = if shape.is_workstation() {
            let mut replay = Replay::workstation(
                shape,
                &pairs(&case.container),
                &plain_pairs(&case.inventory),
                &case.data,
                case.creative,
                ReplayWorld {
                    seed: case.seed,
                    fixed: case.fixed_world,
                    map_scale: case.map_scale,
                    map_locked: case.map_locked,
                    bookshelves: case.bookshelves,
                    next_seed: case.next_seed,
                    next_seeds: case.next_seeds.clone(),
                    experience_level: case.xp_level,
                    limited_crafting: None,
                },
            );
            // 材料先按物品和数量放进去，再盖上组件。下标是格子序号，合成格要加一。
            // Ingredients land as item and count first, then the component patch. The index is the
            // grid slot; crafting and the inventory grid sit one slot later.
            for patch in &case.patches {
                let Some(entry) = case.container.get(patch.index) else {
                    return Err(format!(
                        "case {}: patch slot {} is outside the grid",
                        case.id, patch.index
                    ));
                };
                let (item, count) = entry.pair();
                let slot = work_slot(shape, patch.index).ok_or_else(|| {
                    format!(
                        "case {}: shape {} has no grid slot {}",
                        case.id, case.shape, patch.index
                    )
                })?;
                replay.reseed(slot, stack_with_patch(item, count, &patch.bytes)?);
            }
            replay
        } else {
            let mut replay = Replay::new(
                shape,
                &pairs(&case.container),
                &plain_pairs(&case.inventory),
            );
            replay.set_creative(case.creative);
            for (index, entry) in case.container.iter().enumerate() {
                if let Some(bytes) = entry.patch() {
                    let (item, count) = entry.pair();
                    replay.set_container(index, stack_with_patch(item, count, bytes)?);
                }
            }
            for patch in &case.patches {
                let Some(entry) = case.container.get(patch.index) else {
                    return Err(format!(
                        "case {}: patch slot {} is outside the container",
                        case.id, patch.index
                    ));
                };
                let (item, count) = entry.pair();
                replay.set_container(patch.index, stack_with_patch(item, count, &patch.bytes)?);
            }
            replay
        };
        let snapshot = replay.open();
        self.compare(&format!("case {} open", case.id), &snapshot, &case.open);

        for (index, step) in case.steps.iter().enumerate() {
            let input = ContainerInput::from_id(i32::from(step.input));
            // 官方 `setSelectedBundleItemIndex` 只改本地选中下标，不补发槽位。
            // 切选中格之后，Bamboo 的 `broadcastChanges` 也不能多发一个槽。
            for &(slot, selected) in &step.select_bundle {
                let before = replay.snapshot().state_id;
                replay.select_bundle(slot as i16, selected);
                let after = replay.snapshot();
                if after.state_id != before {
                    self.mismatch(format!(
                        "case {} step {index}: selecting a bundle slot changed state id from {before} to {}",
                        case.id, after.state_id
                    ));
                }
            }
            let snapshot = if let Some(name) = &step.rename {
                replay.rename(name)
            } else if step.menu_button {
                replay.button(step.button)
            } else if case.predict {
                let (snapshot, resent, carried_resent) =
                    replay.click_predicting(step.slot, step.button, input);
                if resent != step.resent || carried_resent != step.carried_resent {
                    self.mismatch(format!(
                        "case {} step {index}: resent slots official {:?} carried {}, bamboo {resent:?} carried {carried_resent}",
                        case.id, step.resent, step.carried_resent
                    ));
                }
                snapshot
            } else {
                replay.click(step.slot, step.button, input)
            };
            self.steps += 1;
            if !case.container.is_empty()
                && case.container.iter().any(|entry| entry.patch().is_some())
            {
                let (bamboo_resent, bamboo_carried) = replay.take_last_resend();
                if bamboo_resent != step.resent {
                    self.mismatch(format!(
                        "case {} step {index}: resent slots official {:?}, bamboo {bamboo_resent:?}",
                        case.id, step.resent
                    ));
                }
                if bamboo_carried != step.carried_resent {
                    self.mismatch(format!(
                        "case {} step {index}: carried resent official {}, bamboo {bamboo_carried}",
                        case.id, step.carried_resent
                    ));
                }
            }
            let mut snapshot = snapshot;
            if let Some(name) = self.break_test.as_deref() {
                self.apply_break_test(case, index, name, &mut snapshot);
            }
            self.compare(
                &format!("case {} step {index}", case.id),
                &snapshot,
                &step.outcome,
            );
        }
        Ok(())
    }

    /// 重放一道配方书摆料题：开菜单，三次 `place_recipe`，比菜单、发出的包和丢在地上的东西。
    ///
    /// Replay one recipe book placement case: open the menu, place three times, and compare
    /// the menu, the packets sent and the stacks dropped.
    fn replay_place(&mut self, case: &PlaceCase) -> Result<(), String> {
        let shape = shape_of(&case.shape)
            .ok_or_else(|| format!("place {}: unknown menu shape {:?}", case.id, case.shape))?;
        self.cases += 1;
        self.places += 1;
        let mut replay = Replay::workstation(
            shape,
            &plain_pairs(&case.container),
            &plain_pairs(&case.inventory),
            &case.data,
            case.creative,
            ReplayWorld {
                limited_crafting: case.known.clone(),
                ..ReplayWorld::default()
            },
        );
        let snapshot = replay.open();
        self.compare(&format!("place {} open", case.id), &snapshot, &case.open);
        // 官方 `InventoryMenu` 的容器 ID 是 0，别的菜单在对拍里是 1。
        // The official `InventoryMenu` is container 0; other menus are 1 in the oracle.
        let container_id = if shape == ReplayShape::Inventory {
            0
        } else {
            1
        };
        for (index, step) in case.steps.iter().enumerate() {
            let place = format!("place {} ({}) step {index}", case.id, case.recipe);
            let (mut snapshot, mut packets, dropped) =
                replay.place_recipe(step.display, step.use_max);
            self.steps += 1;
            if self.break_test.as_deref() == Some("place") && index == 1 {
                // 改坏确认：模拟「Shift 只摆一份」，最后一个槽位包的数量少一个。
                // Break test: pretend Shift places one set only.
                if let Some(PlacePacket::Slot { stack, .. }) = packets.iter_mut().rev().find(
                    |packet| matches!(packet, PlacePacket::Slot { stack, .. } if !stack.is_empty()),
                ) {
                    stack.count += 1;
                }
                if let Some(slot) = snapshot.slots.iter_mut().find(|slot| !slot.is_empty()) {
                    slot.count += 1;
                }
            }
            self.compare(&place, &snapshot, &step.outcome);
            self.compare_place_packets(&place, container_id, &packets, &step.packets);
            let dropped: Vec<[i32; 2]> = dropped
                .iter()
                .map(|stack| [stack.item, stack.count])
                .collect();
            if dropped != step.dropped {
                self.mismatch(format!(
                    "{place}: dropped official {:?}, bamboo {dropped:?}",
                    step.dropped
                ));
            }
        }
        Ok(())
    }

    fn compare_place_packets(
        &mut self,
        place: &str,
        container_id: i32,
        ours: &[PlacePacket],
        official: &[PlacePacketLine],
    ) {
        self.place_packets += official.len();
        fn render_triple(triple: &(i32, i32, String)) -> String {
            if triple.0 == 0 {
                "empty".to_owned()
            } else {
                format!("{}x{} {}", triple.0, triple.1, triple.2)
            }
        }
        let render = |packet: &PlacePacket| match packet {
            PlacePacket::Slot {
                state_id,
                slot,
                stack,
            } => format!("slot {state_id} #{slot} {}", render_triple(&triple(stack))),
            PlacePacket::Content { state_id } => format!("content {state_id}"),
            PlacePacket::Carried(stack) => format!("carried {}", render_triple(&triple(stack))),
            PlacePacket::Data { id, value } => format!("data {id}={value}"),
            PlacePacket::Ghost(display) => {
                let mut body = Vec::new();
                mc_bamboo_protocol::codec::write_varint(&mut body, container_id);
                body.extend_from_slice(display);
                let hex: String = body.iter().map(|byte| format!("{byte:02x}")).collect();
                format!("ghost {hex}")
            }
        };
        let official_render = |packet: &PlacePacketLine| {
            let stack = || {
                packet
                    .stack
                    .as_ref()
                    .map_or_else(|| "?".to_owned(), render_triple)
            };
            match packet.t.as_str() {
                "slot" => format!("slot {} #{} {}", packet.state, packet.slot, stack()),
                "content" => format!("content {}", packet.state),
                "carried" => format!("carried {}", stack()),
                "data" => format!("data {}={}", packet.id, packet.value),
                "ghost" => format!("ghost {}", packet.hex),
                other => format!("unknown {other}"),
            }
        };
        let ours: Vec<String> = ours.iter().map(render).collect();
        let official: Vec<String> = official.iter().map(official_render).collect();
        if ours != official {
            self.mismatch(format!(
                "{place}: packets official {official:?}, bamboo {ours:?}"
            ));
        }
    }

    /// 改坏确认：只改 Bamboo 一侧的重放结果，不动官方题目或比较器。
    /// 三种改法分别对应容量、选中下标和嵌套份额。
    fn apply_break_test(&self, case: &Case, index: usize, name: &str, snapshot: &mut Snapshot) {
        let bundle_case = case.container.iter().any(|entry| entry.patch().is_some());
        if !bundle_case || index == 0 {
            return;
        }
        match name {
            "bundle_first" => {
                // 模拟「取出时总是拿第 0 件」：把光标换成第一种物品。
                if !snapshot.carried.is_empty() {
                    snapshot.carried.item = 1;
                }
            }
            "bundle_slots" => {
                // 模拟「装进去不扣源槽」：把第一格的内容抄到光标上。
                if let Some(slot) = snapshot.slots.first() {
                    snapshot.carried = slot.clone();
                }
            }
            "bundle_selected" => {
                // 模拟「选中下标不生效」：把收纳袋组件补丁的第一个字节改掉，
                // 选中格场景会立刻在逐字节比较里暴露。
                for stack in &mut snapshot.slots {
                    if let Some((_, bytes)) = stack.added.first_mut()
                        && !bytes.is_empty()
                    {
                        bytes[0] ^= 1;
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    /// `NautilusInventoryMenu`：两格（鞍、身体）和玩家 36 格逐步点击。
    ///
    /// `NautilusInventoryMenu`: saddle, body and the player's 36 slots, click by click.
    fn replay_nautilus_mount(&mut self, case: &Case) -> Result<(), String> {
        self.cases += 1;
        let mut replay = Replay::nautilus_mount(
            &pairs(&case.container),
            &plain_pairs(&case.inventory),
            case.creative,
        );
        let snapshot = replay.open();
        self.compare(&format!("case {} open", case.id), &snapshot, &case.open);
        for (index, step) in case.steps.iter().enumerate() {
            let input = ContainerInput::from_id(i32::from(step.input));
            let snapshot = replay.click(step.slot, step.button, input);
            self.steps += 1;
            self.compare(
                &format!("case {} step {index}", case.id),
                &snapshot,
                &step.outcome,
            );
        }
        Ok(())
    }

    /// `HorseInventoryMenu`：马、驴、骡、羊驼、骷髅马的鞍、身体、箱子格和玩家 36 格逐步点击。
    /// 鞍位能不能用由 Bamboo 自己按驯服 / 幼年算（`canUseSlot`），不抄官方的答案。
    ///
    /// `HorseInventoryMenu`: saddle, body, chest and the player's 36 slots of a horse,
    /// donkey, mule, llama or skeleton horse, click by click. Bamboo works out whether the
    /// saddle slot is usable (`canUseSlot`) from the tame and baby flags itself.
    fn replay_horse_mount(&mut self, case: &Case) -> Result<(), String> {
        use mc_bamboo_blocks::entity::mob::{Mob, MobType};
        self.cases += 1;
        let kind = MobType::by_entity_type(case.mount_type)
            .filter(|kind| kind.is_equine())
            .ok_or_else(|| {
                format!(
                    "case {}: unknown mount entity type {}",
                    case.id, case.mount_type
                )
            })?;
        let columns = usize::from(case.columns);
        if columns > 5 || case.container.len() != 2 + 3 * columns {
            return Err(format!("case {}: invalid mount inventory size", case.id));
        }
        // 改坏：按鹦鹉螺的规则建坐骑，鞍位和身体位的判定都会错。
        // Break test: build the mount with nautilus rules so saddle and body checks go wrong.
        let kind = if self.break_test.as_deref() == Some("horse_slots") {
            MobType::Nautilus
        } else {
            kind
        };
        let mut mount = Mob::new(kind);
        if let Some(state) = mount.equine.as_mut() {
            state.tame = case.tame;
            state.chested = case.columns > 0;
        }
        if case.baby {
            mount.age = -24000;
        }
        let mut replay = Replay::mount(
            &mount,
            case.columns,
            &pairs(&case.container),
            &plain_pairs(&case.inventory),
            case.creative,
        );
        let snapshot = replay.open();
        self.compare(&format!("case {} open", case.id), &snapshot, &case.open);
        for (index, step) in case.steps.iter().enumerate() {
            let input = ContainerInput::from_id(i32::from(step.input));
            let snapshot = replay.click(step.slot, step.button, input);
            self.steps += 1;
            self.compare(
                &format!("case {} step {index}", case.id),
                &snapshot,
                &step.outcome,
            );
        }
        Ok(())
    }

    /// `MerchantMenu`：固定交易表，付款两格加结果格和玩家 36 格逐步点击。
    ///
    /// `MerchantMenu`: a fixed trade list, two payment slots, a result slot and the
    /// player's 36 slots, click by click.
    fn replay_merchant(&mut self, case: &Case) -> Result<(), String> {
        self.cases += 1;
        let offers = case
            .offers
            .iter()
            .map(
                |&[
                    item_a,
                    count_a,
                    item_b,
                    count_b,
                    result,
                    result_count,
                    max_uses,
                ]| {
                    mc_bamboo_protocol::merchant::MerchantOffer {
                        base_cost_a: mc_bamboo_protocol::merchant::ItemCost::new(item_a, count_a),
                        cost_b: (item_b != 0)
                            .then(|| mc_bamboo_protocol::merchant::ItemCost::new(item_b, count_b)),
                        result: mc_bamboo_protocol::item::ItemStack::new(result, result_count),
                        uses: 0,
                        max_uses,
                        reward_exp: true,
                        special_price_diff: 0,
                        demand: 0,
                        price_multiplier: 0.0,
                        xp: 1,
                    }
                },
            )
            .collect();
        let mut replay = Replay::merchant(
            offers,
            &pairs(&case.container),
            &plain_pairs(&case.inventory),
        );
        let snapshot = replay.open();
        self.compare(&format!("case {} open", case.id), &snapshot, &case.open);
        for (index, step) in case.steps.iter().enumerate() {
            let snapshot = if let Some(trade) = step.select_trade {
                replay.select_trade(trade);
                replay.snapshot()
            } else {
                let input = ContainerInput::from_id(i32::from(step.input));
                replay.click(step.slot, step.button, input)
            };
            self.steps += 1;
            self.compare(
                &format!("case {} step {index}", case.id),
                &snapshot,
                &step.outcome,
            );
        }
        Ok(())
    }

    /// `LecternMenu`：按钮改页码或取书，比对槽位、光标、`state_id` 和页码。
    ///
    /// Replays lectern buttons and compares slots, the cursor, `state_id`, and the page.
    fn replay_lectern(&mut self, case: &Case) -> Result<(), String> {
        self.cases += 1;
        let (item, count) = case
            .container
            .first()
            .map(ContainerEntry::pair)
            .unwrap_or((0, 0));
        let (mut replay, snapshot) =
            LecternReplay::open(item, count, case.page_count, case.may_build);
        self.compare_lectern(&format!("case {} open", case.id), &snapshot, &case.open);
        for (index, step) in case.steps.iter().enumerate() {
            let snapshot = replay.press(step.button_id);
            self.steps += 1;
            self.compare_lectern(
                &format!("case {} step {index}", case.id),
                &snapshot,
                &step.outcome,
            );
        }
        Ok(())
    }

    fn compare(&mut self, place: &str, ours: &Snapshot, official: &Outcome) {
        self.checks += 1;
        if ours.state_id != official.state {
            self.mismatch(format!(
                "{place}: state id: official {}, bamboo {}",
                official.state, ours.state_id
            ));
        }
        if triple(&ours.carried) != official.carried {
            self.mismatch(format!(
                "{place}: carried: official {:?}, bamboo {}",
                official.carried,
                describe(&ours.carried)
            ));
        }
        if ours.data != official.data {
            self.mismatch(format!(
                "{place}: data: official {:?}, bamboo {:?}",
                official.data, ours.data
            ));
        }
        if ours.slots.len() != official.slots.len() {
            self.mismatch(format!(
                "{place}: menu has {} slots, official {}",
                ours.slots.len(),
                official.slots.len()
            ));
            return;
        }
        self.slots += ours.slots.len();
        for (index, (ours, official)) in ours.slots.iter().zip(&official.slots).enumerate() {
            if triple(ours) != *official {
                self.mismatch(format!(
                    "{place}: slot {index}: official {:?}, bamboo {}",
                    official,
                    describe(ours)
                ));
            }
        }
    }

    fn compare_lectern(&mut self, place: &str, ours: &LecternSnapshot, official: &Outcome) {
        self.checks += 1;
        if ours.state_id != official.state {
            self.mismatch(format!(
                "{place}: state id: official {}, bamboo {}",
                official.state, ours.state_id
            ));
        }
        if ours.page != official.page {
            self.mismatch(format!(
                "{place}: page: official {}, bamboo {}",
                official.page, ours.page
            ));
        }
        // 讲台重放只放物品和数量。页文本在 `page` 里比，不比组件补丁。
        // The lectern replay stores the item and count. Page text is the `page` field, not the patch.
        if id_count(&triple(&ours.carried)) != id_count(&official.carried) {
            self.mismatch(format!(
                "{place}: carried: official {:?}, bamboo {}",
                official.carried,
                describe(&ours.carried)
            ));
        }
        if ours.slots.len() != official.slots.len() {
            self.mismatch(format!(
                "{place}: menu has {} slots, official {}",
                ours.slots.len(),
                official.slots.len()
            ));
            return;
        }
        self.slots += ours.slots.len();
        for (index, (ours, official_slot)) in ours.slots.iter().zip(&official.slots).enumerate() {
            if id_count(&triple(ours)) != id_count(official_slot) {
                self.mismatch(format!(
                    "{place}: slot {index}: official {:?}, bamboo {}",
                    official_slot,
                    describe(ours)
                ));
            }
        }
    }

    fn mismatch(&mut self, message: String) {
        if self.mismatches.len() < self.show {
            println!("MISMATCH {message}");
        }
        self.mismatches.push(message);
    }

    fn finish(&self) -> Result<(), String> {
        if !self.ended {
            return Err("MenuOracle.java stopped before its end line".to_owned());
        }
        println!(
            "menu: {} cases, {} clicks; compared {} states ({} slots)",
            self.cases, self.steps, self.checks, self.slots
        );
        println!(
            "menu: {} recipe placement cases, {} placement packets",
            self.places, self.place_packets
        );
        println!("MENU RESULT: {} mismatches", self.mismatches.len());
        if self.mismatches.is_empty() {
            Ok(())
        } else {
            Err(format!("{} menu mismatches", self.mismatches.len()))
        }
    }
}

fn shape_of(name: &str) -> Option<ReplayShape> {
    match name {
        "chest3" => Some(ReplayShape::Chest(3)),
        "chest6" => Some(ReplayShape::Chest(6)),
        "hopper" => Some(ReplayShape::Hopper),
        "dispenser" => Some(ReplayShape::Dispenser),
        "shulker" => Some(ReplayShape::ShulkerBox),
        "inventory" => Some(ReplayShape::Inventory),
        "crafting" => Some(ReplayShape::Crafting),
        "crafter" => Some(ReplayShape::Crafter),
        "stonecutter" => Some(ReplayShape::Stonecutter),
        "smithing" => Some(ReplayShape::Smithing),
        "furnace" => Some(ReplayShape::Furnace),
        "blast_furnace" => Some(ReplayShape::BlastFurnace),
        "smoker" => Some(ReplayShape::Smoker),
        "brewing" => Some(ReplayShape::Brewing),
        "loom" => Some(ReplayShape::Loom),
        "grindstone" => Some(ReplayShape::Grindstone),
        "anvil" => Some(ReplayShape::Anvil),
        "cartography" => Some(ReplayShape::Cartography),
        "enchantment" => Some(ReplayShape::Enchantment),
        "merchant" => Some(ReplayShape::Merchant),
        _ => None,
    }
}

fn stack_with_patch(item: i32, count: i32, hex: &str) -> Result<ItemStack, String> {
    let bytes = unhex(hex)?;
    let mut cursor = Cursor::new(&bytes);
    let patch = ComponentPatch::read(&mut cursor).map_err(|error| error.to_string())?;
    cursor.finish().map_err(|error| error.to_string())?;
    let (added, removed) = patch.to_opaque();
    // 官方的 `getComponentsPatch()` 是「相对默认组件的补丁」，所以直接把这串字节
    // 作为物品堆的补丁就是官方那份组件表；`set` 时不会再凭空多出默认项。
    Ok(ItemStack {
        item,
        count,
        added,
        removed,
        bundle_selected: None,
    })
}

pub(super) fn unhex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err(format!("odd hex length {}", text.len()));
    }
    (0..text.len() / 2)
        .map(|index| {
            u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
                .map_err(|error| format!("bad hex: {error}"))
        })
        .collect()
}

/// 合成格和工作台材料放进菜单时的槽位。和 `ReplayShape::seed_slot` 一样。
///
/// Where a grid index lands in the menu. Matches `ReplayShape::seed_slot`.
fn work_slot(shape: ReplayShape, index: usize) -> Option<usize> {
    match shape {
        ReplayShape::Inventory | ReplayShape::Crafting => Some(index + 1),
        ReplayShape::Stonecutter
        | ReplayShape::Smithing
        | ReplayShape::Furnace
        | ReplayShape::BlastFurnace
        | ReplayShape::Smoker
        | ReplayShape::Brewing
        | ReplayShape::Loom
        | ReplayShape::Grindstone
        | ReplayShape::Anvil
        | ReplayShape::Cartography
        | ReplayShape::Enchantment
        | ReplayShape::Crafter => Some(index),
        _ => None,
    }
}

fn pairs(entries: &[ContainerEntry]) -> Vec<(i32, i32)> {
    entries.iter().map(ContainerEntry::pair).collect()
}

fn plain_pairs(entries: &[[i32; 2]]) -> Vec<(i32, i32)> {
    entries.iter().map(|&[item, count]| (item, count)).collect()
}

/// 出错时打印成 `(物品, 数量, 补丁)`，空槽写成 `empty`。
fn id_count(triple: &(i32, i32, String)) -> [i32; 2] {
    [triple.0, triple.1]
}

fn describe(stack: &ItemStack) -> String {
    let (item, count, patch) = triple(stack);
    if item == 0 {
        "empty".to_owned()
    } else if patch.is_empty() {
        format!("({item}, {count})")
    } else {
        format!("({item}, {count}, {patch})")
    }
}

/// 官方写出的 `[物品, 数量, 补丁十六进制]`。空物品没有补丁。
fn triple(stack: &ItemStack) -> (i32, i32, String) {
    if stack.is_empty() {
        return (0, 0, String::new());
    }
    let mut bytes = Vec::new();
    stack.patch().write(&mut bytes);
    let patch = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    (stack.item, stack.count, patch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_forward_the_case_selection() {
        let options =
            Options::parse(&["--case", "7", "--seed", "3", "--show", "2"]).expect("valid options");
        assert_eq!(options.forwarded, ["--case", "7", "--seed", "3"]);
        assert_eq!(options.show, Some(2));
        assert!(Options::parse(&["--bogus"]).is_err());
    }

    #[test]
    fn every_shape_has_a_name() {
        for (name, shape) in [
            ("chest3", ReplayShape::Chest(3)),
            ("chest6", ReplayShape::Chest(6)),
            ("hopper", ReplayShape::Hopper),
            ("dispenser", ReplayShape::Dispenser),
            ("shulker", ReplayShape::ShulkerBox),
            ("inventory", ReplayShape::Inventory),
            ("crafting", ReplayShape::Crafting),
            ("crafter", ReplayShape::Crafter),
            ("stonecutter", ReplayShape::Stonecutter),
            ("smithing", ReplayShape::Smithing),
            ("furnace", ReplayShape::Furnace),
            ("blast_furnace", ReplayShape::BlastFurnace),
            ("smoker", ReplayShape::Smoker),
            ("brewing", ReplayShape::Brewing),
            ("loom", ReplayShape::Loom),
            ("grindstone", ReplayShape::Grindstone),
            ("anvil", ReplayShape::Anvil),
            ("cartography", ReplayShape::Cartography),
            ("enchantment", ReplayShape::Enchantment),
        ] {
            assert_eq!(shape_of(name), Some(shape));
        }
        assert_eq!(shape_of("unknown_menu"), None);
    }
}
