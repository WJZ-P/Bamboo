//! 测试方块和测试实例方块的界面包：官方 `ServerGamePacketListenerImpl.handleSetTestBlock` 和
//! `handleTestInstanceBlockAction`。
//!
//! The test block and test instance block screens: vanilla
//! `ServerGamePacketListenerImpl.handleSetTestBlock` and `handleTestInstanceBlockAction`.

use crate::{
    gametest::registry::{Registry, TestKind},
    global::Global,
    inbound::PlayerId,
    region::{Region, block_entity_cell},
};
use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    packet::play::{
        TestBlockMode, TestInstanceAction, TestInstanceBlockAction, TestInstanceBlockStatus,
        TestInstanceData,
    },
    text::{Color, Component},
};

/// `Rotation.getSerializedName`，按序号。
///
/// `Rotation.getSerializedName` by ordinal.
const ROTATIONS: [&str; 4] = [
    "none",
    "clockwise_90",
    "clockwise_180",
    "counterclockwise_90",
];

/// `TestInstanceBlockEntity.Status.getSerializedName`，按序号。
///
/// `TestInstanceBlockEntity.Status.getSerializedName` by ordinal.
const STATUSES: [&str; 3] = ["cleared", "running", "finished"];

fn allowed(region: &Region, player: PlayerId) -> bool {
    region
        .players
        .get(&player)
        .is_some_and(|player| crate::command_block::player_can_use(player))
}

fn set_entry(entries: &mut Vec<(String, Tag)>, key: &str, value: Tag) {
    match entries.iter_mut().find(|(existing, _)| existing == key) {
        Some(entry) => entry.1 = value,
        None => entries.push((key.to_owned(), value)),
    }
}

/// `handleSetTestBlock`：要能用管理员方块；这一格是测试方块实体时 `setMode`（方块状态的
/// `mode` 跟着改，标志 2）、`setMessage`、`setChanged`，再 `sendBlockUpdated`。
///
/// `handleSetTestBlock`: game master blocks only; when the cell holds a test block entity,
/// `setMode` (the `mode` state follows with flag 2), `setMessage`, `setChanged`, then
/// `sendBlockUpdated`.
pub(crate) fn on_set_test_block(
    region: &mut Region,
    player: PlayerId,
    pos: BlockPos,
    mode: TestBlockMode,
    message: String,
) {
    if !allowed(region, player)
        || block_entity_cell::type_name(region, pos) != Some("minecraft:test_block")
    {
        return;
    }
    let Ok(Tag::Compound(mut entries)) = block_entity_cell::read(region, pos) else {
        return;
    };
    sync_mode(region, pos, mode.serialized_name());
    set_entry(
        &mut entries,
        "mode",
        Tag::String(mode.serialized_name().to_owned()),
    );
    set_entry(&mut entries, "message", Tag::String(message));
    let _ = block_entity_cell::set_data(region, pos, &Tag::Compound(entries));
}

/// `TestBlockEntity.updateBlockState`：方块还是测试方块时把 `mode` 写进方块状态，只通知客户端。
///
/// `TestBlockEntity.updateBlockState`: while the block is still a test block, write `mode`
/// into its state, notifying clients only.
fn sync_mode(region: &mut Region, pos: BlockPos, mode: &str) {
    if let Some(state) = region.chunks.block(pos).map(BlockState)
        && state.is(mc_bamboo_data::blocks::TEST_BLOCK)
        && let Some(next) = state.try_with_text("mode", mode)
        && state != next
    {
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block(pos, next, mc_bamboo_blocks::world::UPDATE_CLIENTS);
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }
}

/// `handleTestInstanceBlockAction` 里只回界面状态的两种动作：`init` / `query`。
///
/// The two `handleTestInstanceBlockAction` actions that only answer with the screen status:
/// `init` / `query`.
pub(crate) fn is_query(action: TestInstanceAction) -> bool {
    matches!(action, TestInstanceAction::Init | TestInstanceAction::Query)
}

/// `handleTestInstanceBlockAction` 的 `init` / `query`：要能用管理员方块，这一格要是测试实例
/// 方块实体；回界面状态，`query` 还带登记结构的尺寸。别的动作要放结构、跑测试，交给主控的
/// [`on_test_instance_edit`]。
///
/// `init` / `query` of `handleTestInstanceBlockAction`: game master blocks only, and the cell
/// must hold a test instance block entity; answer with the screen status, `query` adding the
/// registered structure's size. The other actions place structures and run tests and go to the
/// master's [`on_test_instance_edit`].
pub(crate) fn on_test_instance_action(
    region: &mut Region,
    player: PlayerId,
    request: TestInstanceBlockAction,
) {
    if !is_query(request.action) || !editable(region, player, request.pos) {
        return;
    }
    let registry = region.global.data.game_tests().clone();
    let instance = request
        .data
        .test
        .as_deref()
        .and_then(|key| TestInstance::lookup(&registry, key));
    let status = instance.as_ref().map_or_else(
        || Component::translate("test_instance.description.no_test", []).color(Color::Red),
        TestInstance::describe,
    );
    let size = if request.action == TestInstanceAction::Query {
        instance.and_then(|test| structure_size(region, &test.structure))
    } else {
        None
    };
    region.links.send(
        player,
        &TestInstanceBlockStatus {
            status: &status,
            size,
        },
    );
}

/// `handleTestInstanceBlockAction` 的其余动作：先 `set(data)`，再按动作 `resetTest`、
/// `saveTest`、`exportTest`、`runTest`。主控借整个世界执行（结构可能跨岛，运行要全服的测试状态）。
///
/// The remaining `handleTestInstanceBlockAction` actions: `set(data)`, then `resetTest`,
/// `saveTest`, `exportTest` or `runTest`. The master runs them with the whole world borrowed
/// (structures may cross islands, and a run needs the server-wide test state).
pub(crate) fn on_test_instance_edit(
    global: &mut Global,
    region: &mut crate::command::CommandWorld<'_>,
    player: PlayerId,
    request: TestInstanceBlockAction,
) {
    let pos = request.pos;
    if is_query(request.action) || !editable(region, player, pos) {
        return;
    }
    set(region, pos, &request.data);
    let registry = global.packs.data.game_tests().clone();
    match request.action {
        TestInstanceAction::Reset => {
            crate::command::test::reset_test(region, &registry, player, pos);
        }
        TestInstanceAction::Save => {
            save_test(region, &registry, player, pos);
        }
        TestInstanceAction::Export => {
            // `exportTest`：先 `saveTest`；专用服上 `testTemplates` 是空的（只有开发环境设
            // `StructureUtils.testStructuresTargetDir`），所以接着报导出已关。
            // `exportTest`: `saveTest` first; `testTemplates` is null on a dedicated server
            // (only development sets `StructureUtils.testStructuresTargetDir`), so exporting
            // then reports that it is disabled.
            if save_test(region, &registry, player, pos) {
                let content =
                    Component::text("Test structure exporting is disabled").color(Color::Red);
                crate::chat::send_system_message(region, player, &content, false);
            }
        }
        TestInstanceAction::Run => {
            crate::command::test::run_test_block(global, region, &registry, player, pos);
        }
        _ => {}
    }
}

fn editable(region: &Region, player: PlayerId, pos: BlockPos) -> bool {
    allowed(region, player)
        && block_entity_cell::type_name(region, pos) == Some("minecraft:test_instance_block")
}

/// `TestInstanceBlockEntity.saveTest`：结构名取登记测试的 `structure`，没有登记的测试时取
/// 测试键本身；都没有时报 `unable_to_save`。按方块数据的尺寸和忽略实体存下结构区（跳过空气
/// 和结构空位），写盘不回话。返回有没有定下结构名。
///
/// `TestInstanceBlockEntity.saveTest`: the structure name is the registered test's
/// `structure`, or the test key itself without a registered test; with neither it reports
/// `unable_to_save`. The structure box is saved with the block data's size and ignore-entities
/// (skipping air and structure voids) and written without a reply. Returns whether a structure
/// name was found.
fn save_test(region: &mut Region, registry: &Registry, player: PlayerId, pos: BlockPos) -> bool {
    let Some(data) = get(region, pos) else {
        return false;
    };
    let name = data.test.as_deref().map(|key| {
        registry
            .instance(key)
            .map_or_else(|| key.to_owned(), |test| test.structure.clone())
    });
    let Some(name) = name else {
        let content = Component::translate(
            "test_instance_block.error.unable_to_save",
            [pos.x.into(), pos.y.into(), pos.z.into()],
        )
        .color(Color::Red);
        crate::chat::send_system_message(region, player, &content, false);
        return false;
    };
    let origin = pos.offset(0, 1, 1);
    if let Some(template) = crate::structure_template::fill_from_world_skipping_air(
        region,
        origin,
        data.size,
        !data.ignore_entities,
    ) {
        region.global.templates.save_quietly(&name, template);
    }
    true
}

/// `TestInstanceBlockEntity.set`：整份 `data` 换掉，再 `setChanged`。区块里那份 NBT 的
/// `data` 键随之改写，其余键（`errors`）不动。
///
/// `TestInstanceBlockEntity.set`: replace the whole `data`, then `setChanged`. The chunk
/// NBT's `data` key is rewritten; other keys (`errors`) stay.
pub(crate) fn set(region: &mut Region, pos: BlockPos, data: &TestInstanceData) -> bool {
    let Ok(Tag::Compound(mut entries)) = block_entity_cell::read(region, pos) else {
        return false;
    };
    set_entry(&mut entries, "data", data_tag(data));
    block_entity_cell::set_data(region, pos, &Tag::Compound(entries)).is_ok()
}

/// 读测试实例方块的 `data`：测试键、尺寸、旋转、是否忽略实体和状态（错误消息不读）。这一格
/// 不是测试实例方块或数据读不出时是 `None`。
///
/// Read a test instance block's `data`: test key, size, rotation, ignore-entities and status
/// (the error message is not read). `None` when the cell is no test instance block or the data
/// does not read.
pub(crate) fn get(region: &Region, pos: BlockPos) -> Option<TestInstanceData> {
    if block_entity_cell::type_name(region, pos) != Some("minecraft:test_instance_block") {
        return None;
    }
    let Ok(Tag::Compound(entries)) = block_entity_cell::read(region, pos) else {
        return None;
    };
    let data = entries.iter().find_map(|(name, value)| match value {
        Tag::Compound(data) if name == "data" => Some(data),
        _ => None,
    })?;
    let field = |key: &str| {
        data.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };
    let text = |key: &str| match field(key) {
        Some(Tag::String(text)) => Some(text.as_str()),
        _ => None,
    };
    let size = match field("size") {
        Some(Tag::IntArray(values)) if values.len() == 3 => [values[0], values[1], values[2]],
        _ => [1, 1, 1],
    };
    let rotation = text("rotation")
        .and_then(|name| ROTATIONS.iter().position(|known| *known == name))
        .unwrap_or(0) as u8;
    let status = text("status")
        .and_then(|name| STATUSES.iter().position(|known| *known == name))
        .unwrap_or(0) as u8;
    Some(TestInstanceData {
        test: text("test").map(str::to_owned),
        size,
        rotation,
        ignore_entities: matches!(field("ignore_entities"), Some(Tag::Byte(1))),
        status,
        error_message: None,
    })
}

/// `TestInstanceBlockEntity.Data.CODEC`：`test` 可省，`size`、`rotation`、`ignore_entities`、
/// `status` 必填，`error_message` 可省。
///
/// `TestInstanceBlockEntity.Data.CODEC`: optional `test`, required `size`, `rotation`,
/// `ignore_entities` and `status`, optional `error_message`.
fn data_tag(data: &TestInstanceData) -> Tag {
    let mut entries = Vec::with_capacity(6);
    if let Some(test) = &data.test {
        entries.push(("test".to_owned(), Tag::String(test.clone())));
    }
    entries.push(("size".to_owned(), Tag::IntArray(data.size.to_vec())));
    entries.push((
        "rotation".to_owned(),
        Tag::String(ROTATIONS[usize::from(data.rotation & 3)].to_owned()),
    ));
    entries.push((
        "ignore_entities".to_owned(),
        Tag::Byte(i8::from(data.ignore_entities)),
    ));
    entries.push((
        "status".to_owned(),
        Tag::String(STATUSES[usize::from(data.status.min(2))].to_owned()),
    ));
    if let Some(message) = &data.error_message {
        entries.push(("error_message".to_owned(), message.tag().clone()));
    }
    Tag::Compound(entries)
}

/// `TestInstanceBlockEntity.getStructureSize`：测试登记的结构模板的尺寸。
///
/// `TestInstanceBlockEntity.getStructureSize`: the size of the test's structure template.
fn structure_size(region: &Region, structure: &str) -> Option<[i32; 3]> {
    let found = region.global.templates.get(structure)?;
    let (x, y, z) = found.template().size;
    Some([x, y, z])
}

/// `GameTestInstance` 里界面要显示的几项。
///
/// The parts of a `GameTestInstance` the screen shows.
#[derive(Debug, Clone, PartialEq)]
struct TestInstance {
    /// `function` 类型的测试函数；`block_based` 时是 `None`。
    ///
    /// The test function of a `function` test; `None` for `block_based`.
    function: Option<String>,
    structure: String,
    /// `Holder.getRegisteredName`：引用写注册名，内联定义写 `[unregistered]`。
    ///
    /// `Holder.getRegisteredName`: the registered name of a reference, `[unregistered]` for
    /// an inline definition.
    environment: String,
    dimension: String,
}

impl TestInstance {
    /// 在这一代的 `test_instance` 表里找（`registry.get(key)`）。
    ///
    /// Look the key up in this generation's `test_instance` table (`registry.get(key)`).
    fn lookup(registry: &Registry, key: &str) -> Option<Self> {
        let instance = registry.instance(key)?;
        Some(Self {
            function: match &instance.kind {
                TestKind::Function(name) => Some(name.clone()),
                TestKind::BlockBased => None,
            },
            structure: instance.structure.clone(),
            environment: instance.environment.registered_name().to_owned(),
            dimension: instance.dimension.clone(),
        })
    }

    /// `GameTestInstance.describe`（`FunctionGameTestInstance` 在类型和结构之间插一行函数）。
    /// 每一行是 `descriptionRow`：翻译键带一个蓝色参数，后面追加一个换行；后面的行依次
    /// 追加在第一行的子组件里。
    ///
    /// `GameTestInstance.describe` (`FunctionGameTestInstance` inserts a function row between
    /// the type and the structure). Each row is `descriptionRow`: a translation with one blue
    /// argument followed by a newline; later rows are appended as children of the first.
    fn describe(&self) -> Component {
        let row = |key: &str, value: Component| {
            Component::translate(key, [value.color(Color::Blue).into()])
                .extra(Component::text("\n"))
        };
        let literal = |key: &str, value: &str| row(key, Component::text(value));
        let kind = if self.function.is_some() {
            "test_instance.type.function"
        } else {
            "test_instance.type.block_based"
        };
        let mut description = row(
            "test_instance.description.type",
            Component::translate(kind, []),
        );
        if let Some(function) = &self.function {
            description =
                description.extra(literal("test_instance.description.function", function));
        }
        let info = literal("test_instance.description.structure", &self.structure)
            .extra(literal(
                "test_instance.description.batch",
                &self.environment,
            ))
            .extra(literal(
                "test_instance.description.dimension",
                &self.dimension,
            ));
        description.extra(info)
    }
}

/// `TestBlockEntity.log`：消息不空白时 `LOGGER.info("Test {} (at {}): {}", mode, pos, message)`。
///
/// `TestBlockEntity.log`: `LOGGER.info("Test {} (at {}): {}", mode, pos, message)` when the
/// message is not blank.
pub(crate) fn log(region: &Region, pos: BlockPos) {
    let Ok(tag) = block_entity_cell::read(region, pos) else {
        return;
    };
    let Tag::Compound(entries) = &tag else {
        return;
    };
    let field = |key: &str| {
        entries
            .iter()
            .find_map(|(name, value)| match value {
                Tag::String(text) if name == key => Some(text.as_str()),
                _ => None,
            })
            .unwrap_or("")
    };
    let message = field("message");
    if !message.trim().is_empty() {
        tracing::info!(
            "Test {} (at {}): {}",
            field("mode"),
            format_args!("BlockPos{{x={}, y={}, z={}}}", pos.x, pos.y, pos.z),
            message
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::test_support::Scene;
    use mc_bamboo_blocks::archive::tag::string_or;
    use mc_bamboo_data::{blocks, packets::play::clientbound};
    use mc_bamboo_protocol::packet::play::TestInstanceData;

    /// 第一名玩家到现在为止收到的某种包的负载。
    ///
    /// The bodies of one packet kind the first player received so far.
    fn take(scene: &mut Scene, packet: i32) -> Vec<Vec<u8>> {
        scene.region.links.flush();
        scene.players[0]
            .1
            .take_frames()
            .into_iter()
            .filter(|(id, _)| *id == packet)
            .map(|(_, body)| body)
            .collect()
    }

    fn data(test: Option<&str>) -> TestInstanceData {
        TestInstanceData {
            test: test.map(str::to_owned),
            size: [3, 4, 5],
            rotation: 1,
            ignore_entities: true,
            status: 2,
            error_message: None,
        }
    }

    #[test]
    fn a_game_master_edits_the_mode_and_message_of_a_test_block() {
        let mut scene = Scene::new(&[("Builder", 2), ("Guest", 0)]);
        let op = scene.id(0);
        let guest = scene.id(1);
        let pos = BlockPos::new(0, -60, 0);
        scene.run("setblock 0 -60 0 test_block[mode=start]");
        on_set_test_block(
            &mut scene.region,
            guest,
            pos,
            TestBlockMode::Log,
            "no".into(),
        );
        let tag = block_entity_cell::read(&scene.region, pos).unwrap();
        assert_ne!(string_or(&tag, "message"), Some("no"));

        on_set_test_block(
            &mut scene.region,
            op,
            pos,
            TestBlockMode::Accept,
            "done".into(),
        );
        let tag = block_entity_cell::read(&scene.region, pos).unwrap();
        assert_eq!(string_or(&tag, "mode"), Some("accept"));
        assert_eq!(string_or(&tag, "message"), Some("done"));
        let state = BlockState(scene.region.chunks.block(pos).unwrap());
        assert!(state.is(blocks::TEST_BLOCK));
        assert_eq!(state.property_text("mode"), Some("accept"));
        // `getUpdateTag` 是 `saveCustomOnly`：区块包和方块实体更新包都带这三项。
        // `getUpdateTag` is `saveCustomOnly`: chunk and block entity packets carry all three.
        let bytes = crate::structure_editor::update_bytes(
            scene.region.chunks.chunk(pos.chunk()),
            pos,
            mc_bamboo_data::registries::block_entity_type::TEST_BLOCK,
        )
        .unwrap();
        let mut expected = Vec::new();
        Tag::Compound(vec![
            ("mode".into(), Tag::String("accept".into())),
            ("message".into(), Tag::String("done".into())),
            ("powered".into(), Tag::Byte(0)),
        ])
        .write_network(&mut expected);
        assert_eq!(bytes, expected);
    }

    #[test]
    fn query_describes_the_registered_test_and_its_structure_size() {
        let core = crate::gametest::registry::Registry::core();
        let test = TestInstance::lookup(core, "minecraft:always_pass").unwrap();
        assert_eq!(
            test,
            TestInstance {
                function: Some("minecraft:always_pass".into()),
                structure: "minecraft:empty".into(),
                environment: "minecraft:default".into(),
                dimension: "minecraft:overworld".into(),
            }
        );
        let row = |key: &str, value: Component| {
            Component::translate(key, [value.color(Color::Blue).into()])
                .extra(Component::text("\n"))
        };
        let expected = row(
            "test_instance.description.type",
            Component::translate("test_instance.type.function", []),
        )
        .extra(row(
            "test_instance.description.function",
            Component::text("minecraft:always_pass"),
        ))
        .extra(
            row(
                "test_instance.description.structure",
                Component::text("minecraft:empty"),
            )
            .extra(row(
                "test_instance.description.batch",
                Component::text("minecraft:default"),
            ))
            .extra(row(
                "test_instance.description.dimension",
                Component::text("minecraft:overworld"),
            )),
        );
        assert_eq!(test.describe(), expected);
        assert_eq!(TestInstance::lookup(core, "minecraft:missing"), None);

        let mut scene = Scene::new(&[("Builder", 2)]);
        let op = scene.id(0);
        let pos = BlockPos::new(0, -60, 0);
        scene.run("setblock 0 -60 0 test_instance_block");
        scene.players[0].1.take_frames();
        on_test_instance_action(
            &mut scene.region,
            op,
            TestInstanceBlockAction {
                pos,
                action: TestInstanceAction::Init,
                data: data(None),
            },
        );
        on_test_instance_action(
            &mut scene.region,
            op,
            TestInstanceBlockAction {
                pos,
                action: TestInstanceAction::Query,
                data: data(Some("minecraft:always_pass")),
            },
        );
        let statuses = take(&mut scene, clientbound::TEST_INSTANCE_BLOCK_STATUS);
        let encode = |status: &Component, size| {
            let mut out = Vec::new();
            mc_bamboo_protocol::packet::ClientboundPacket::write_body(
                &TestInstanceBlockStatus { status, size },
                &mut out,
            );
            out
        };
        let no_test =
            Component::translate("test_instance.description.no_test", []).color(Color::Red);
        let size = structure_size(&scene.region, "minecraft:empty");
        assert!(size.is_some(), "内置的 minecraft:empty 模板");
        assert_eq!(
            statuses,
            [encode(&no_test, None), encode(&expected, size)],
            "init 不带尺寸，query 带登记结构的尺寸"
        );
        // 两个查询都不改方块实体。
        // Neither query touches the block entity.
        let tag = block_entity_cell::read(&scene.region, pos).unwrap();
        let saved = mc_bamboo_storage::chunk_nbt::field(&tag, "data").cloned();
        assert_ne!(saved, Some(data_tag(&data(None))));
    }

    #[test]
    fn set_and_save_store_the_data_and_save_without_a_test_reports_failure() {
        let mut scene = Scene::new(&[("Builder", 2)]);
        let op = scene.id(0);
        let pos = BlockPos::new(0, -60, 0);
        scene.run("setblock 0 -60 0 test_instance_block");
        on_test_instance_edit(
            &mut scene.global,
            &mut crate::command::CommandWorld::single(&mut scene.region),
            op,
            TestInstanceBlockAction {
                pos,
                action: TestInstanceAction::Set,
                data: data(Some("minecraft:always_pass")),
            },
        );
        let tag = block_entity_cell::read(&scene.region, pos).unwrap();
        // 存档按 `Data.CODEC` 的字段顺序重写，这里只比内容。
        // Saving rewrites the keys in `Data.CODEC` order, so compare the content only.
        let sorted = |tag: Option<&Tag>| match tag {
            Some(Tag::Compound(entries)) => {
                let mut entries = entries.clone();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                entries
            }
            _ => Vec::new(),
        };
        assert_eq!(
            sorted(mc_bamboo_storage::chunk_nbt::field(&tag, "data")),
            sorted(Some(&data_tag(&data(Some("minecraft:always_pass")))))
        );
        scene.players[0].1.take_frames();
        on_test_instance_edit(
            &mut scene.global,
            &mut crate::command::CommandWorld::single(&mut scene.region),
            op,
            TestInstanceBlockAction {
                pos,
                action: TestInstanceAction::Save,
                data: data(None),
            },
        );
        let chat = take(&mut scene, clientbound::SYSTEM_CHAT);
        let mut expected = Vec::new();
        mc_bamboo_protocol::packet::ClientboundPacket::write_body(
            &mc_bamboo_protocol::packet::play::SystemChat {
                content: &Component::translate(
                    "test_instance_block.error.unable_to_save",
                    [0.into(), (-60).into(), 0.into()],
                )
                .color(Color::Red),
                overlay: false,
            },
            &mut expected,
        );
        assert_eq!(chat, [expected]);
    }
}
