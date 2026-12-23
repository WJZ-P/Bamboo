//! 告示牌方块实体的数据，官方 `SignBlockEntity.getUpdateTag` 的结果。
//!
//! 区块包里的方块实体和之后的 `block_entity_data` 都用这一份字节。

use mc_bamboo_core::{
    BlockPos,
    sign::{LINES, SignContent, SignTextSlot, line_style, strip_formatting, styled_literal},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_storage::chunk_nbt::sign_text_tag;
use tracing::warn;

use crate::{inbound::PlayerId, interaction, region::Region};

/// `SignBlockEntity.playerIsTooFarAwayToEdit` 传给 `isWithinBlockInteractionRange` 的余量。
const EDIT_BUFFER: f64 = 4.0;

/// 告示牌的 `getUpdateTag`（`saveCustomOnly`）：`allow_op_features`（只在为真时写）、两面文字和
/// 上蜡标志，没有 id、坐标这些元数据。
///
/// The sign's `getUpdateTag` (`saveCustomOnly`): `allow_op_features` (only when true), both
/// sides and the waxed flag, without metadata such as the id or position.
pub fn update_tag_value(content: &SignContent) -> Tag {
    let mut entries = Vec::with_capacity(4);
    if content.allow_op_features {
        entries.push(("allow_op_features".to_owned(), Tag::Byte(1)));
    }
    entries.push(("front_text".to_owned(), sign_text_tag(&content.front)));
    entries.push(("back_text".to_owned(), sign_text_tag(&content.back)));
    entries.push(("is_waxed".to_owned(), Tag::Byte(content.waxed as i8)));
    Tag::Compound(entries)
}

/// [`update_tag_value`] 的网络字节。
pub fn update_tag(content: &SignContent) -> Vec<u8> {
    let mut out = Vec::new();
    update_tag_value(content).write_network(&mut out);
    out
}

/// `sign_update`：官方 `ServerGamePacketListenerImpl.handleSignUpdate` 和
/// `SignBlockEntity.updateSignText`。
///
/// 离线模式不做聊天过滤，每一行去掉格式码就是明文，过滤后的文字和明文相同。只有没上蜡、而且
/// 编辑器登记的正是这名玩家时才写得进去。官方 `updateMessages`：每行变成
/// `Component.literal(text)`，样式沿用原来那一行（点击事件也留着；开了文字过滤的玩家取过滤后
/// 那一行的样式）。写完清空编辑器，并按 `markUpdated` 的结果让这一格重新广播。
///
/// `sign_update`: vanilla `handleSignUpdate` and `SignBlockEntity.updateSignText`. Without a
/// chat filter each line is its plain text with format codes stripped, and the filtered text
/// equals it. Vanilla `updateMessages` makes each line `Component.literal(text)` with the old
/// line's style (click events included; a player with text filtering takes the style of the
/// filtered line).
pub(crate) fn on_sign_update(
    region: &mut Region,
    player: PlayerId,
    pos: BlockPos,
    lines: [String; LINES],
    slot: SignTextSlot,
) {
    let Some(uuid) = region
        .players
        .get(&player)
        .map(|player| *player.uuid.as_bytes())
    else {
        return;
    };
    // 区块一定在：世界里的区块都由模板生成。不是告示牌方块时 `sign` 返回 `None`。
    let Some(mut content) = region.chunks.sign(pos) else {
        return;
    };
    if content.waxed || content.editor != Some(uuid) {
        warn!(
            player = player.0,
            x = pos.x,
            y = pos.y,
            z = pos.z,
            "player just tried to change a non-editable sign"
        );
        return;
    }

    let (cancelled, replaced) = if region.hook_mask & (1 << mc_bamboo_plugin::abi::SIGN_EDIT) != 0 {
        let veto = crate::plugin::sign_edit(region, player, pos, slot, &lines);
        let Some(current) = region.chunks.sign(pos) else {
            return;
        };
        if current.waxed || current.editor != Some(uuid) {
            return;
        }
        content = current;
        veto
    } else {
        (false, None)
    };
    if !cancelled {
        let filtering = region
            .players
            .get(&player)
            .is_some_and(|player| player.client.text_filtering_enabled);
        let text = content.text_mut(slot);
        // `asMutable()` 先把原文抄成过滤后的那份；样式取自原来这一面按玩家设置看到的那几行。
        // 没有文字过滤器时 `FilteredText` 的原文和过滤后的相同，所以两份都写成同一行。
        // `asMutable()` first copies the raw lines over the filtered ones; the styles come from
        // the lines this player saw before. Without a text filter `FilteredText` has equal raw
        // and filtered strings, so both copies get the same line.
        let styles: Vec<_> = text.messages(filtering).iter().map(line_style).collect();
        let raw = text.messages.clone();
        *text = text.clone().with_filtered(raw);
        for ((index, new), style) in lines.iter().enumerate().zip(styles) {
            let line = match &replaced {
                Some(lines) => lines[index].tag().clone(),
                None => styled_literal(strip_formatting(new), style),
            };
            text.set_line(index, line.clone(), line);
        }
    }
    content.editor = None;
    // `updateSignText` 末尾总会 `sendBlockUpdated`，方块本身没变，但要重发方块实体数据。
    if region.chunks.set_sign(pos, content) {
        region.block_changes.changed.push(pos);
    }
}

/// 官方 `SignBlockEntity.executeClickCommandsIfPresent`：逐行看（开了文字过滤的玩家看过滤后的
/// 那一份）根样式里的点击事件。`run_command`、`show_dialog`、`custom` 三种都算处理过，但只有
/// `allow_op_features` 为真时才真的执行；不允许、又有处理过的行时，给玩家发红字的
/// `sign.click_actions_disabled`（快捷栏上方）。
///
/// 命令照 `createCommandSourceStack`：执行者是这名玩家，位置是告示牌中心，朝向为零，权限是游戏
/// 管理员（2），输出是 `CommandSource.NULL`（不回反馈、不通知 OP）。`custom` 在专用服上只打一条
/// 调试日志（`MinecraftServer.handleCustomClickAction`）。
///
/// Vanilla `SignBlockEntity.executeClickCommandsIfPresent`: look at each line's root click event
/// (the filtered copy for a player with text filtering). `run_command`, `show_dialog` and
/// `custom` all count as handled but only run while `allow_op_features` is true; when they may
/// not, a handled line earns the player the red `sign.click_actions_disabled` overlay.
///
/// Commands follow `createCommandSourceStack`: the player is the executor, the position is the
/// sign's centre, the rotation zero, the permission gamemaster (2), and the output
/// `CommandSource.NULL` (no feedback, no operator broadcast). On a dedicated server `custom`
/// only logs at debug level (`MinecraftServer.handleCustomClickAction`).
pub(crate) fn run_click_commands(
    region: &mut Region,
    player: PlayerId,
    pos: BlockPos,
    slot: SignTextSlot,
    filtering: bool,
) {
    let Some(content) = region.chunks.sign(pos) else {
        return;
    };
    let allowed = content.allow_op_features;
    let mut handled = false;
    for line in content.text(slot).messages(filtering) {
        let Some(event) = mc_bamboo_core::sign::click_event(line) else {
            continue;
        };
        let field = |key: &str| {
            event
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value)
        };
        let Some(Tag::String(action)) = field("action") else {
            continue;
        };
        match action.as_str() {
            "run_command" => {
                handled = true;
                if let (true, Some(Tag::String(command))) = (allowed, field("command")) {
                    run_sign_command(region, player, pos, command);
                }
            }
            "show_dialog" => {
                handled = true;
                if let (true, Some(dialog)) = (allowed, field("dialog")) {
                    show_dialog(region, player, dialog);
                }
            }
            "custom" => {
                handled = true;
                if allowed {
                    tracing::debug!(
                        "Received custom click action {:?} with payload {:?}",
                        field("id"),
                        field("payload")
                    );
                }
            }
            _ => {}
        }
    }
    if !allowed && handled {
        let message =
            mc_bamboo_protocol::text::Component::translate("sign.click_actions_disabled", [])
                .color(mc_bamboo_protocol::text::Color::Red);
        crate::chat::send_system_message(region, player, &message, true);
    }
}

/// 以告示牌为来源跑一条命令（`Commands.performPrefixedCommand`）。全局类命令和命令方块一样排给
/// 主控，带着这个来源、权限和静默输出。
///
/// Run one command with the sign as the source (`Commands.performPrefixedCommand`). Global
/// commands are queued for the master like a command block's, carrying this source, the
/// permission and the silent output.
fn run_sign_command(region: &mut Region, player: PlayerId, pos: BlockPos, command: &str) {
    let source = crate::command::source::Source {
        position: mc_bamboo_core::Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ),
        yaw: 0.0,
        pitch: 0.0,
        anchor: mc_bamboo_command::EntityAnchor::Feet,
        eye_height: 0.0,
        entity: Some(crate::command::source::Entity::Player(player)),
        island_bound: true,
        dim: None,
    };
    let bound = crate::datapack::exec::Bound {
        id: player,
        source,
        silent: true,
        traced: false,
        permission: Some(mc_bamboo_command::permission::GAMEMASTERS),
        function: false,
    };
    let mut pending = std::mem::take(&mut region.riding_global_effects);
    bound.enter(|| {
        crate::command::run_block_command(
            &mut crate::global_port::GlobalPort::Queued(&mut pending),
            &mut crate::command::CommandWorld::single(region),
            player,
            command,
        );
    });
    region.riding_global_effects = pending;
}

/// `Player.openDialog(holder)`：注册表里的对话框按编号发，内联的按官方 codec 整理后发。
/// 不认识的编号和整理不了的内联对话框不发。
///
/// `Player.openDialog(holder)`: a registered dialog goes by its id, an inline one after the
/// official codec normalises it. Unknown ids and inline dialogs that fail are not sent.
fn show_dialog(region: &mut Region, player: PlayerId, dialog: &Tag) {
    use mc_bamboo_protocol::packet::dialog::{ShowDialog, inline_definition, registered_id};
    match dialog {
        Tag::String(name) => {
            let name = if name.contains(':') {
                name.clone()
            } else {
                format!("minecraft:{name}")
            };
            if let Some(index) = registered_id(&name) {
                region.links.send(player, &ShowDialog::Registered(index));
            }
        }
        inline => {
            if let Ok(tag) = inline_definition(inline) {
                region.links.send(player, &ShowDialog::Inline(&tag));
            }
        }
    }
}

/// 解析 `allow_op_features` 告示牌各行时用的占位来源（官方 `createCommandSourceStack(null, …)`：
/// `CommandSource.NULL`，名字 `Sign`，没有实体）。
///
/// The placeholder source used to resolve the lines of an `allow_op_features` sign (vanilla
/// `createCommandSourceStack(null, …)`: `CommandSource.NULL`, named `Sign`, no entity).
const RESOLVE_SOURCE: PlayerId = PlayerId(i32::MIN + 4);

/// 官方 `SignBlockEntity.loadAdditional` 在已经挂到 `ServerLevel` 上时的 `resolveLines`：
/// `allow_op_features` 为真时以告示牌为来源（方块中心、朝向为零、游戏管理员权限、静默）展开两面
/// 每一行的选择器、计分板和 NBT；展开时抛异常的那一行留原文。没有这个标志的告示牌什么也不做。
/// 区块读盘时官方方块实体还没挂到世界上，不走这里。
///
/// Vanilla `SignBlockEntity.loadAdditional`'s `resolveLines` once the block entity is attached
/// to a `ServerLevel`: with `allow_op_features`, every line on both sides has its selectors,
/// scores and NBT resolved with the sign as the source (block centre, zero rotation, gamemaster
/// permission, silent); a line whose resolution throws keeps its text. Signs without the flag
/// are left alone. Chunk loads do not come here: vanilla's block entity has no level yet.
pub(crate) fn resolve_op_lines(region: &mut Region, pos: BlockPos) {
    let Some(mut content) = region.chunks.sign(pos) else {
        return;
    };
    if !content.allow_op_features {
        return;
    }
    let source = crate::command::source::Source {
        position: mc_bamboo_core::Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ),
        yaw: 0.0,
        pitch: 0.0,
        anchor: mc_bamboo_command::EntityAnchor::Feet,
        eye_height: 0.0,
        entity: None,
        island_bound: true,
        dim: None,
    };
    let bound = crate::datapack::exec::Bound {
        id: RESOLVE_SOURCE,
        source,
        silent: true,
        traced: false,
        permission: Some(mc_bamboo_command::permission::GAMEMASTERS),
        function: false,
    };
    bound.enter(|| {
        for text in [&mut content.front, &mut content.back] {
            for line in &mut text.messages {
                if crate::command::text::resolve_throws(&*region, RESOLVE_SOURCE, line) {
                    continue;
                }
                *line = crate::command::text::resolve(
                    &region.global.scoreboard,
                    &*region,
                    RESOLVE_SOURCE,
                    RESOLVE_SOURCE,
                    uuid::Uuid::nil(),
                    line,
                    0,
                )
                .into_tag();
            }
            // `asMutable` 只带原文，过滤后的文字丢掉（读入时已经丢过）。
            // `asMutable` carries the raw lines only; the filtered copy is dropped (already
            // dropped on decode).
            text.filtered = None;
        }
    });
    region.chunks.set_sign(pos, content);
}

/// 每 tick 清掉走远的编辑者，官方 `SignBlockEntity.tick` 和 `playerIsTooFarAwayToEdit`。
///
/// 官方的 `setAllowedPlayerEditor(null)` 不经过 `markUpdated`，所以清掉的编辑器不用发包。
pub(crate) fn tick_editors(region: &mut Region) {
    // `minecraft:block_interaction_range` 的官方上限是 64 格，只查告示牌附近网格内的玩家。
    // Vanilla clamps `block_interaction_range` to 64 blocks, so only check
    // nearby players from `player_grid`.
    const MAX_BLOCK_INTERACTION_RANGE: f64 = 64.0;
    let search_radius = MAX_BLOCK_INTERACTION_RANGE + EDIT_BUFFER;
    let mut stale = Vec::new();
    for (pos, editor) in region.chunks.sign_editors() {
        let in_range = region
            .player_grid
            .near(
                f64::from(pos.x) + 0.5,
                f64::from(pos.z) + 0.5,
                search_radius,
            )
            .filter_map(|id| region.players.get(&id))
            .any(|player| {
                *player.uuid.as_bytes() == editor
                    && interaction::within_block_interaction_range(
                        player.position(),
                        player.eye_height(),
                        player
                            .attributes
                            .value(mc_bamboo_data::registries::attribute::BLOCK_INTERACTION_RANGE),
                        pos,
                        EDIT_BUFFER,
                    )
            });
        if !in_range {
            stale.push(pos);
        }
    }
    for pos in stale {
        let Some(mut content) = region.chunks.sign(pos) else {
            continue;
        };
        content.editor = None;
        region.chunks.set_sign(pos, content);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{Direction, Hand, sign::DyeColor};
    use mc_bamboo_data::{
        blocks, items, packets::play::clientbound, registries::block_entity_type,
    };
    use mc_bamboo_protocol::{
        item::ItemStack,
        packet::{
            ClientboundPacket,
            play::{BlockEntityData, BlockUpdate, OpenSignEditor, PlayRequest},
        },
    };

    use super::*;
    use crate::{
        links::encode_frames,
        world::tests::{Frame, Harness, body_of, frames_with_id},
    };

    /// 空白的一面，`SignText.CODEC` 的默认值。
    const BLANK_SIDE: &str = "\
        09 00 08 6d 65 73 73 61 67 65 73 08 00 00 00 04 00 00 00 00 00 00 00 00 \
        08 00 05 63 6f 6c 6f 72 00 05 62 6c 61 63 6b \
        01 00 10 68 61 73 5f 67 6c 6f 77 69 6e 67 5f 74 65 78 74 00 00";

    /// 把 `"0a 00"` 这样的十六进制文本转成字节。
    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).expect("十六进制"))
            .collect()
    }

    #[test]
    fn a_blank_sign_has_both_sides_and_the_waxed_flag() {
        // 网络格式的根节点没有名字：根的类型之后直接是第一个条目的类型。
        let expected = hex(&format!(
            "0a 0a 00 0a 66 72 6f 6e 74 5f 74 65 78 74 {BLANK_SIDE} \
             0a 00 09 62 61 63 6b 5f 74 65 78 74 {BLANK_SIDE} \
             01 00 08 69 73 5f 77 61 78 65 64 00 00"
        ));
        assert_eq!(update_tag(&SignContent::BLANK), expected);
    }

    #[test]
    fn lines_colour_glow_and_wax_all_reach_the_tag() {
        let mut content = SignContent::BLANK;
        content.front.messages[0] = mc_bamboo_nbt::Tag::String("hi".to_owned());
        content.front.color = DyeColor::Red;
        content.front.glowing = true;
        content.waxed = true;

        let expected = hex(&format!(
            "0a 0a 00 0a 66 72 6f 6e 74 5f 74 65 78 74 \
             09 00 08 6d 65 73 73 61 67 65 73 08 00 00 00 04 \
             00 02 68 69 00 00 00 00 00 00 \
             08 00 05 63 6f 6c 6f 72 00 03 72 65 64 \
             01 00 10 68 61 73 5f 67 6c 6f 77 69 6e 67 5f 74 65 78 74 01 00 \
             0a 00 09 62 61 63 6b 5f 74 65 78 74 {BLANK_SIDE} \
             01 00 08 69 73 5f 77 61 78 65 64 01 00"
        ));
        assert_eq!(update_tag(&content), expected);
    }

    #[test]
    fn the_two_sides_keep_their_own_text() {
        let mut content = SignContent::BLANK;
        content.front.messages[0] = mc_bamboo_nbt::Tag::String("front".to_owned());
        content.back.messages[0] = mc_bamboo_nbt::Tag::String("back".to_owned());

        let bytes = update_tag(&content);
        // 先出现正面的那一行，背面在 `back_text` 后面。
        let front = find(&bytes, &[0x00, 0x05, b'f', b'r', b'o', b'n', b't']);
        let back = find(&bytes, &[0x00, 0x04, b'b', b'a', b'c', b'k']);
        let back_name = find(
            &bytes,
            &[
                0x00, 0x09, b'b', b'a', b'c', b'k', b'_', b't', b'e', b'x', b't',
            ],
        );
        assert!(front < back_name);
        assert!(back_name < back);
    }

    /// 第一次出现的位置。
    fn find(haystack: &[u8], needle: &[u8]) -> usize {
        haystack
            .windows(needle.len())
            .position(|part| part == needle)
            .expect("字节片段存在")
    }

    /// 一个包在假客户端那边的样子，和 `Client::take_frames` 拆出来的一样。
    fn frame<P: ClientboundPacket>(packet: &P) -> Frame {
        Frame {
            id: P::ID,
            body: body_of(encode_frames(packet)),
        }
    }

    /// 两名玩家都站在出生点，告示牌放在出生点旁边的空地上。
    fn two_players_at_a_sign() -> (
        Harness,
        crate::world::tests::Client,
        crate::world::tests::Client,
    ) {
        let mut server = Harness::new(8);
        let first = server.join_and_settle("Alice");
        let second = server.join_and_settle("Bob");
        first.take_frames();
        second.take_frames();
        (server, first, second)
    }

    const SIGN: BlockPos = BlockPos::new(3, -60, 8);

    #[test]
    fn written_text_reaches_everyone_as_block_entity_data() {
        let (mut server, writer, watcher) = two_players_at_a_sign();
        let editor = *writer.uuid.as_bytes();
        server.region().chunks.set_block(SIGN, blocks::OAK_SIGN);
        let mut content = SignContent::BLANK;
        content.editor = Some(editor);
        assert!(server.region().chunks.set_sign(SIGN, content));

        server.request(
            &writer,
            PlayRequest::SignUpdate {
                pos: SIGN,
                lines: [
                    "§aHello".to_owned(),
                    String::new(),
                    "§l§r".to_owned(),
                    String::new(),
                ],
                slot: SignTextSlot::Front,
            },
        );
        server.tick();

        // 离线模式没有聊天过滤，格式码去掉以后就是明文。
        let content = server.region().chunks.sign(SIGN).expect("告示牌");
        assert_eq!(content.front.messages[0], Tag::String("Hello".to_owned()));
        assert_eq!(content.front.messages[2], Tag::String(String::new()));
        assert_eq!(content.editor, None);

        // 方块本身没变也要重发，后面跟着 `getUpdateTag` 的内容。
        let expected = [
            frame(&BlockUpdate {
                pos: SIGN,
                state: blocks::OAK_SIGN as i32,
            }),
            frame(&BlockEntityData {
                pos: SIGN,
                kind: block_entity_type::SIGN,
                data: &update_tag(&content),
            }),
        ];
        for client in [&writer, &watcher] {
            assert_eq!(client.take_frames(), expected);
        }
    }

    #[test]
    fn only_the_registered_editor_can_write() {
        let (mut server, writer, stranger) = two_players_at_a_sign();
        server.region().chunks.set_block(SIGN, blocks::OAK_SIGN);

        // 编辑器登记的是另一名玩家。
        let mut content = SignContent::BLANK;
        content.editor = Some(*stranger.uuid.as_bytes());
        assert!(server.region().chunks.set_sign(SIGN, content.clone()));

        let lines = || std::array::from_fn(|_| "hi".to_owned());
        server.request(
            &writer,
            PlayRequest::SignUpdate {
                pos: SIGN,
                lines: lines(),
                slot: SignTextSlot::Back,
            },
        );
        server.tick();

        assert_eq!(server.region().chunks.sign(SIGN), Some(content));
        assert!(writer.take_frames().is_empty());
        assert!(stranger.take_frames().is_empty());

        // 上了蜡的告示牌连登记的编辑者也写不进去。
        let mut waxed = SignContent::BLANK;
        waxed.waxed = true;
        waxed.editor = Some(*writer.uuid.as_bytes());
        assert!(server.region().chunks.set_sign(SIGN, waxed.clone()));
        server.request(
            &writer,
            PlayRequest::SignUpdate {
                pos: SIGN,
                lines: lines(),
                slot: SignTextSlot::Front,
            },
        );
        server.tick();

        assert_eq!(server.region().chunks.sign(SIGN), Some(waxed));
        assert!(writer.take_frames().is_empty());
    }

    #[test]
    fn the_editor_is_cleared_when_its_player_leaves_the_range() {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        client.take_frames();

        server.region().chunks.set_block(SIGN, blocks::OAK_SIGN);
        let mut content = SignContent::BLANK;
        content.editor = Some(*client.uuid.as_bytes());
        assert!(server.region().chunks.set_sign(SIGN, content));

        // 出生点旁边够得着，编辑器留着。
        server.tick();
        assert!(
            server
                .region()
                .chunks
                .sign(SIGN)
                .expect("告示牌")
                .editor
                .is_some()
        );

        server.move_to(&client, 100.0, 100.0);
        server.tick();
        assert_eq!(
            server.region().chunks.sign(SIGN).expect("告示牌").editor,
            None
        );
    }

    #[test]
    fn placing_a_sign_opens_the_editor_and_registers_its_placer() {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        client.take_frames();

        let ground = BlockPos::new(11, -61, 8);
        let pos = ground.above();
        server.request(
            &client,
            PlayRequest::SetCreativeModeSlot {
                slot: 36,
                stack: ItemStack::new(items::OAK_SIGN, 1),
            },
        );
        server.request(
            &client,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: ground,
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 1,
            },
        );
        server.tick();

        let frames = client.take_frames();
        let expected = frame(&OpenSignEditor {
            pos,
            slot: SignTextSlot::Front,
        });
        assert_eq!(
            frames_with_id(&frames, clientbound::OPEN_SIGN_EDITOR),
            [&expected]
        );
        assert_eq!(server.region().chunks.block(pos), Some(blocks::OAK_SIGN));
        assert_eq!(
            server.region().chunks.sign(pos).expect("告示牌").editor,
            Some(*client.uuid.as_bytes())
        );

        // 编辑器登记的正是放置者，随后发来的文字写得进去。
        server.request(
            &client,
            PlayRequest::SignUpdate {
                pos,
                lines: [
                    "done".to_owned(),
                    String::new(),
                    String::new(),
                    String::new(),
                ],
                slot: SignTextSlot::Front,
            },
        );
        server.tick();
        assert_eq!(
            server
                .region()
                .chunks
                .sign(pos)
                .expect("告示牌")
                .front
                .messages[0],
            Tag::String("done".to_owned())
        );
    }

    /// 一行带样式和点击事件的文字，两面都放这一行，不管玩家看的是哪一面。
    ///
    /// One styled line with a click event, on both sides whichever the player faces.
    fn clickable(text: &str, command: &str) -> Tag {
        Tag::Compound(vec![
            ("text".to_owned(), Tag::String(text.to_owned())),
            ("color".to_owned(), Tag::String("gold".to_owned())),
            (
                "click_event".to_owned(),
                Tag::Compound(vec![
                    ("action".to_owned(), Tag::String("run_command".to_owned())),
                    ("command".to_owned(), Tag::String(command.to_owned())),
                ]),
            ),
        ])
    }

    fn clickable_sign(allow_op_features: bool, command: &str) -> SignContent {
        let mut content = SignContent::BLANK;
        content.allow_op_features = allow_op_features;
        content.front.messages[0] = clickable("Go", command);
        content.back.messages[0] = clickable("Go", command);
        content
    }

    fn right_click(server: &mut Harness, client: &crate::world::tests::Client, pos: BlockPos) {
        server.request(
            client,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos,
                face: Direction::Up,
                cursor: (0.5, 0.5, 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 1,
            },
        );
        server.tick();
    }

    /// 官方 `updateMessages`：新文字变成 `Component.literal`，样式（含点击事件）沿用原来那一行。
    ///
    /// Vanilla `updateMessages`: the new text becomes `Component.literal` with the old line's
    /// style, click event included.
    #[test]
    fn editing_keeps_the_style_and_click_event_of_each_line() {
        let (mut server, writer, _) = two_players_at_a_sign();
        server.region().chunks.set_block(SIGN, blocks::OAK_SIGN);
        let mut content = clickable_sign(false, "say hi");
        content.editor = Some(*writer.uuid.as_bytes());
        assert!(server.region().chunks.set_sign(SIGN, content));

        server.request(
            &writer,
            PlayRequest::SignUpdate {
                pos: SIGN,
                lines: [
                    "§cNew".to_owned(),
                    "two".to_owned(),
                    String::new(),
                    String::new(),
                ],
                slot: SignTextSlot::Front,
            },
        );
        server.tick();

        let content = server.region().chunks.sign(SIGN).expect("告示牌");
        assert_eq!(content.front.messages[0], clickable("New", "say hi"));
        assert_eq!(content.front.messages[1], Tag::String("two".to_owned()));
        assert!(content.front.filtered.is_none());
        // 背面没动。 / The back is untouched.
        assert_eq!(content.back.messages[0], clickable("Go", "say hi"));
    }

    /// `executeClickCommandsIfPresent`：`allow_op_features` 时以告示牌为来源、游戏管理员权限
    /// 跑 `run_command`，等级 0 的玩家也行，输出不回给玩家；编辑器不打开。
    ///
    /// `executeClickCommandsIfPresent`: with `allow_op_features` the `run_command` runs with the
    /// sign as the source at gamemaster level, even for a level 0 player, and the output does not
    /// reach the player; the editor does not open.
    #[test]
    fn a_click_event_runs_its_command_from_the_sign() {
        let (mut server, clicker, _) = two_players_at_a_sign();
        server.region().chunks.set_block(SIGN, blocks::OAK_SIGN);
        assert!(server.region().chunks.set_sign(
            SIGN,
            clickable_sign(true, "setblock ~ ~1 ~ minecraft:stone")
        ));

        right_click(&mut server, &clicker, SIGN);

        assert_eq!(
            server.region().chunks.block(SIGN.above()),
            Some(blocks::STONE)
        );
        let frames = clicker.take_frames();
        assert!(frames_with_id(&frames, clientbound::OPEN_SIGN_EDITOR).is_empty());
        assert!(frames_with_id(&frames, clientbound::SYSTEM_CHAT).is_empty());
        assert_eq!(
            server.region().chunks.sign(SIGN).expect("告示牌").editor,
            None
        );
    }

    /// 没有 `allow_op_features` 时命令不跑，玩家收到红字的 `sign.click_actions_disabled`，
    /// 编辑器同样不打开。
    ///
    /// Without `allow_op_features` the command does not run, the player gets the red
    /// `sign.click_actions_disabled`, and the editor still does not open.
    #[test]
    fn click_events_are_disabled_without_op_features() {
        let (mut server, clicker, _) = two_players_at_a_sign();
        server.region().chunks.set_block(SIGN, blocks::OAK_SIGN);
        assert!(server.region().chunks.set_sign(
            SIGN,
            clickable_sign(false, "setblock ~ ~1 ~ minecraft:stone")
        ));

        right_click(&mut server, &clicker, SIGN);

        assert_eq!(
            server.region().chunks.block(SIGN.above()),
            Some(blocks::AIR)
        );
        let frames = clicker.take_frames();
        assert!(frames_with_id(&frames, clientbound::OPEN_SIGN_EDITOR).is_empty());
        let chat = frames_with_id(&frames, clientbound::SYSTEM_CHAT);
        assert_eq!(chat.len(), 1);
        let body = &chat[0].body;
        assert!(find_opt(body, b"sign.click_actions_disabled"));
        assert!(find_opt(body, b"red"));
        // 最后一个字节是 `overlay`。 / The last byte is `overlay`.
        assert_eq!(body.last(), Some(&1));
    }

    fn find_opt(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|part| part == needle)
    }
}

/// `allow_op_features` 告示牌挂在世界上时被 `/data` 改写：行照 `resolveLines` 展开。
///
/// An `allow_op_features` sign rewritten by `/data` while in the world: lines resolve as
/// `resolveLines` does.
#[cfg(test)]
mod op_line_tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_nbt::Tag;

    use crate::command::test_support::Scene;

    fn plain(line: &Tag) -> String {
        let mut out = String::new();
        mc_bamboo_protocol::text::append_string(line, &mut out);
        out
    }

    fn lines(scene: &Scene, pos: BlockPos) -> [Tag; 4] {
        scene.region.chunks.sign(pos).unwrap().front.messages
    }

    const LINES: &str = r#"[{selector:"@a"},{score:{name:"Mochi",objective:"pts"}},{selector:"@s"},{score:{name:"@a",objective:"pts"}}]"#;

    #[test]
    fn op_signs_resolve_their_lines_when_rewritten_in_the_world() {
        let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
        scene.run("scoreboard objectives add pts dummy");
        scene.run("scoreboard players set Mochi pts 7");
        let op = BlockPos::new(0, -60, 0);
        let plain_sign = BlockPos::new(2, -60, 0);
        scene.run("setblock 0 -60 0 minecraft:oak_sign");
        scene.run("setblock 2 -60 0 minecraft:oak_sign");
        scene.run(&format!(
            "data merge block 0 -60 0 {{allow_op_features:1b,front_text:{{messages:{LINES}}}}}"
        ));
        scene.run(&format!(
            "data merge block 2 -60 0 {{front_text:{{messages:{LINES}}}}}"
        ));

        let resolved = lines(&scene, op);
        assert_eq!(plain(&resolved[0]), "Kitten, Mochi");
        assert_eq!(plain(&resolved[1]), "7");
        // 告示牌来源没有实体，`@s` 什么也选不到。
        // The sign source has no entity, so `@s` selects nothing.
        assert_eq!(plain(&resolved[2]), "");
        // `@a` 选中两名玩家，`score` 抛 `ERROR_NOT_SINGLE_ENTITY`，这一行留原文。
        // `@a` selects two players, `score` throws `ERROR_NOT_SINGLE_ENTITY`, the line stays.
        assert_eq!(resolved[3], lines(&scene, plain_sign)[3]);

        // 没有 `allow_op_features` 的告示牌不展开。
        // A sign without `allow_op_features` is not resolved.
        let untouched = lines(&scene, plain_sign);
        assert!(
            matches!(&untouched[0], Tag::Compound(entries) if entries.iter().any(|(key, _)| key == "selector"))
        );
        assert!(
            matches!(&untouched[1], Tag::Compound(entries) if entries.iter().any(|(key, _)| key == "score"))
        );
    }
}
