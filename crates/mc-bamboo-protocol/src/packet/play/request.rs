//! 客户端在 Play 状态发送的数据包。

use std::collections::BTreeMap;

use mc_bamboo_core::{
    BlockPos, Direction, Hand, Vec3,
    sign::{LINES, MAX_LINE_CHARS, SignTextSlot},
};
use mc_bamboo_data::{
    items::ITEMS,
    packets::play::serverbound,
    registries::{data_component_type, mob_effect},
};

use crate::{
    codec::{DecodeError, Reader},
    components::book::{MAX_PAGES, PAGE_EDIT_LENGTH, TITLE_MAX_LENGTH},
    item::ItemStack,
};

const MAX_CHAT_CHARS: usize = 256;
const MAX_COMMAND_CHARS: usize = 32767;
/// 补全请求里的命令长度上限。官方 `ServerboundCommandSuggestionPacket` 用 32500。
///
/// Command length limit in a suggestion request. Official `ServerboundCommandSuggestionPacket` uses 32500.
const MAX_SUGGESTION_CHARS: usize = 32500;
const MAX_LANGUAGE_CHARS: usize = 16;
/// `ServerboundContainerClickPacket` 的 `changedSlots` 最多有多少项。
const MAX_CHANGED_SLOTS: usize = 128;
/// `HashedPatchMap` 里增加项和移除项各自的上限。
const MAX_HASHED_COMPONENTS: usize = 256;
/// 聊天签名的长度，线上没有长度前缀。
const SIGNATURE_BYTES: usize = 256;
/// `LastSeenMessages.Update` 里 20 位定长位集占的字节数。
const LAST_SEEN_ACKNOWLEDGED_BYTES: usize = 3;
/// 签名命令里最多带几个参数签名。官方 `ArgumentSignatures` 用 8。
///
/// Maximum argument signatures on a signed command. Official `ArgumentSignatures` uses 8.
const MAX_SIGNED_ARGUMENTS: usize = 8;
/// `FriendlyByteBuf.readUtf` 的默认上限。
///
/// The default limit of `FriendlyByteBuf.readUtf`.
const MAX_UTF: usize = 32_767;
/// `set_game_rule` 一次最多带几条。官方没有上限。
///
/// How many entries one `set_game_rule` may carry. Vanilla has no limit.
const MAX_GAME_RULE_ENTRIES: usize = 1024;
const COMMAND_BLOCK_TRACK_OUTPUT: u8 = 1;
const COMMAND_BLOCK_CONDITIONAL: u8 = 2;
const COMMAND_BLOCK_AUTOMATIC: u8 = 4;

/// 移动包 `flags` 里表示站在地上的位。
const MOVE_FLAG_ON_GROUND: u8 = 0x01;
/// 移动包 `flags` 里表示这一下在水平方向撞到了东西。
///
/// The move-packet bit that says this move collided horizontally.
const MOVE_FLAG_HORIZONTAL_COLLISION: u8 = 0x02;

/// [`PlayRequest::PlayerInput`] 的 `flags` 里表示按住潜行键的位。
pub const INPUT_FLAG_SHIFT: u8 = 0x20;
/// [`PlayRequest::PlayerAbilities`] 的 `flags` 里表示正在飞行的位。
pub const ABILITY_FLAG_FLYING: u8 = 0x02;
/// [`ClientInformation::model_customisation`] 里表示帽子的位。
pub const MODEL_PART_HAT: u8 = 0x40;

/// 客户端在 Play 状态发送的数据包。
///
/// 这里只解码服务端关心的包，其他的都归入 [`Other`](Self::Other)。
/// 不解码的包内容是什么都不算错误，调用方直接丢弃。
#[derive(Debug, Clone, PartialEq)]
pub enum PlayRequest {
    /// 整体替换调试订阅。 / Replace all debug subscriptions.
    DebugSubscriptionRequest(super::DebugSubscriptions),
    /// 转发给岛的自定义通道和原始字节。 / A custom channel and raw bytes forwarded to an island.
    CustomPayload {
        channel: String,
        data: Vec<u8>,
    },
    /// 对 [`KeepAlive`](super::KeepAlive) 的回应。
    KeepAlive(i64),
    /// 要求用 [`PongResponse`](super::PongResponse) 原样返回这个时间。
    PingRequest(i64),
    /// 客户端确认了 [`PlayerPosition`](super::PlayerPosition) 这次传送，
    /// 后面是它应用传送之后的位置和朝向。
    AcceptTeleportation {
        id: i32,
        x: f64,
        y: f64,
        z: f64,
        yaw: f32,
        pitch: f32,
    },
    /// 四种移动包合并而成，线上没有的部分是 `None`。
    MovePlayer {
        position: Option<Vec3>,
        /// `(yaw, pitch)`。
        rotation: Option<(f32, f32)>,
        on_ground: bool,
        /// `ServerboundMovePlayerPacket.horizontalCollision`，`flags` 的第 1 位。
        ///
        /// `ServerboundMovePlayerPacket.horizontalCollision`, bit 1 of `flags`.
        horizontal_collision: bool,
    },
    /// 收到了一批区块，并告诉服务端之后每 tick 发几个。
    ChunkBatchReceived {
        desired_chunks_per_tick: f32,
    },
    /// 玩家控制的载具的位置。官方 `ServerboundMoveVehiclePacket`：骑手在车上时位置由客户端
    /// 决定，服务端只做校验。
    ///
    /// The position of the vehicle a player controls. Vanilla
    /// `ServerboundMoveVehiclePacket`: while riding, the client decides the
    /// vehicle's position and the server only validates it.
    MoveVehicle {
        position: Vec3,
        yaw: f32,
        pitch: f32,
        on_ground: bool,
    },
    /// 玩家划船的左右桨状态，官方 `ServerboundPaddleBoatPacket`。
    ///
    /// The player's left/right paddle state, vanilla `ServerboundPaddleBoatPacket`.
    PaddleBoat {
        left: bool,
        right: bool,
    },
    /// 聊天消息。签名、时间戳、盐和已读窗口都留着，校验在世界线程上做。
    ///
    /// A chat message. The signature, timestamp, salt, and seen-window stay attached;
    /// the world thread checks them.
    Chat {
        message: String,
        signature: Option<Box<crate::packet::play::MessageSignatureBytes>>,
        time_millis: i64,
        salt: i64,
        last_seen: crate::packet::play::LastSeenUpdate,
    },
    /// 没有开头 `/` 的命令。`signed` 只有 `chat_command_signed` 才有。
    ///
    /// A command without the leading `/`. `signed` is set only for `chat_command_signed`.
    ChatCommand {
        command: String,
        signed: Option<crate::packet::play::SignedCommand>,
    },
    /// 客户端把已读窗口往前推。官方 `ServerboundChatAckPacket`。
    ///
    /// The client advances its seen window. Official `ServerboundChatAckPacket`.
    ChatAck {
        offset: i32,
    },
    /// 玩家上报聊天公钥。官方 `ServerboundChatSessionUpdatePacket`。
    ///
    /// The player reports a chat public key. Official `ServerboundChatSessionUpdatePacket`.
    ChatSession(crate::packet::play::RemoteChatSession),
    /// 打开或关闭进度界面，官方 `ServerboundSeenAdvancementsPacket`。
    SeenAdvancements(super::SeenAdvancements),
    /// 客户端请求命令补全。`command` 是输入框里的整段文字，可能以 `/` 开头。
    ///
    /// The client asks for suggestions. `command` is the whole input and may start with `/`.
    CommandSuggestion {
        id: i32,
        command: String,
    },
    ClientInformation(ClientInformation),
    ClientCommand {
        action: ClientCommandKind,
    },
    /// 按键状态。潜行看 [`INPUT_FLAG_SHIFT`]。
    PlayerInput {
        flags: u8,
    },
    PlayerCommand {
        action: PlayerCommandKind,
        /// `START_RIDING_JUMP` 的跳跃蓄力刻度，其余动作为 0。
        ///
        /// The jump charge scale of `START_RIDING_JUMP`, 0 for the other actions.
        data: i32,
    },
    /// 飞行状态变了。看 [`ABILITY_FLAG_FLYING`]。
    PlayerAbilities {
        flags: u8,
    },
    /// 左键挥空（没打到实体）。
    Punch,
    /// 左键打实体，官方 `ServerboundAttackPacket`：只有一个实体 ID。
    ///
    /// Left-clicking an entity, vanilla `ServerboundAttackPacket`: just an id.
    Attack {
        entity_id: i32,
    },
    /// 右键点击实体。官方 `ServerboundInteractPacket`：`usingSecondaryAction` 是潜行，
    /// `location` 是点在实体身上的相对位置。
    ///
    /// Right-clicking an entity, vanilla `ServerboundInteractPacket`.
    /// `using_secondary_action` is the shift key; `location` is the relative hit point.
    Interact {
        entity_id: i32,
        hand: Hand,
        location: Vec3,
        using_secondary_action: bool,
    },
    /// 选中了快捷栏的另一格。官方接受范围外的值，只是不生效，所以这里也不算解码错误。
    SetCarriedItem {
        slot: i16,
    },
    /// 创造模式物品栏改了一个槽。`slot` 是 `InventoryMenu` 的编号，负数表示丢弃。
    /// `stack.item` 一定是已注册的物品，组件的内容没有校验，见 [`ItemStack`]。
    SetCreativeModeSlot {
        slot: i16,
        stack: ItemStack,
    },
    PlayerAction {
        action: PlayerActionKind,
        pos: BlockPos,
        face: Direction,
        sequence: i32,
    },
    /// 右键点击方块。`cursor` 是点击点减去 `pos`。
    UseItemOn {
        hand: Hand,
        pos: BlockPos,
        face: Direction,
        cursor: (f32, f32, f32),
        inside: bool,
        world_border_hit: bool,
        sequence: i32,
    },
    UseItem {
        hand: Hand,
        sequence: i32,
        yaw: f32,
        pitch: f32,
    },
    /// 中键选取方块。
    PickItemFromBlock {
        pos: BlockPos,
        include_data: bool,
    },
    /// 在菜单里点击。`changed_slots` 是客户端预测出来变了的槽，值只有物品的哈希。
    ContainerClick {
        container_id: i32,
        state_id: i32,
        slot: i16,
        button: i8,
        input: ContainerInput,
        changed_slots: BTreeMap<i16, HashedStack>,
        carried: HashedStack,
    },
    /// 客户端关掉了菜单。
    ContainerClose {
        container_id: i32,
    },
    /// 铁砧的名字输入框。`ServerboundRenameItemPacket` 只有一个 `readUtf()`。
    ///
    /// The anvil's name field. `ServerboundRenameItemPacket` contains one `readUtf()`.
    RenameItem {
        name: String,
    },
    /// 菜单按钮。切石机用它选结果，讲台用它翻页。`button_id` 是 varint，讲台从 100 起是跳到的页码加 100。
    ///
    /// A menu button. The stonecutter selects a result; the lectern turns pages.
    /// `button_id` is a varint, and lectern values from 100 jump to `button_id - 100`.
    ContainerButtonClick {
        container_id: i32,
        button_id: i32,
    },
    /// 合成器菜单切换禁用槽。`new_state` 为真表示启用这一格。
    ///
    /// A crafter menu toggles a disabled slot. `new_state` true means the slot is enabled.
    ContainerSlotStateChanged {
        container_id: i32,
        slot_id: i32,
        new_state: bool,
    },
    /// 告示牌编辑器提交的文字，每一行最多 [`MAX_LINE_CHARS`] 个字符。
    SignUpdate {
        pos: BlockPos,
        lines: [String; LINES],
        slot: SignTextSlot,
    },
    /// 书与笔保存页面，或者带标题时署名。
    ///
    /// `slot` 是官方 `Inventory` 的下标，不是菜单槽：快捷栏 0 到 8，副手 40。
    /// 页数、每页长度和标题长度是 `ServerboundEditBookPacket` 的解码上限。
    EditBook {
        slot: i32,
        pages: Vec<String>,
        /// 有标题就是署名，没有就是只保存页面。
        title: Option<String>,
    },
    /// 选项界面的难度按钮：官方 `ServerboundChangeDifficultyPacket`。难度是 `Difficulty` 的
    /// id（VarInt，越界照 `ByIdMap.continuous` 的 `WRAP` 取正模）。
    ///
    /// The options screen's difficulty button: vanilla `ServerboundChangeDifficultyPacket`. The
    /// difficulty is the `Difficulty` id (a VarInt; out-of-range ids wrap with a positive
    /// modulo like `ByIdMap.continuous` with `WRAP`).
    ChangeDifficulty {
        difficulty: u8,
    },
    /// 选项界面的锁定难度按钮：官方 `ServerboundLockDifficultyPacket`。
    ///
    /// The options screen's lock difficulty button: vanilla `ServerboundLockDifficultyPacket`.
    LockDifficulty {
        locked: bool,
    },
    /// F3+N / F3+F4。模式是 `GameType` 的序号。
    ///
    /// F3+N / F3+F4. The mode is the `GameType` ordinal.
    ChangeGameMode {
        mode: super::GameMode,
    },
    /// 游戏规则界面提交的值。键是 `minecraft:` 标识符，值是序列化文本。
    ///
    /// Values submitted by the game-rules screen. The key is a `minecraft:` identifier
    /// and the value is serialized text.
    SetGameRule {
        entries: Vec<(String, String)>,
    },
    /// 命令方块界面的保存。
    ///
    /// A save from the command-block screen.
    SetCommandBlock {
        pos: BlockPos,
        command: String,
        mode: CommandBlockMode,
        track_output: bool,
        conditional: bool,
        automatic: bool,
    },
    /// `ServerboundSetStructureBlockPacket`：结构方块界面的保存和四个按钮。
    ///
    /// `ServerboundSetStructureBlockPacket`: the structure block screen's save and its four
    /// buttons.
    SetStructureBlock(Box<StructureBlockUpdate>),
    /// `ServerboundSetJigsawBlockPacket`：拼图方块界面的保存。
    ///
    /// `ServerboundSetJigsawBlockPacket`: a save from the jigsaw block screen.
    SetJigsawBlock(Box<JigsawBlockUpdate>),
    /// `ServerboundJigsawGeneratePacket`：拼图方块界面的「生成」。
    ///
    /// `ServerboundJigsawGeneratePacket`: the jigsaw block screen's "Generate".
    JigsawGenerate {
        pos: BlockPos,
        levels: i32,
        keep_jigsaws: bool,
    },
    /// `ServerboundSetTestBlockPacket`：测试方块界面的保存。
    ///
    /// `ServerboundSetTestBlockPacket`: a save from the test block screen.
    SetTestBlock {
        pos: BlockPos,
        mode: TestBlockMode,
        message: String,
    },
    /// `ServerboundTestInstanceBlockActionPacket`：测试实例方块界面的按钮。
    ///
    /// `ServerboundTestInstanceBlockActionPacket`: a button of the test instance block screen.
    TestInstanceBlockAction(Box<TestInstanceBlockAction>),
    /// 命令方块矿车界面的保存。 / A save from the command minecart screen.
    SetCommandMinecart {
        entity_id: i32,
        command: String,
        track_output: bool,
    },
    /// `ServerboundSelectTradePacket`：选中交易界面里的第几条。
    SelectTrade {
        slot: i32,
    },
    /// `ServerboundSelectBundleItemPacket`：客户端选中了收纳袋提示里的第几件。
    ///
    /// `selected_item_index` 为 -1 或 >= 0；别的值官方解码时抛异常断开连接。
    SelectBundleItem {
        slot_id: i32,
        selected_item_index: i32,
    },
    /// `ServerboundSetBeaconPacket`：信标界面确认选择主/副效果。
    ///
    /// `ServerboundSetBeaconPacket`: confirm primary and secondary effects in a beacon screen.
    SetBeacon {
        primary: Option<i32>,
        secondary: Option<i32>,
    },
    /// `ServerboundPlaceRecipePacket`：配方书里点了一个配方。`recipe` 是显示 ID，
    /// `use_max_items` 是按住 Shift（能摆几份摆几份）。
    ///
    /// `ServerboundPlaceRecipePacket`: a recipe was clicked in the recipe book. `recipe` is
    /// the display id; `use_max_items` is Shift (place as many sets as possible).
    PlaceRecipe {
        container_id: i32,
        recipe: i32,
        use_max_items: bool,
    },
    /// `ServerboundRecipeBookChangeSettingsPacket`：某种配方书打开 / 关上、过滤开关。
    ///
    /// `ServerboundRecipeBookChangeSettingsPacket`: a book type opened or closed and its
    /// filter toggled.
    RecipeBookChangeSettings {
        book: super::RecipeBookType,
        open: bool,
        filtering: bool,
    },
    /// `ServerboundRecipeBookSeenRecipePacket`：玩家看过了这个新配方（取消高亮）。
    ///
    /// `ServerboundRecipeBookSeenRecipePacket`: the player saw this new recipe (drop its
    /// highlight).
    RecipeBookSeenRecipe {
        recipe: i32,
    },
    /// `ServerboundSpectatorActionPacket`：旁观者要附身的实体。官方 `OPTIONAL_VAR_INT`：
    /// VarInt 0 是没有，其余减一是实体 ID。
    ///
    /// `ServerboundSpectatorActionPacket`: the entity a spectator wants to possess. Vanilla
    /// `OPTIONAL_VAR_INT`: VarInt 0 is none, anything else minus one is the entity id.
    SpectatorAction {
        entity_id: Option<i32>,
    },
    /// `ServerboundTeleportToEntityPacket`：旁观者在菜单里选了一个实体（按 UUID）传送过去。
    ///
    /// `ServerboundTeleportToEntityPacket`: a spectator picked an entity (by UUID) in the
    /// menu to teleport to.
    TeleportToEntity {
        uuid: uuid::Uuid,
    },
    /// `ServerboundPickItemFromEntityPacket`：中键点实体。
    ///
    /// `ServerboundPickItemFromEntityPacket`: middle-click on an entity.
    PickItemFromEntity {
        entity_id: i32,
        include_data: bool,
    },
    /// `ServerboundBlockEntityTagQueryPacket`：F3+I 查方块实体的 NBT。
    ///
    /// `ServerboundBlockEntityTagQueryPacket`: F3+I asks for a block entity's NBT.
    BlockEntityTagQuery {
        transaction_id: i32,
        pos: BlockPos,
    },
    /// `ServerboundEntityTagQueryPacket`：F3+I 查实体的 NBT。
    ///
    /// `ServerboundEntityTagQueryPacket`: F3+I asks for an entity's NBT.
    EntityTagQuery {
        transaction_id: i32,
        entity_id: i32,
    },
    /// `ServerboundResourcePackPacket`（游戏阶段）：客户端对资源包推送的回应。
    ///
    /// `ServerboundResourcePackPacket` (play): the client's answer to a resource pack push.
    ResourcePack {
        id: uuid::Uuid,
        action: crate::packet::configuration::ResourcePackAction,
    },
    /// 只保留 ID 的包。 / Packet retained by ID only.
    Other(i32),
    /// 对话框发来的自定义点击动作。 Custom dialog click action.
    CustomClickAction(crate::packet::dialog::CustomClickAction),
}

impl PlayRequest {
    /// 没有签名的聊天。测试和离线客户端用。
    ///
    /// Unsigned chat. Used by tests and offline clients.
    pub fn unsigned_chat(message: impl Into<String>) -> Self {
        Self::Chat {
            message: message.into(),
            signature: None,
            time_millis: 0,
            salt: 0,
            last_seen: super::LastSeenUpdate::EMPTY,
        }
    }

    /// 没有签名的命令。
    ///
    /// An unsigned command.
    pub fn unsigned_command(command: impl Into<String>) -> Self {
        Self::ChatCommand {
            command: command.into(),
            signed: None,
        }
    }

    /// 解码一帧的负载，负载以数据包 ID 开头。
    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        Self::decode_with_channels(payload, |_, _| true)
    }

    /// 只为有订阅的通道保留帧内容。 / Retain frame data only for subscribed channels.
    pub fn decode_with_channels(
        payload: &[u8],
        subscribed: impl FnOnce(&str, &str) -> bool,
    ) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(payload);
        let request = match reader.varint()? {
            serverbound::DEBUG_SUBSCRIPTION_REQUEST => {
                Self::DebugSubscriptionRequest(super::DebugSubscriptions::read(&mut reader)?)
            }
            serverbound::CUSTOM_PAYLOAD => {
                return match super::IncomingPayload::read(reader)? {
                    Some(p) if subscribed(p.namespace, p.path) => Ok(Self::CustomPayload {
                        channel: format!("{}:{}", p.namespace, p.path),
                        data: p.data.to_vec(),
                    }),
                    _ => Ok(Self::Other(serverbound::CUSTOM_PAYLOAD)),
                };
            }
            serverbound::KEEP_ALIVE => Self::KeepAlive(reader.i64()?),
            serverbound::PING_REQUEST => Self::PingRequest(reader.i64()?),
            serverbound::ACCEPT_TELEPORTATION => Self::AcceptTeleportation {
                id: reader.varint()?,
                x: reader.f64()?,
                y: reader.f64()?,
                z: reader.f64()?,
                yaw: reader.f32()?,
                pitch: reader.f32()?,
            },
            serverbound::MOVE_PLAYER_POS => {
                let position = read_position(&mut reader)?;
                Self::move_player(Some(position), None, reader.u8()?)
            }
            serverbound::MOVE_PLAYER_POS_ROT => {
                let position = read_position(&mut reader)?;
                let rotation = read_rotation(&mut reader)?;
                Self::move_player(Some(position), Some(rotation), reader.u8()?)
            }
            serverbound::MOVE_PLAYER_ROT => {
                let rotation = read_rotation(&mut reader)?;
                Self::move_player(None, Some(rotation), reader.u8()?)
            }
            serverbound::MOVE_PLAYER_STATUS_ONLY => Self::move_player(None, None, reader.u8()?),
            serverbound::CHUNK_BATCH_RECEIVED => Self::ChunkBatchReceived {
                desired_chunks_per_tick: reader.f32()?,
            },
            // 载具移动包永远带完整的位置、朝向和着地位，和 `move_player_pos_rot` 的字段相同。
            //
            // A vehicle move always carries the full position, rotation and on-ground flag,
            // the same fields as `move_player_pos_rot`.
            serverbound::MOVE_VEHICLE => Self::MoveVehicle {
                position: read_position(&mut reader)?,
                yaw: reader.f32()?,
                pitch: reader.f32()?,
                on_ground: reader.bool()?,
            },
            serverbound::PADDLE_BOAT => Self::PaddleBoat {
                left: reader.bool()?,
                right: reader.bool()?,
            },
            serverbound::CHAT => read_chat(&mut reader)?,
            serverbound::CHAT_COMMAND => Self::ChatCommand {
                command: reader.string(MAX_COMMAND_CHARS)?.to_owned(),
                signed: None,
            },
            serverbound::CHAT_COMMAND_SIGNED => read_signed_command(&mut reader)?,
            serverbound::CHAT_ACK => Self::ChatAck {
                offset: reader.varint()?,
            },
            serverbound::CHAT_SESSION_UPDATE => read_chat_session(&mut reader)?,
            serverbound::COMMAND_SUGGESTION => Self::CommandSuggestion {
                id: reader.varint()?,
                command: reader.string(MAX_SUGGESTION_CHARS)?.to_owned(),
            },
            serverbound::CLIENT_INFORMATION => {
                Self::ClientInformation(ClientInformation::read(&mut reader)?)
            }
            serverbound::CLIENT_COMMAND => Self::ClientCommand {
                action: by_ordinal(&ClientCommandKind::ALL, reader.varint()?)?,
            },
            serverbound::PLAYER_INPUT => Self::PlayerInput {
                flags: reader.u8()?,
            },
            serverbound::PLAYER_COMMAND => read_player_command(&mut reader)?,
            serverbound::PLAYER_ABILITIES => Self::PlayerAbilities {
                flags: reader.u8()?,
            },
            serverbound::PUNCH => Self::Punch,
            serverbound::ATTACK => Self::Attack {
                entity_id: reader.varint()?,
            },
            serverbound::INTERACT => Self::Interact {
                entity_id: reader.varint()?,
                hand: Hand::from_id(reader.varint()?),
                location: reader.lp_vec3()?,
                using_secondary_action: reader.bool()?,
            },
            serverbound::SET_CARRIED_ITEM => Self::SetCarriedItem {
                slot: reader.i16()?,
            },
            serverbound::SET_CREATIVE_MODE_SLOT => return read_creative_mode_slot(reader),
            serverbound::PLAYER_ACTION => Self::PlayerAction {
                action: by_ordinal(&PlayerActionKind::ALL, reader.varint()?)?,
                pos: reader.block_pos()?,
                face: Direction::from_id(i32::from(reader.u8()?)),
                sequence: reader.varint()?,
            },
            serverbound::USE_ITEM_ON => Self::UseItemOn {
                hand: Hand::from_id(reader.varint()?),
                pos: reader.block_pos()?,
                face: Direction::from_id(reader.varint()?),
                cursor: (reader.f32()?, reader.f32()?, reader.f32()?),
                inside: reader.bool()?,
                world_border_hit: reader.bool()?,
                sequence: reader.varint()?,
            },
            serverbound::USE_ITEM => Self::UseItem {
                hand: Hand::from_id(reader.varint()?),
                sequence: reader.varint()?,
                yaw: reader.f32()?,
                pitch: reader.f32()?,
            },
            serverbound::PICK_ITEM_FROM_BLOCK => Self::PickItemFromBlock {
                pos: reader.block_pos()?,
                include_data: reader.bool()?,
            },
            serverbound::CONTAINER_CLICK => read_container_click(&mut reader)?,
            serverbound::SELECT_TRADE => Self::SelectTrade {
                slot: reader.varint()?,
            },
            serverbound::BUNDLE_ITEM_SELECTED => {
                let slot_id = reader.varint()?;
                let selected_item_index = reader.varint()?;
                // 官方的私有解码构造方法：`selectedItemIndex < -1` 是非法包。
                if selected_item_index < -1 {
                    return Err(DecodeError::InvalidEnum(selected_item_index));
                }
                Self::SelectBundleItem {
                    slot_id,
                    selected_item_index,
                }
            }
            serverbound::SET_BEACON => read_set_beacon(&mut reader)?,
            serverbound::CONTAINER_CLOSE => Self::ContainerClose {
                container_id: reader.varint()?,
            },
            serverbound::RENAME_ITEM => Self::RenameItem {
                name: reader.string(MAX_UTF)?.to_owned(),
            },
            serverbound::CONTAINER_BUTTON_CLICK => Self::ContainerButtonClick {
                container_id: reader.varint()?,
                button_id: reader.varint()?,
            },
            serverbound::CONTAINER_SLOT_STATE_CHANGED => Self::ContainerSlotStateChanged {
                slot_id: reader.varint()?,
                container_id: reader.varint()?,
                new_state: reader.bool()?,
            },
            serverbound::SIGN_UPDATE => read_sign_update(&mut reader)?,
            serverbound::EDIT_BOOK => read_edit_book(&mut reader)?,
            serverbound::CHANGE_DIFFICULTY => Self::ChangeDifficulty {
                // `rem_euclid(4)` 落在 0..4，转 `u8` 不会截断。
                // `rem_euclid(4)` lies in 0..4, so the `u8` cast cannot truncate.
                difficulty: reader.varint()?.rem_euclid(4) as u8,
            },
            serverbound::LOCK_DIFFICULTY => Self::LockDifficulty {
                locked: reader.bool()?,
            },
            serverbound::CHANGE_GAME_MODE => Self::ChangeGameMode {
                mode: game_mode(reader.varint()?)?,
            },
            serverbound::SET_GAME_RULE => Self::SetGameRule {
                entries: read_game_rules(&mut reader)?,
            },
            serverbound::SET_COMMAND_BLOCK => read_command_block(&mut reader)?,
            serverbound::SET_STRUCTURE_BLOCK => read_structure_block(&mut reader)?,
            serverbound::SET_JIGSAW_BLOCK => read_jigsaw_block(&mut reader)?,
            serverbound::JIGSAW_GENERATE => Self::JigsawGenerate {
                pos: reader.block_pos()?,
                levels: reader.varint()?,
                keep_jigsaws: reader.bool()?,
            },
            serverbound::SET_TEST_BLOCK => Self::SetTestBlock {
                pos: reader.block_pos()?,
                mode: TestBlockMode::by_id(reader.varint()?),
                message: reader.string(MAX_UTF)?.to_owned(),
            },
            serverbound::TEST_INSTANCE_BLOCK_ACTION => {
                Self::TestInstanceBlockAction(Box::new(read_test_instance_action(&mut reader)?))
            }
            serverbound::SET_COMMAND_MINECART => Self::SetCommandMinecart {
                entity_id: reader.varint()?,
                command: reader.string(MAX_UTF)?.to_owned(),
                track_output: reader.bool()?,
            },
            serverbound::PLACE_RECIPE => Self::PlaceRecipe {
                container_id: reader.varint()?,
                recipe: reader.varint()?,
                use_max_items: reader.bool()?,
            },
            serverbound::RECIPE_BOOK_CHANGE_SETTINGS => {
                let (book, open, filtering) = super::recipe::read_change_settings(&mut reader)?;
                Self::RecipeBookChangeSettings {
                    book,
                    open,
                    filtering,
                }
            }
            serverbound::RECIPE_BOOK_SEEN_RECIPE => Self::RecipeBookSeenRecipe {
                recipe: reader.varint()?,
            },
            serverbound::RESOURCE_PACK => Self::ResourcePack {
                id: reader.uuid()?,
                action: crate::packet::configuration::ResourcePackAction::read(&mut reader)?,
            },
            serverbound::SPECTATOR_ACTION => {
                let raw = reader.varint()?;
                // `OptionalInt.of(value - 1)`：Java 的 int 减法回绕。
                // `OptionalInt.of(value - 1)`: Java int subtraction wraps.
                Self::SpectatorAction {
                    entity_id: (raw != 0).then(|| raw.wrapping_sub(1)),
                }
            }
            serverbound::TELEPORT_TO_ENTITY => Self::TeleportToEntity {
                uuid: reader.uuid()?,
            },
            serverbound::PICK_ITEM_FROM_ENTITY => Self::PickItemFromEntity {
                entity_id: reader.varint()?,
                include_data: reader.bool()?,
            },
            serverbound::BLOCK_ENTITY_TAG_QUERY => Self::BlockEntityTagQuery {
                transaction_id: reader.varint()?,
                pos: reader.block_pos()?,
            },
            serverbound::ENTITY_TAG_QUERY => Self::EntityTagQuery {
                transaction_id: reader.varint()?,
                entity_id: reader.varint()?,
            },
            serverbound::SEEN_ADVANCEMENTS => {
                return super::advancement::decode_seen_advancements(
                    &mut reader,
                    serverbound::SEEN_ADVANCEMENTS,
                );
            }
            serverbound::CUSTOM_CLICK_ACTION => Self::CustomClickAction(
                crate::packet::dialog::CustomClickAction::read(&mut reader)?,
            ),
            serverbound::COOKIE_RESPONSE => {
                crate::packet::read_cookie_response(&mut reader)?;
                Self::Other(serverbound::COOKIE_RESPONSE)
            }
            serverbound::CONFIGURATION_ACKNOWLEDGED => {
                Self::Other(serverbound::CONFIGURATION_ACKNOWLEDGED)
            }
            other => return Ok(Self::Other(other)),
        };
        reader.finish()?;
        Ok(request)
    }

    fn move_player(position: Option<Vec3>, rotation: Option<(f32, f32)>, flags: u8) -> Self {
        Self::MovePlayer {
            position,
            rotation,
            on_ground: flags & MOVE_FLAG_ON_GROUND != 0,
            horizontal_collision: flags & MOVE_FLAG_HORIZONTAL_COLLISION != 0,
        }
    }
}

fn read_position(reader: &mut Reader<'_>) -> Result<Vec3, DecodeError> {
    Ok(Vec3::new(reader.f64()?, reader.f64()?, reader.f64()?))
}

/// 线上总是 yaw 在前。
fn read_rotation(reader: &mut Reader<'_>) -> Result<(f32, f32), DecodeError> {
    Ok((reader.f32()?, reader.f32()?))
}

fn read_chat(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let message = reader.string(MAX_CHAT_CHARS)?.to_owned();
    let time_millis = reader.i64()?;
    let salt = reader.i64()?;
    let signature = if reader.bool()? {
        Some(Box::new(read_signature(reader)?))
    } else {
        None
    };
    let last_seen = read_last_seen(reader)?;
    Ok(PlayRequest::Chat {
        message,
        signature,
        time_millis,
        salt,
        last_seen,
    })
}

/// 解码带签名的命令。参数签名和已读窗口留给世界线程。
///
/// Decodes a signed command. Argument signatures and the seen window are left for the world thread.
fn read_signed_command(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let command = reader.string(MAX_COMMAND_CHARS)?.to_owned();
    let time_millis = reader.i64()?;
    let salt = reader.i64()?;
    let count = reader.count(MAX_SIGNED_ARGUMENTS)?;
    let mut arguments = Vec::with_capacity(count);
    for _ in 0..count {
        arguments.push(crate::packet::play::ArgumentSignature {
            name: reader.string(MAX_LANGUAGE_CHARS)?.to_owned(),
            signature: read_signature(reader)?,
        });
    }
    let last_seen = read_last_seen(reader)?;
    Ok(PlayRequest::ChatCommand {
        command,
        signed: Some(crate::packet::play::SignedCommand {
            time_millis,
            salt,
            arguments,
            last_seen,
        }),
    })
}

fn read_chat_session(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    Ok(PlayRequest::ChatSession(
        crate::packet::play::RemoteChatSession {
            session_id: reader.uuid()?,
            expires_at_millis: reader.i64()?,
            public_key: reader
                .byte_array(crate::packet::play::MAX_PUBLIC_KEY_BYTES)?
                .to_vec(),
            key_signature: reader
                .byte_array(crate::packet::play::MAX_KEY_SIGNATURE_BYTES)?
                .to_vec(),
        },
    ))
}

fn read_signature(
    reader: &mut Reader<'_>,
) -> Result<crate::packet::play::MessageSignatureBytes, DecodeError> {
    let mut signature = [0; SIGNATURE_BYTES];
    signature.copy_from_slice(reader.bytes(SIGNATURE_BYTES)?);
    Ok(signature)
}

fn read_last_seen(
    reader: &mut Reader<'_>,
) -> Result<crate::packet::play::LastSeenUpdate, DecodeError> {
    let offset = reader.varint()?;
    let mut acknowledged = [0; LAST_SEEN_ACKNOWLEDGED_BYTES];
    acknowledged.copy_from_slice(reader.bytes(LAST_SEEN_ACKNOWLEDGED_BYTES)?);
    let checksum = reader.i8()?;
    Ok(crate::packet::play::LastSeenUpdate {
        offset,
        acknowledged,
        checksum,
    })
}

/// 解码 `sign_update`：方块坐标、四行文字、哪一面。官方按这个顺序写。
fn read_set_beacon(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let primary = read_optional_mob_effect(reader)?;
    let secondary = read_optional_mob_effect(reader)?;
    Ok(PlayRequest::SetBeacon { primary, secondary })
}

/// 官方 `ByteBufCodecs.optional(MobEffect.STREAM_CODEC)`：布尔位后跟 `mob_effect` 注册表 ID。
///
/// Official `ByteBufCodecs.optional(MobEffect.STREAM_CODEC)`: presence boolean followed by a
/// `mob_effect` registry VarInt id.
fn read_optional_mob_effect(reader: &mut Reader<'_>) -> Result<Option<i32>, DecodeError> {
    if !reader.bool()? {
        return Ok(None);
    }
    let id = reader.varint()?;
    if id < 0 || id as u32 >= mob_effect::TOTAL {
        return Err(DecodeError::InvalidEnum(id));
    }
    Ok(Some(id))
}

fn read_sign_update(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let pos = reader.block_pos()?;
    let mut lines: [String; LINES] = std::array::from_fn(|_| String::new());
    for line in &mut lines {
        *line = reader.string(MAX_LINE_CHARS)?.to_owned();
    }
    let slot = SignTextSlot::from_id(reader.varint()?);
    Ok(PlayRequest::SignUpdate { pos, lines, slot })
}

/// 解码 `edit_book`：槽位、页面、可选的标题。官方 `ServerboundEditBookPacket.STREAM_CODEC`。
fn read_edit_book(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let slot = reader.varint()?;
    let page_count = reader.count(MAX_PAGES)?;
    let mut pages = Vec::with_capacity(page_count);
    for _ in 0..page_count {
        pages.push(reader.string(PAGE_EDIT_LENGTH)?.to_owned());
    }
    let title = if reader.bool()? {
        Some(reader.string(TITLE_MAX_LENGTH)?.to_owned())
    } else {
        None
    };
    Ok(PlayRequest::EditBook { slot, pages, title })
}

fn read_player_command(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    // 玩家自己的实体 ID，官方也不读。
    reader.varint()?;
    let action = by_ordinal(&PlayerCommandKind::ALL, reader.varint()?)?;
    // 只有 START_RIDING_JUMP 用的参数。
    let data = reader.varint()?;
    Ok(PlayRequest::PlayerCommand { action, data })
}

/// 解码 `set_creative_mode_slot`。
///
/// 物品解码失败时官方断开连接，规格（`blocks-inventory.md` 2.5）允许 Bamboo 只忽略这个包。
/// 这里选择忽略，结果是 [`PlayRequest::Other`]，不会发到世界线程。不能用空物品表示：
/// 世界线程会把它当成清空槽位，而忽略的意思是槽位不变。
///
/// 这个包不调用 `finish`（`blocks-inventory.md` 2.5、`coverage.md` 1.0）。
/// 帧有长度前缀，物品后面多余的字节不会让字节流错位。
fn read_creative_mode_slot(mut reader: Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let slot = reader.i16()?;
    match ItemStack::read_delimited(&mut reader) {
        Ok(stack) => Ok(PlayRequest::SetCreativeModeSlot { slot, stack }),
        // 嵌套超过上限时官方抛 `DecoderException`，这条连接要断。别的畸形物品仍然
        // 忽略，槽位保持不动：规格允许这样，已有测试也按这个结果写。
        //
        // Nesting past the cap is a `DecoderException` officially, so this
        // connection drops. Other malformed items are still ignored and the slot
        // stays put: the spec allows that, and the existing tests expect it.
        Err(error) if nesting_limit(&error) => Err(error),
        Err(_) => Ok(PlayRequest::Other(serverbound::SET_CREATIVE_MODE_SLOT)),
    }
}

/// 这种错误表示嵌套深过上限。收下它会在转发时把别人的连接打掉，或者在解码时把进程打崩。
fn nesting_limit(error: &DecodeError) -> bool {
    match error {
        DecodeError::Nbt(mc_bamboo_nbt::DecodeError::TooDeep { .. })
        | DecodeError::StacksTooDeep { .. } => true,
        DecodeError::InvalidTextComponent(message) => *message == "nested too deep",
        DecodeError::InvalidComponentValue(message) => message.contains("nested too deep"),
        _ => false,
    }
}

/// 解码 `container_click`。槽位和按钮的范围由调用方判断，官方也是这样。
fn read_container_click(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let container_id = reader.varint()?;
    let state_id = reader.varint()?;
    let slot = reader.i16()?;
    let button = reader.i8()?;
    let input = ContainerInput::from_id(reader.varint()?);

    let count = reader.count(MAX_CHANGED_SLOTS)?;
    let mut changed_slots = BTreeMap::new();
    for _ in 0..count {
        let slot = reader.i16()?;
        changed_slots.insert(slot, read_hashed_stack(reader)?);
    }

    Ok(PlayRequest::ContainerClick {
        container_id,
        state_id,
        slot,
        button,
        input,
        changed_slots,
        carried: read_hashed_stack(reader)?,
    })
}

/// `HashedStack.STREAM_CODEC`：没有物品时是一个 `false`，否则物品、数量和组件哈希。
fn read_hashed_stack(reader: &mut Reader<'_>) -> Result<HashedStack, DecodeError> {
    if !reader.bool()? {
        return Ok(HashedStack::Empty);
    }
    let item = reader.varint()?;
    if !usize::try_from(item).is_ok_and(|id| id < ITEMS.len()) {
        return Err(DecodeError::InvalidItem(item));
    }
    let count = reader.varint()?;

    let added_len = reader.count(MAX_HASHED_COMPONENTS)?;
    let mut added = Vec::with_capacity(added_len);
    for _ in 0..added_len {
        added.push((read_component_type(reader)?, reader.i32()?));
    }

    let removed_len = reader.count(MAX_HASHED_COMPONENTS)?;
    let mut removed = Vec::with_capacity(removed_len);
    for _ in 0..removed_len {
        removed.push(read_component_type(reader)?);
    }

    Ok(HashedStack::Item(HashedItem {
        item,
        count,
        added,
        removed,
    }))
}

fn read_component_type(reader: &mut Reader<'_>) -> Result<i32, DecodeError> {
    let kind = reader.varint()?;
    if u32::try_from(kind).is_ok_and(|kind| kind < data_component_type::TOTAL) {
        Ok(kind)
    } else {
        Err(DecodeError::InvalidComponentType(kind))
    }
}

/// 解码官方用 `readEnum` 读的字段。这种字段越界时官方解码失败，不是回绕。
/// `CommandBlockEntity.Mode`。序号就是网上的枚举。
///
/// `CommandBlockEntity.Mode`. The ordinal is the enum on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandBlockMode {
    /// 连锁。
    Sequence = 0,
    /// 重复。
    Auto = 1,
    /// 脉冲。
    Redstone = 2,
}

fn game_mode(id: i32) -> Result<super::GameMode, DecodeError> {
    match id {
        0 => Ok(super::GameMode::Survival),
        1 => Ok(super::GameMode::Creative),
        2 => Ok(super::GameMode::Adventure),
        3 => Ok(super::GameMode::Spectator),
        other => Err(DecodeError::InvalidEnum(other)),
    }
}

fn command_block_mode(id: i32) -> Result<CommandBlockMode, DecodeError> {
    match id {
        0 => Ok(CommandBlockMode::Sequence),
        1 => Ok(CommandBlockMode::Auto),
        2 => Ok(CommandBlockMode::Redstone),
        other => Err(DecodeError::InvalidEnum(other)),
    }
}

fn read_game_rules(reader: &mut Reader<'_>) -> Result<Vec<(String, String)>, DecodeError> {
    let count = reader.count(MAX_GAME_RULE_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let identifier = reader.string(MAX_UTF)?.to_owned();
        let value = reader.string(MAX_UTF)?.to_owned();
        entries.push((identifier, value));
    }
    Ok(entries)
}

fn read_command_block(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    let pos = reader.block_pos()?;
    let command = reader.string(MAX_UTF)?.to_owned();
    let mode = command_block_mode(reader.varint()?)?;
    let flags = reader.u8()?;
    Ok(PlayRequest::SetCommandBlock {
        pos,
        command,
        mode,
        track_output: flags & COMMAND_BLOCK_TRACK_OUTPUT != 0,
        conditional: flags & COMMAND_BLOCK_CONDITIONAL != 0,
        automatic: flags & COMMAND_BLOCK_AUTOMATIC != 0,
    })
}

/// `StructureBlockEntity.UpdateType`：结构方块界面按下的是哪个按钮。序号就是网上的枚举。
///
/// `StructureBlockEntity.UpdateType`: which button the structure block screen sent. The
/// ordinal is the enum on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureUpdateType {
    UpdateData = 0,
    SaveArea = 1,
    LoadArea = 2,
    ScanArea = 3,
}

/// `StructureMode`：结构方块的四种模式。序号就是网上的枚举。
///
/// `StructureMode`: the structure block's four modes. The ordinal is the enum on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureMode {
    Save = 0,
    Load = 1,
    Corner = 2,
    Data = 3,
}

impl StructureMode {
    /// `StructureMode.getSerializedName`，方块状态 `mode` 的值。
    ///
    /// `StructureMode.getSerializedName`, the value of the `mode` block state property.
    pub const fn serialized_name(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Load => "load",
            Self::Corner => "corner",
            Self::Data => "data",
        }
    }
}

/// `ServerboundSetStructureBlockPacket` 解码后的字段。偏移和尺寸已经按官方解码钳过
/// （偏移 -48..48，尺寸 0..48），完整性钳到 0..1（NaN 原样保留，同 `Mth.clamp`）。
///
/// The decoded fields of `ServerboundSetStructureBlockPacket`. Offset and size are already
/// clamped as the official decoder does (offset -48..48, size 0..48) and integrity to 0..1
/// (NaN stays NaN, as with `Mth.clamp`).
#[derive(Debug, Clone, PartialEq)]
pub struct StructureBlockUpdate {
    pub pos: BlockPos,
    pub update_type: StructureUpdateType,
    pub mode: StructureMode,
    pub name: String,
    pub offset: [i32; 3],
    pub size: [i32; 3],
    /// `Mirror` 的序号：0 不镜像，1 左右，2 前后。
    ///
    /// The `Mirror` ordinal: 0 none, 1 left-right, 2 front-back.
    pub mirror: u8,
    /// `Rotation` 的序号：0、90、180、270 度顺时针。
    ///
    /// The `Rotation` ordinal: 0, 90, 180 and 270 degrees clockwise.
    pub rotation: u8,
    pub data: String,
    pub ignore_entities: bool,
    pub show_air: bool,
    pub show_bounding_box: bool,
    pub strict: bool,
    pub integrity: f32,
    pub seed: i64,
}

/// `ServerboundSetJigsawBlockPacket` 解码后的字段。三个标识符已经规范成 `命名空间:路径`；
/// `joint_rollable` 是 `JointType.CODEC.byName(.., ALIGNED)` 的结果。
///
/// The decoded fields of `ServerboundSetJigsawBlockPacket`. The three identifiers are in
/// canonical `namespace:path` form; `joint_rollable` is the result of
/// `JointType.CODEC.byName(.., ALIGNED)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JigsawBlockUpdate {
    pub pos: BlockPos,
    pub name: String,
    pub target: String,
    pub pool: String,
    pub final_state: String,
    pub joint_rollable: bool,
    pub selection_priority: i32,
    pub placement_priority: i32,
}

/// `TestBlockMode`：测试方块的四种模式。线上是 `ByIdMap` 的 `ZERO`：越界当成第 0 个。
///
/// `TestBlockMode`: the test block's four modes. On the wire it is a `ByIdMap` with `ZERO`:
/// an out-of-range id becomes the first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestBlockMode {
    Start = 0,
    Log = 1,
    Fail = 2,
    Accept = 3,
}

impl TestBlockMode {
    /// `ByIdMap.continuous(.., ZERO)`。
    pub const fn by_id(id: i32) -> Self {
        match id {
            1 => Self::Log,
            2 => Self::Fail,
            3 => Self::Accept,
            _ => Self::Start,
        }
    }

    /// `TestBlockMode.getSerializedName`，方块状态 `mode` 和存档 `mode` 的值。
    ///
    /// `TestBlockMode.getSerializedName`, the value of the `mode` state and saved key.
    pub const fn serialized_name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Log => "log",
            Self::Fail => "fail",
            Self::Accept => "accept",
        }
    }
}

/// `ServerboundTestInstanceBlockActionPacket.Action`。线上是 `ByIdMap` 的 `ZERO`。
///
/// `ServerboundTestInstanceBlockActionPacket.Action`. On the wire a `ByIdMap` with `ZERO`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestInstanceAction {
    Init = 0,
    Query = 1,
    Set = 2,
    Reset = 3,
    Save = 4,
    Export = 5,
    Run = 6,
}

impl TestInstanceAction {
    /// `ByIdMap.continuous(.., ZERO)`。
    pub const fn by_id(id: i32) -> Self {
        match id {
            1 => Self::Query,
            2 => Self::Set,
            3 => Self::Reset,
            4 => Self::Save,
            5 => Self::Export,
            6 => Self::Run,
            _ => Self::Init,
        }
    }
}

/// `TestInstanceBlockEntity.Data` 的网络形态。
///
/// The network form of `TestInstanceBlockEntity.Data`.
#[derive(Debug, Clone, PartialEq)]
pub struct TestInstanceData {
    /// `test_instance` 注册表里的键，已经规范成 `命名空间:路径`。
    ///
    /// The `test_instance` registry key in canonical `namespace:path` form.
    pub test: Option<String>,
    pub size: [i32; 3],
    /// `Rotation` 的序号（`WRAP`，已经取模）。
    ///
    /// The `Rotation` ordinal (`WRAP`, already wrapped).
    pub rotation: u8,
    pub ignore_entities: bool,
    /// `Status` 的序号：0 cleared、1 running、2 finished（`ZERO`）。
    ///
    /// The `Status` ordinal: 0 cleared, 1 running, 2 finished (`ZERO`).
    pub status: u8,
    /// 按官方文本编解码规范过的组件。
    ///
    /// The component, canonicalised by the official text codec.
    pub error_message: Option<crate::text::Component>,
}

/// `ServerboundTestInstanceBlockActionPacket` 解码后的字段。
///
/// The decoded fields of `ServerboundTestInstanceBlockActionPacket`.
#[derive(Debug, Clone, PartialEq)]
pub struct TestInstanceBlockAction {
    pub pos: BlockPos,
    pub action: TestInstanceAction,
    pub data: TestInstanceData,
}

fn read_test_instance_action(
    reader: &mut Reader<'_>,
) -> Result<TestInstanceBlockAction, DecodeError> {
    use crate::components::cursor::parse_identifier;
    let pos = reader.block_pos()?;
    let action = TestInstanceAction::by_id(reader.varint()?);
    let test = if reader.bool()? {
        Some(parse_identifier(reader.string(MAX_UTF)?)?)
    } else {
        None
    };
    let size = [reader.varint()?, reader.varint()?, reader.varint()?];
    let rotation = reader.varint()?.rem_euclid(4) as u8;
    let ignore_entities = reader.bool()?;
    let status = match reader.varint()? {
        id @ 1..=2 => id as u8,
        _ => 0,
    };
    let error_message = if reader.bool()? {
        let mut nbt = mc_bamboo_nbt::Reader::new(
            reader.remaining(),
            mc_bamboo_nbt::Accounter::default_quota(),
        );
        let tag = nbt.tag()?;
        reader.bytes(nbt.read())?;
        let checked = crate::components::text::checked_component(&tag);
        tag.release();
        Some(checked.ok_or(DecodeError::InvalidTextComponent("test instance error"))?)
    } else {
        None
    };
    Ok(TestInstanceBlockAction {
        pos,
        action,
        data: TestInstanceData {
            test,
            size,
            rotation,
            ignore_entities,
            status,
            error_message,
        },
    })
}

/// 结构方块包的 flags 字节。 / The structure block packet's flags byte.
const STRUCTURE_IGNORE_ENTITIES: u8 = 1;
const STRUCTURE_SHOW_AIR: u8 = 2;
const STRUCTURE_SHOW_BOUNDING_BOX: u8 = 4;
const STRUCTURE_STRICT: u8 = 8;

fn read_structure_block(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    use StructureMode as M;
    use StructureUpdateType as U;
    let pos = reader.block_pos()?;
    let update_type = by_ordinal(
        &[U::UpdateData, U::SaveArea, U::LoadArea, U::ScanArea],
        reader.varint()?,
    )?;
    let mode = by_ordinal(&[M::Save, M::Load, M::Corner, M::Data], reader.varint()?)?;
    let name = reader.string(MAX_UTF)?.to_owned();
    let mut offset = [0; 3];
    for value in &mut offset {
        *value = i32::from(reader.i8()?).clamp(-48, 48);
    }
    let mut size = [0; 3];
    for value in &mut size {
        *value = i32::from(reader.i8()?).clamp(0, 48);
    }
    let mirror = by_ordinal(&[0u8, 1, 2], reader.varint()?)?;
    // `Rotation.STREAM_CODEC` 是 `ByIdMap` 的 `WRAP`：越界取模。
    // `Rotation.STREAM_CODEC` is a `ByIdMap` with `WRAP`: out-of-range ids wrap around.
    let rotation = reader.varint()?.rem_euclid(4) as u8;
    let data = reader.string(128)?.to_owned();
    let integrity = reader.f32()?.clamp(0.0, 1.0);
    let seed = reader.varlong()?;
    let flags = reader.u8()?;
    Ok(PlayRequest::SetStructureBlock(Box::new(
        StructureBlockUpdate {
            pos,
            update_type,
            mode,
            name,
            offset,
            size,
            mirror,
            rotation,
            data,
            ignore_entities: flags & STRUCTURE_IGNORE_ENTITIES != 0,
            show_air: flags & STRUCTURE_SHOW_AIR != 0,
            show_bounding_box: flags & STRUCTURE_SHOW_BOUNDING_BOX != 0,
            strict: flags & STRUCTURE_STRICT != 0,
            integrity,
            seed,
        },
    )))
}

fn read_jigsaw_block(reader: &mut Reader<'_>) -> Result<PlayRequest, DecodeError> {
    use crate::components::cursor::parse_identifier;
    let pos = reader.block_pos()?;
    let name = parse_identifier(reader.string(MAX_UTF)?)?;
    let target = parse_identifier(reader.string(MAX_UTF)?)?;
    let pool = parse_identifier(reader.string(MAX_UTF)?)?;
    let final_state = reader.string(MAX_UTF)?.to_owned();
    let joint_rollable = reader.string(MAX_UTF)? == "rollable";
    let selection_priority = reader.varint()?;
    let placement_priority = reader.varint()?;
    Ok(PlayRequest::SetJigsawBlock(Box::new(JigsawBlockUpdate {
        pos,
        name,
        target,
        pool,
        final_state,
        joint_rollable,
        selection_priority,
        placement_priority,
    })))
}

fn by_ordinal<T: Copy>(values: &[T], id: i32) -> Result<T, DecodeError> {
    usize::try_from(id)
        .ok()
        .and_then(|index| values.get(index).copied())
        .ok_or(DecodeError::InvalidEnum(id))
}

/// 点击的类型，`ContainerInput`。数值就是网络上的 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerInput {
    Pickup = 0,
    QuickMove = 1,
    Swap = 2,
    Clone = 3,
    Throw = 4,
    QuickCraft = 5,
    PickupAll = 6,
}

impl ContainerInput {
    /// 官方 `ByIdMap.continuous(..., OutOfBoundsStrategy.ZERO)`：越界的值都当成 `PICKUP`。
    pub const fn from_id(id: i32) -> Self {
        match id {
            1 => Self::QuickMove,
            2 => Self::Swap,
            3 => Self::Clone,
            4 => Self::Throw,
            5 => Self::QuickCraft,
            6 => Self::PickupAll,
            _ => Self::Pickup,
        }
    }
}

/// 客户端发来的物品摘要。组件只有哈希，服务端没法还原，见 [`HashedItem`]。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HashedStack {
    /// 空物品。
    Empty,
    Item(HashedItem),
}

/// `HashedStack.ActualItem`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashedItem {
    pub item: i32,
    pub count: i32,
    /// 组件类型和官方算出来的 CRC32C 哈希。
    pub added: Vec<(i32, i32)>,
    pub removed: Vec<i32>,
}

/// `client_command` 的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientCommandKind {
    PerformRespawn,
    RequestStats,
    RequestGameRuleValues,
}

impl ClientCommandKind {
    const ALL: [Self; 3] = [
        Self::PerformRespawn,
        Self::RequestStats,
        Self::RequestGameRuleValues,
    ];
}

/// `player_command` 的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerCommandKind {
    StopSleeping,
    StartSprinting,
    StopSprinting,
    StartRidingJump,
    StopRidingJump,
    OpenInventory,
    StartFallFlying,
}

impl PlayerCommandKind {
    const ALL: [Self; 7] = [
        Self::StopSleeping,
        Self::StartSprinting,
        Self::StopSprinting,
        Self::StartRidingJump,
        Self::StopRidingJump,
        Self::OpenInventory,
        Self::StartFallFlying,
    ];
}

/// `player_action` 的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerActionKind {
    StartDestroyBlock,
    ChangeDestroyDirection,
    AbortDestroyBlock,
    StopDestroyBlock,
    DropAllItems,
    DropItem,
    ReleaseUseItem,
    SwapItemWithOffhand,
    Stab,
}

impl PlayerActionKind {
    const ALL: [Self; 9] = [
        Self::StartDestroyBlock,
        Self::ChangeDestroyDirection,
        Self::AbortDestroyBlock,
        Self::StopDestroyBlock,
        Self::DropAllItems,
        Self::DropItem,
        Self::ReleaseUseItem,
        Self::SwapItemWithOffhand,
        Self::Stab,
    ];
}

/// 客户端的设置，Configuration 和 Play 状态的格式相同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInformation {
    pub language: String,
    /// 客户端的渲染距离。线上是有符号字节，使用前要 clamp。
    pub view_distance: i8,
    pub chat_visibility: ChatVisibility,
    pub chat_colors: bool,
    /// 皮肤外层的掩码，直接写进实体元数据 index 16。帽子是 [`MODEL_PART_HAT`]。
    pub model_customisation: u8,
    pub main_hand: HumanoidArm,
    pub text_filtering_enabled: bool,
    pub allows_listing: bool,
    pub particle_status: ParticleStatus,
}

impl ClientInformation {
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            language: reader.string(MAX_LANGUAGE_CHARS)?.to_owned(),
            view_distance: reader.i8()?,
            chat_visibility: ChatVisibility::from_id(reader.varint()?),
            chat_colors: reader.bool()?,
            model_customisation: reader.u8()?,
            main_hand: HumanoidArm::from_id(reader.varint()?),
            text_filtering_enabled: reader.bool()?,
            allows_listing: reader.bool()?,
            particle_status: ParticleStatus::from_id(reader.varint()?),
        })
    }
}

impl Default for ClientInformation {
    /// 和官方的 `ClientInformation.createDefault()` 相同。
    fn default() -> Self {
        Self {
            language: "en_us".to_owned(),
            view_distance: 2,
            chat_visibility: ChatVisibility::Full,
            chat_colors: true,
            model_customisation: 0,
            main_hand: HumanoidArm::Right,
            text_filtering_enabled: false,
            allows_listing: false,
            particle_status: ParticleStatus::All,
        }
    }
}

/// 聊天可见性。枚举值就是网络上的 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatVisibility {
    Full = 0,
    System = 1,
    Hidden = 2,
}

impl ChatVisibility {
    const ALL: [Self; 3] = [Self::Full, Self::System, Self::Hidden];

    /// 从网络 ID 解码。越界时和官方一样取模回绕，不算错误。
    pub const fn from_id(id: i32) -> Self {
        Self::ALL[id.rem_euclid(3) as usize]
    }
}

/// 粒子效果设置。枚举值就是网络上的 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticleStatus {
    All = 0,
    Decreased = 1,
    Minimal = 2,
}

impl ParticleStatus {
    const ALL: [Self; 3] = [Self::All, Self::Decreased, Self::Minimal];

    /// 从网络 ID 解码。越界时和官方一样取模回绕，不算错误。
    pub const fn from_id(id: i32) -> Self {
        Self::ALL[id.rem_euclid(3) as usize]
    }
}

/// 主手。枚举值就是网络上的 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HumanoidArm {
    Left = 0,
    Right = 1,
}

impl HumanoidArm {
    /// 从网络 ID 解码。官方把越界的值当作左手。
    pub const fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Right,
            _ => Self::Left,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::play::{ArgumentSignature, LastSeenUpdate, SignedCommand};
    use crate::{
        codec::{write_string, write_varint},
        frame::{MAX_FRAME_LEN, find_frame},
        packet::test_util::hex,
    };

    /// 解码规格里的完整帧，确认帧头的长度也是对的。
    fn decode_frame(text: &str) -> PlayRequest {
        let frame = hex(text);
        let bounds = find_frame(&frame, MAX_FRAME_LEN).unwrap().unwrap();
        assert_eq!(frame.len(), bounds.header_len + bounds.payload_len);
        PlayRequest::decode(&frame[bounds.header_len..]).unwrap()
    }

    /// 解码规格里只有包体的例子。
    fn decode_body(id: i32, body: &str) -> Result<PlayRequest, DecodeError> {
        let mut payload = Vec::new();
        write_varint(&mut payload, id);
        payload.extend(hex(body));
        PlayRequest::decode(&payload)
    }

    #[test]
    fn difficulty_buttons_decode_and_wrap_like_by_id_map() {
        let decode = |body| decode_body(serverbound::CHANGE_DIFFICULTY, body);
        assert!(matches!(
            decode("03"),
            Ok(PlayRequest::ChangeDifficulty { difficulty: 3 })
        ));
        // 4 绕回 0，-1（VarInt `ff ff ff ff 0f`）绕到 3。
        // 4 wraps to 0 and -1 (VarInt `ff ff ff ff 0f`) wraps to 3.
        assert!(matches!(
            decode("04"),
            Ok(PlayRequest::ChangeDifficulty { difficulty: 0 })
        ));
        assert!(matches!(
            decode("ff ff ff ff 0f"),
            Ok(PlayRequest::ChangeDifficulty { difficulty: 3 })
        ));
        assert!(matches!(
            decode_body(serverbound::LOCK_DIFFICULTY, "01"),
            Ok(PlayRequest::LockDifficulty { locked: true })
        ));
        assert!(decode_body(serverbound::LOCK_DIFFICULTY, "").is_err());
    }

    /// `OPTIONAL_VAR_INT`：0 是没有，其余减一；`i32::MIN` 减一照 Java 回绕。
    ///
    /// `OPTIONAL_VAR_INT`: 0 is none, anything else minus one; `i32::MIN` minus one wraps
    /// like Java.
    #[test]
    fn spectator_actions_read_an_optional_var_int() {
        let decode = |body| decode_body(serverbound::SPECTATOR_ACTION, body);
        assert!(matches!(
            decode("00"),
            Ok(PlayRequest::SpectatorAction { entity_id: None })
        ));
        assert!(matches!(
            decode("2b"),
            Ok(PlayRequest::SpectatorAction {
                entity_id: Some(42)
            })
        ));
        assert!(matches!(
            decode("80 80 80 80 08"),
            Ok(PlayRequest::SpectatorAction {
                entity_id: Some(i32::MAX)
            })
        ));
        assert!(decode("").is_err());
        assert!(decode("00 00").is_err());
    }

    #[test]
    fn structure_editor_clamps_coordinates_and_wraps_rotation() {
        let Ok(PlayRequest::SetStructureBlock(update)) = decode_body(
            serverbound::SET_STRUCTURE_BLOCK,
            "00 00 00 00 00 00 00 00 01 00 01 61 80 00 7f ff 01 40 02 05 00 40 00 00 00 7f 0a",
        ) else {
            panic!("结构方块包解码失败")
        };
        assert_eq!(update.update_type, StructureUpdateType::SaveArea);
        assert_eq!(update.offset, [-48, 0, 48]);
        assert_eq!(update.size, [0, 1, 48]);
        assert_eq!((update.rotation, update.mirror), (1, 2));
        assert_eq!((update.integrity, update.seed), (1.0, 127));
        assert!(update.strict && update.show_air);
        assert!(!update.ignore_entities && !update.show_bounding_box);
        assert!(
            decode_body(
                serverbound::SET_STRUCTURE_BLOCK,
                "00 00 00 00 00 00 00 00 04"
            )
            .is_err()
        );
    }

    #[test]
    fn jigsaw_editor_decodes_priorities_and_generation() {
        let Ok(PlayRequest::SetJigsawBlock(update)) = decode_body(
            serverbound::SET_JIGSAW_BLOCK,
            "00 00 00 00 00 00 00 00 01 61 01 62 01 63 03 61 69 72 01 78 0a 14",
        ) else {
            panic!("拼图方块包解码失败")
        };
        assert_eq!(update.name, "minecraft:a");
        assert_eq!(update.target, "minecraft:b");
        assert_eq!(update.pool, "minecraft:c");
        assert!(!update.joint_rollable);
        assert_eq!(
            (update.selection_priority, update.placement_priority),
            (10, 20)
        );
        assert_eq!(
            decode_body(
                serverbound::JIGSAW_GENERATE,
                "00 00 00 00 00 00 00 00 07 01"
            ),
            Ok(PlayRequest::JigsawGenerate {
                pos: BlockPos::new(0, 0, 0),
                levels: 7,
                keep_jigsaws: true
            })
        );
    }

    #[test]
    fn test_block_editors_decode_like_the_stream_codecs() {
        // 方块坐标 0 0 0，模式 3（accept），消息 "hi"。
        // Block pos 0 0 0, mode 3 (accept), message "hi".
        assert_eq!(
            decode_body(
                serverbound::SET_TEST_BLOCK,
                "00 00 00 00 00 00 00 00 03 02 68 69"
            ),
            Ok(PlayRequest::SetTestBlock {
                pos: BlockPos::new(0, 0, 0),
                mode: TestBlockMode::Accept,
                message: "hi".into()
            })
        );
        // `ByIdMap` 的 `ZERO`：越界的模式当成 start。
        // `ByIdMap` `ZERO`: an out-of-range mode is start.
        let Ok(PlayRequest::SetTestBlock { mode, .. }) =
            decode_body(serverbound::SET_TEST_BLOCK, "00 00 00 00 00 00 00 00 09 00")
        else {
            panic!("测试方块包解码失败")
        };
        assert_eq!(mode, TestBlockMode::Start);

        // 动作 1（query），有测试 `always_pass`，尺寸 1 2 3，旋转 5（取模成 1），
        // 忽略实体，状态 7（越界成 cleared），错误信息是字符串 "x"。
        // Action 1 (query), test `always_pass`, size 1 2 3, rotation 5 (wraps to 1),
        // ignore entities, status 7 (out of range, cleared), error message string "x".
        let Ok(PlayRequest::TestInstanceBlockAction(action)) = decode_body(
            serverbound::TEST_INSTANCE_BLOCK_ACTION,
            "00 00 00 00 00 00 00 00 01 01 0b 61 6c 77 61 79 73 5f 70 61 73 73 \
             01 02 03 05 01 07 01 08 00 01 78",
        ) else {
            panic!("测试实例方块包解码失败")
        };
        assert_eq!(action.action, TestInstanceAction::Query);
        assert_eq!(action.data.test.as_deref(), Some("minecraft:always_pass"));
        assert_eq!(action.data.size, [1, 2, 3]);
        assert_eq!(action.data.rotation, 1);
        assert!(action.data.ignore_entities);
        assert_eq!(action.data.status, 0);
        assert_eq!(
            action.data.error_message,
            Some(crate::text::Component::text("x"))
        );
        // 动作越界当成 init；错误信息不是组件时整包解码失败。
        // An out-of-range action is init; a non-component error message fails the packet.
        let Ok(PlayRequest::TestInstanceBlockAction(action)) = decode_body(
            serverbound::TEST_INSTANCE_BLOCK_ACTION,
            "00 00 00 00 00 00 00 00 63 00 00 00 00 00 00 00 00",
        ) else {
            panic!("测试实例方块包解码失败")
        };
        assert_eq!(action.action, TestInstanceAction::Init);
        assert!(
            decode_body(
                serverbound::TEST_INSTANCE_BLOCK_ACTION,
                "00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 01 03 00 00 00 01",
            )
            .is_err()
        );
        assert!(
            decode_body(
                serverbound::TEST_INSTANCE_BLOCK_ACTION,
                "00 00 00 00 00 00 00 00 00 01 02 41 21",
            )
            .is_err()
        );
    }

    #[test]
    fn decoded_requests_can_cross_threads() {
        fn assert_owned<T: Send + 'static>() {}
        assert_owned::<PlayRequest>();
    }

    #[test]
    fn decodes_keep_alive() {
        assert_eq!(
            decode_body(serverbound::KEEP_ALIVE, "00 00 00 00 00 00 00 01"),
            Ok(PlayRequest::KeepAlive(1))
        );
    }

    #[test]
    fn decodes_ping_request() {
        assert_eq!(
            decode_body(serverbound::PING_REQUEST, "00 00 01 8b cf e5 68 00"),
            Ok(PlayRequest::PingRequest(0x0000_018b_cfe5_6800))
        );
    }

    #[test]
    fn decodes_accept_teleportation_with_its_position() {
        assert_eq!(
            decode_frame(
                "22 00  01
                 40 21 00 00 00 00 00 00  c0 4e 00 00 00 00 00 00  40 21 00 00 00 00 00 00
                 00 00 00 00  00 00 00 00"
            ),
            PlayRequest::AcceptTeleportation {
                id: 1,
                x: 8.5,
                y: -60.0,
                z: 8.5,
                yaw: 0.0,
                pitch: 0.0,
            }
        );
    }

    #[test]
    fn merges_the_four_move_packets() {
        let position = Vec3::new(8.5, -60.0, 8.5);

        assert_eq!(
            decode_frame(
                "1a 1e  40 21 00 00 00 00 00 00  c0 4e 00 00 00 00 00 00
                        40 21 00 00 00 00 00 00  01"
            ),
            PlayRequest::MovePlayer {
                position: Some(position),
                rotation: None,
                on_ground: true,
                horizontal_collision: false,
            }
        );
        assert_eq!(
            decode_frame(
                "22 1f  40 21 00 00 00 00 00 00  c0 4e 00 00 00 00 00 00
                        40 21 00 00 00 00 00 00  42 b4 00 00  c2 34 00 00  03"
            ),
            PlayRequest::MovePlayer {
                position: Some(position),
                rotation: Some((90.0, -45.0)),
                on_ground: true,
                horizontal_collision: true,
            }
        );
        assert_eq!(
            decode_frame("0a 20  42 b4 00 00  c2 34 00 00  00"),
            PlayRequest::MovePlayer {
                position: None,
                rotation: Some((90.0, -45.0)),
                on_ground: false,
                horizontal_collision: false,
            }
        );
        assert_eq!(
            decode_frame("02 21 01"),
            PlayRequest::MovePlayer {
                position: None,
                rotation: None,
                on_ground: true,
                horizontal_collision: false,
            }
        );
    }

    #[test]
    fn horizontal_collision_alone_is_not_on_ground() {
        assert_eq!(
            decode_body(serverbound::MOVE_PLAYER_STATUS_ONLY, "02"),
            Ok(PlayRequest::MovePlayer {
                position: None,
                rotation: None,
                on_ground: false,
                horizontal_collision: true,
            })
        );
    }

    #[test]
    fn decodes_chunk_batch_received() {
        assert_eq!(
            decode_frame("05 0b 40 60 00 00"),
            PlayRequest::ChunkBatchReceived {
                desired_chunks_per_tick: 3.5
            }
        );
    }

    const CHAT_BODY: &str = "02 68 69
                             00 00 01 8b cf e5 68 00
                             11 22 33 44 55 66 77 88
                             00
                             00
                             00 00 00
                             01";

    #[test]
    fn decodes_chat_and_discards_the_signing_fields() {
        assert_eq!(
            decode_body(serverbound::CHAT, CHAT_BODY),
            Ok(PlayRequest::Chat {
                message: "hi".to_owned(),
                signature: None,
                time_millis: 0x0000_018b_cfe5_6800,
                salt: 0x1122_3344_5566_7788,
                last_seen: LastSeenUpdate::EMPTY,
            })
        );
    }

    #[test]
    fn chat_keeps_a_non_empty_last_seen_update() {
        assert_eq!(
            decode_body(
                serverbound::CHAT,
                "02 68 69
                 00 00 01 8b cf e5 68 00
                 11 22 33 44 55 66 77 88
                 00
                 03 01 02 08 5a"
            ),
            Ok(PlayRequest::Chat {
                message: "hi".to_owned(),
                signature: None,
                time_millis: 0x0000_018b_cfe5_6800,
                salt: 0x1122_3344_5566_7788,
                last_seen: LastSeenUpdate {
                    offset: 3,
                    acknowledged: [0x01, 0x02, 0x08],
                    checksum: 0x5a,
                },
            })
        );
    }

    #[test]
    fn chat_keeps_a_signature_when_present() {
        let mut payload = vec![serverbound::CHAT as u8];
        payload.extend(hex("02 68 69"));
        payload.extend([0; 16]);
        payload.push(1);
        payload.extend([0xab; SIGNATURE_BYTES]);
        payload.extend(hex("00 00 00 00 01"));

        assert_eq!(
            PlayRequest::decode(&payload),
            Ok(PlayRequest::Chat {
                message: "hi".to_owned(),
                signature: Some(Box::new([0xab; SIGNATURE_BYTES])),
                time_millis: 0,
                salt: 0,
                last_seen: LastSeenUpdate::EMPTY,
            })
        );
    }

    #[test]
    fn chat_length_counts_utf16_units() {
        let mut payload = vec![serverbound::CHAT as u8];
        write_string(&mut payload, &"竹".repeat(MAX_CHAT_CHARS));
        payload.extend([0; 16]);
        payload.extend(hex("00 00 00 00 00 01"));
        assert_eq!(
            PlayRequest::decode(&payload),
            Ok(PlayRequest::Chat {
                message: "竹".repeat(MAX_CHAT_CHARS),
                signature: None,
                time_millis: 0,
                salt: 0,
                last_seen: LastSeenUpdate::EMPTY,
            })
        );

        let mut payload = vec![serverbound::CHAT as u8];
        write_string(&mut payload, &"竹".repeat(MAX_CHAT_CHARS + 1));
        assert_eq!(
            PlayRequest::decode(&payload),
            Err(DecodeError::StringTooLong {
                max_chars: MAX_CHAT_CHARS
            })
        );
    }

    #[test]
    fn chat_rejects_truncated_and_trailing_bytes() {
        assert_eq!(
            decode_body(serverbound::CHAT, "02 68 69 00 00"),
            Err(DecodeError::UnexpectedEnd)
        );
        assert_eq!(
            decode_body(serverbound::CHAT, &format!("{CHAT_BODY} ff")),
            Err(DecodeError::TrailingBytes(1))
        );
    }

    #[test]
    fn decodes_chat_command() {
        assert_eq!(
            decode_body(serverbound::CHAT_COMMAND, "07 66 6f 6f 20 62 61 72"),
            Ok(PlayRequest::unsigned_command("foo bar"))
        );
    }

    #[test]
    fn decodes_client_information() {
        assert_eq!(
            decode_frame("0f 0e  05 7a 68 5f 63 6e  0c  00  01  7f  01  00  01  00"),
            PlayRequest::ClientInformation(ClientInformation {
                language: "zh_cn".to_owned(),
                view_distance: 12,
                chat_visibility: ChatVisibility::Full,
                chat_colors: true,
                model_customisation: 0x7f,
                main_hand: HumanoidArm::Right,
                text_filtering_enabled: false,
                allows_listing: true,
                particle_status: ParticleStatus::All,
            })
        );
    }

    #[test]
    fn client_information_enums_wrap_or_default_like_the_game() {
        let decoded = decode_body(
            serverbound::CLIENT_INFORMATION,
            "05 7a 68 5f 63 6e  fe  ff ff ff ff 0f  00  ff  02  01  00  05",
        );
        assert_eq!(
            decoded,
            Ok(PlayRequest::ClientInformation(ClientInformation {
                language: "zh_cn".to_owned(),
                view_distance: -2,
                chat_visibility: ChatVisibility::Hidden,
                chat_colors: false,
                model_customisation: 0xff,
                main_hand: HumanoidArm::Left,
                text_filtering_enabled: true,
                allows_listing: false,
                particle_status: ParticleStatus::Minimal,
            }))
        );
    }

    #[test]
    fn default_client_information_matches_the_game() {
        assert_eq!(
            ClientInformation::default(),
            ClientInformation {
                language: "en_us".to_owned(),
                view_distance: 2,
                chat_visibility: ChatVisibility::Full,
                chat_colors: true,
                model_customisation: 0,
                main_hand: HumanoidArm::Right,
                text_filtering_enabled: false,
                allows_listing: false,
                particle_status: ParticleStatus::All,
            }
        );
    }

    #[test]
    fn decodes_client_command() {
        assert_eq!(
            decode_body(serverbound::CLIENT_COMMAND, "01"),
            Ok(PlayRequest::ClientCommand {
                action: ClientCommandKind::RequestStats
            })
        );
        assert_eq!(
            decode_body(serverbound::CLIENT_COMMAND, "03"),
            Err(DecodeError::InvalidEnum(3))
        );
    }

    #[test]
    fn decodes_player_input() {
        assert_eq!(
            decode_frame("02 2b 41"),
            PlayRequest::PlayerInput { flags: 0x41 }
        );
        assert_eq!(
            decode_frame("02 2b 21"),
            PlayRequest::PlayerInput { flags: 0x21 }
        );
        assert_eq!(
            decode_frame("02 2b 61"),
            PlayRequest::PlayerInput { flags: 0x61 }
        );
    }

    #[test]
    fn decodes_player_command() {
        assert_eq!(
            decode_body(serverbound::PLAYER_COMMAND, "07 01 00"),
            Ok(PlayRequest::PlayerCommand {
                action: PlayerCommandKind::StartSprinting,
                data: 0,
            })
        );
        assert_eq!(
            decode_body(serverbound::PLAYER_COMMAND, "07 06 00"),
            Ok(PlayRequest::PlayerCommand {
                action: PlayerCommandKind::StartFallFlying,
                data: 0,
            })
        );
        // 骑乘跳跃的蓄力刻度是 varint：`07 03 64` 是驯服后起跳前攒到 100。
        //
        // The riding jump charge is a varint: `07 03 64` is 100 while charging.
        assert_eq!(
            decode_body(serverbound::PLAYER_COMMAND, "07 03 64"),
            Ok(PlayRequest::PlayerCommand {
                action: PlayerCommandKind::StartRidingJump,
                data: 100,
            })
        );
        assert_eq!(
            decode_body(serverbound::PLAYER_COMMAND, "07 07 00"),
            Err(DecodeError::InvalidEnum(7))
        );
    }

    #[test]
    fn decodes_move_vehicle() {
        // 三个 f64 的位置、两个 f32 的朝向、一个 bool 的着地位。
        //
        // Three f64 coordinates, two f32 angles and one bool for on-ground.
        assert_eq!(
            decode_body(
                serverbound::MOVE_VEHICLE,
                "3f f0 00 00 00 00 00 00  40 50 00 00 00 00 00 00
                 bf f0 00 00 00 00 00 00  42 b4 00 00  42 34 00 00  01"
            ),
            Ok(PlayRequest::MoveVehicle {
                position: Vec3::new(1.0, 64.0, -1.0),
                yaw: 90.0,
                pitch: 45.0,
                on_ground: true,
            })
        );
    }

    #[test]
    fn decodes_paddle_boat() {
        // 两个 bool：左桨、右桨。
        //
        // Two booleans: left paddle, right paddle.
        assert_eq!(
            decode_body(serverbound::PADDLE_BOAT, "01 00"),
            Ok(PlayRequest::PaddleBoat {
                left: true,
                right: false,
            })
        );
    }

    #[test]
    fn player_command_ordinals_match_the_game() {
        let kinds = [
            PlayerCommandKind::StopSleeping,
            PlayerCommandKind::StartSprinting,
            PlayerCommandKind::StopSprinting,
            PlayerCommandKind::StartRidingJump,
            PlayerCommandKind::StopRidingJump,
            PlayerCommandKind::OpenInventory,
            PlayerCommandKind::StartFallFlying,
        ];
        for (id, action) in kinds.into_iter().enumerate() {
            assert_eq!(by_ordinal(&PlayerCommandKind::ALL, id as i32), Ok(action));
        }
    }

    #[test]
    fn decodes_attack_and_rejects_a_body() {
        assert_eq!(
            decode_body(serverbound::ATTACK, "07"),
            Ok(PlayRequest::Attack { entity_id: 7 })
        );
        assert_eq!(
            decode_body(serverbound::ATTACK, ""),
            Err(DecodeError::UnexpectedEnd)
        );
    }

    #[test]
    fn decodes_interact_with_a_zero_location() {
        // entityId=7 (VarInt), hand=1, LpVec3.ZERO (单字节 00), sneaking=true。
        assert_eq!(
            decode_body(serverbound::INTERACT, "07010001"),
            Ok(PlayRequest::Interact {
                entity_id: 7,
                hand: Hand::Off,
                location: Vec3::default(),
                using_secondary_action: true,
            })
        );
    }

    #[test]
    fn decodes_player_abilities() {
        assert_eq!(
            decode_body(serverbound::PLAYER_ABILITIES, "02"),
            Ok(PlayRequest::PlayerAbilities {
                flags: ABILITY_FLAG_FLYING
            })
        );
    }

    #[test]
    fn decodes_punch_and_rejects_a_body() {
        assert_eq!(decode_body(serverbound::PUNCH, ""), Ok(PlayRequest::Punch));
        assert_eq!(
            decode_body(serverbound::PUNCH, "00"),
            Err(DecodeError::TrailingBytes(1))
        );
    }

    #[test]
    fn decodes_set_carried_item() {
        assert_eq!(
            decode_body(serverbound::SET_CARRIED_ITEM, "00 04"),
            Ok(PlayRequest::SetCarriedItem { slot: 4 })
        );
        assert_eq!(
            decode_body(serverbound::SET_CARRIED_ITEM, "00 03"),
            Ok(PlayRequest::SetCarriedItem { slot: 3 })
        );
        assert_eq!(
            decode_body(serverbound::SET_CARRIED_ITEM, "ff ff"),
            Ok(PlayRequest::SetCarriedItem { slot: -1 })
        );
    }

    #[test]
    fn decodes_creative_mode_slot_examples() {
        let id = serverbound::SET_CREATIVE_MODE_SLOT;

        assert_eq!(
            decode_body(id, "00 24 40 01 00 00"),
            Ok(PlayRequest::SetCreativeModeSlot {
                slot: 36,
                stack: ItemStack::new(1, 64),
            })
        );
        assert_eq!(
            decode_body(id, "00 24 01 01 00 00"),
            Ok(PlayRequest::SetCreativeModeSlot {
                slot: 36,
                stack: ItemStack::new(1, 1),
            })
        );
        assert_eq!(
            decode_body(id, "00 24 00"),
            Ok(PlayRequest::SetCreativeModeSlot {
                slot: 36,
                stack: ItemStack::empty(),
            })
        );
        assert_eq!(
            decode_body(id, "ff ff 01 01 00 00"),
            Ok(PlayRequest::SetCreativeModeSlot {
                slot: -1,
                stack: ItemStack::new(1, 1),
            })
        );
        assert_eq!(
            decode_body(id, "00 25 02 01 01 01 01 01 10 0c"),
            Ok(PlayRequest::SetCreativeModeSlot {
                slot: 37,
                stack: ItemStack {
                    item: 1,
                    count: 2,
                    added: vec![(1, vec![0x10])],
                    removed: vec![12],
                    bundle_selected: None,
                },
            })
        );
    }

    #[test]
    fn a_malformed_creative_item_is_ignored_not_fatal() {
        let id = serverbound::SET_CREATIVE_MODE_SLOT;
        let ignored = Ok(PlayRequest::Other(id));

        // 数量超过 99。
        assert_eq!(decode_body(id, "00 24 64 01 00 00"), ignored);
        // 负数物品 ID。
        assert_eq!(decode_body(id, "00 24 01 ff ff ff ff 0f 00 00"), ignored);
        // 没有注册的物品 ID。
        assert_eq!(decode_body(id, "00 24 01 c0 84 3d 00 00"), ignored);
        // 组件的值比帧还长。
        assert_eq!(decode_body(id, "00 24 01 01 01 00 01 05 00"), ignored);
        // 物品读到一半就没了。
        assert_eq!(decode_body(id, "00 24 01"), ignored);
    }

    #[test]
    fn a_creative_slot_without_its_slot_number_is_still_malformed() {
        assert_eq!(
            decode_body(serverbound::SET_CREATIVE_MODE_SLOT, "00"),
            Err(DecodeError::UnexpectedEnd)
        );
    }

    #[test]
    fn creative_slot_does_not_call_finish() {
        assert_eq!(
            decode_body(serverbound::SET_CREATIVE_MODE_SLOT, "00 24 00 ff ff"),
            Ok(PlayRequest::SetCreativeModeSlot {
                slot: 36,
                stack: ItemStack::empty(),
            })
        );
    }

    #[test]
    fn decodes_container_click() {
        assert_eq!(
            decode_body(serverbound::CONTAINER_CLICK, "01 02 00 24 00 00 00 00"),
            Ok(PlayRequest::ContainerClick {
                container_id: 1,
                state_id: 2,
                slot: 36,
                button: 0,
                input: ContainerInput::Pickup,
                changed_slots: BTreeMap::new(),
                carried: HashedStack::Empty,
            })
        );
    }

    #[test]
    fn container_click_keeps_every_hash_and_wraps_an_unknown_input() {
        assert_eq!(
            decode_body(
                serverbound::CONTAINER_CLICK,
                "01 02 ff ff 01 05
                 01 00 24 01 01 02 01 01 11 22 33 44 01 0c
                 01 03 04 00 00"
            ),
            Ok(PlayRequest::ContainerClick {
                container_id: 1,
                state_id: 2,
                slot: -1,
                button: 1,
                input: ContainerInput::QuickCraft,
                changed_slots: BTreeMap::from([(
                    36,
                    HashedStack::Item(HashedItem {
                        item: 1,
                        count: 2,
                        added: vec![(1, 0x1122_3344)],
                        removed: vec![12],
                    })
                )]),
                carried: HashedStack::Item(HashedItem {
                    item: 3,
                    count: 4,
                    added: Vec::new(),
                    removed: Vec::new(),
                }),
            })
        );

        assert_eq!(
            decode_body(serverbound::CONTAINER_CLICK, "01 02 00 24 00 07 00 00"),
            Ok(PlayRequest::ContainerClick {
                container_id: 1,
                state_id: 2,
                slot: 36,
                button: 0,
                input: ContainerInput::Pickup,
                changed_slots: BTreeMap::new(),
                carried: HashedStack::Empty,
            })
        );
    }

    #[test]
    fn container_click_rejects_unknown_registry_ids_and_oversized_maps() {
        // 没有注册的物品。
        assert_eq!(
            decode_body(
                serverbound::CONTAINER_CLICK,
                "01 02 00 24 00 00 00 01 c0 84 3d 01 00 00"
            ),
            Err(DecodeError::InvalidItem(1_000_000))
        );
        // 没有注册的组件类型。
        assert_eq!(
            decode_body(
                serverbound::CONTAINER_CLICK,
                "01 02 00 24 00 00 01 00 24 01 01 01 01 ff ff ff ff 0f 00 00"
            ),
            Err(DecodeError::InvalidComponentType(-1))
        );
        // changedSlots 超过 128 项。
        assert_eq!(
            decode_body(serverbound::CONTAINER_CLICK, "01 02 00 24 00 00 81 01"),
            Err(DecodeError::InvalidCount(129))
        );
    }

    #[test]
    fn decodes_container_close() {
        assert_eq!(
            decode_body(serverbound::CONTAINER_CLOSE, "05"),
            Ok(PlayRequest::ContainerClose { container_id: 5 })
        );
        assert_eq!(
            decode_body(serverbound::CONTAINER_BUTTON_CLICK, "01 64"),
            Ok(PlayRequest::ContainerButtonClick {
                container_id: 1,
                button_id: 100,
            })
        );
    }

    #[test]
    fn decodes_recipe_book_requests() {
        assert_eq!(
            decode_body(serverbound::PLACE_RECIPE, "02 ac 02 01"),
            Ok(PlayRequest::PlaceRecipe {
                container_id: 2,
                recipe: 300,
                use_max_items: true,
            })
        );
        assert_eq!(
            decode_body(serverbound::RECIPE_BOOK_CHANGE_SETTINGS, "02 01 00"),
            Ok(PlayRequest::RecipeBookChangeSettings {
                book: super::super::RecipeBookType::BlastFurnace,
                open: true,
                filtering: false,
            })
        );
        // 官方 `readEnum` 越界抛异常断开连接。
        // Official `readEnum` throws on an out-of-range ordinal and disconnects.
        assert_eq!(
            decode_body(serverbound::RECIPE_BOOK_CHANGE_SETTINGS, "04 01 00"),
            Err(DecodeError::InvalidEnum(4))
        );
        assert_eq!(
            decode_body(serverbound::RECIPE_BOOK_SEEN_RECIPE, "07"),
            Ok(PlayRequest::RecipeBookSeenRecipe { recipe: 7 })
        );
    }

    #[test]
    fn decodes_container_button_click() {
        assert_eq!(
            decode_body(serverbound::CONTAINER_BUTTON_CLICK, "05 02"),
            Ok(PlayRequest::ContainerButtonClick {
                container_id: 5,
                button_id: 2,
            })
        );
    }

    #[test]
    fn decodes_rename_item() {
        let mut body = Vec::new();
        write_string(&mut body, "Sword");
        let hex = hex_text(&body);
        assert_eq!(
            decode_body(serverbound::RENAME_ITEM, &hex),
            Ok(PlayRequest::RenameItem {
                name: "Sword".to_owned()
            })
        );
        // 官方 `readUtf()` 的默认上限是 32767 个字符。
        let long = "x".repeat(MAX_UTF + 1);
        let mut oversized = Vec::new();
        write_string(&mut oversized, &long);
        assert_eq!(
            decode_body(serverbound::RENAME_ITEM, &hex_text(&oversized)),
            Err(DecodeError::StringTooLong { max_chars: MAX_UTF })
        );
    }

    #[test]
    fn decodes_container_slot_state_changed() {
        assert_eq!(
            decode_body(serverbound::CONTAINER_SLOT_STATE_CHANGED, "04 03 01"),
            Ok(PlayRequest::ContainerSlotStateChanged {
                slot_id: 4,
                container_id: 3,
                new_state: true,
            })
        );
        assert_eq!(
            decode_body(
                serverbound::CONTAINER_SLOT_STATE_CHANGED,
                "ff ff ff ff 0f 02 00"
            ),
            Ok(PlayRequest::ContainerSlotStateChanged {
                slot_id: -1,
                container_id: 2,
                new_state: false,
            })
        );
        assert_eq!(
            decode_body(serverbound::CONTAINER_SLOT_STATE_CHANGED, "00 01"),
            Err(DecodeError::UnexpectedEnd)
        );
    }

    #[test]
    fn decodes_player_action() {
        assert_eq!(
            decode_body(
                serverbound::PLAYER_ACTION,
                "00  00 00 02 00 00 00 8f c3  01  01"
            ),
            Ok(PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos: BlockPos::new(8, -61, 8),
                face: Direction::Up,
                sequence: 1,
            })
        );
    }

    #[test]
    fn player_action_ordinals_match_the_game() {
        let kinds = [
            PlayerActionKind::StartDestroyBlock,
            PlayerActionKind::ChangeDestroyDirection,
            PlayerActionKind::AbortDestroyBlock,
            PlayerActionKind::StopDestroyBlock,
            PlayerActionKind::DropAllItems,
            PlayerActionKind::DropItem,
            PlayerActionKind::ReleaseUseItem,
            PlayerActionKind::SwapItemWithOffhand,
            PlayerActionKind::Stab,
        ];
        for (id, action) in kinds.into_iter().enumerate() {
            assert_eq!(by_ordinal(&PlayerActionKind::ALL, id as i32), Ok(action));
        }
    }

    #[test]
    fn negative_ordinals_are_rejected() {
        assert_eq!(
            by_ordinal(&PlayerActionKind::ALL, -1),
            Err(DecodeError::InvalidEnum(-1))
        );
    }

    #[test]
    fn player_action_rejects_an_unknown_action_but_wraps_the_face() {
        assert_eq!(
            decode_body(
                serverbound::PLAYER_ACTION,
                "09  00 00 02 00 00 00 8f c3  01  01"
            ),
            Err(DecodeError::InvalidEnum(9))
        );
        assert_eq!(
            decode_body(
                serverbound::PLAYER_ACTION,
                "07  00 00 00 00 00 00 00 00  07  00"
            ),
            Ok(PlayRequest::PlayerAction {
                action: PlayerActionKind::SwapItemWithOffhand,
                pos: BlockPos::new(0, 0, 0),
                face: Direction::Up,
                sequence: 0,
            })
        );
    }

    #[test]
    fn player_action_reads_the_face_as_an_unsigned_byte() {
        // 按 VarInt 读的话 `ff` 是续位，sequence 也会读错。
        assert_eq!(
            decode_body(
                serverbound::PLAYER_ACTION,
                "00  00 00 00 00 00 00 00 00  ff  05"
            ),
            Ok(PlayRequest::PlayerAction {
                action: PlayerActionKind::StartDestroyBlock,
                pos: BlockPos::new(0, 0, 0),
                face: Direction::South,
                sequence: 5,
            })
        );
    }

    #[test]
    fn decodes_use_item_on() {
        assert_eq!(
            decode_body(
                serverbound::USE_ITEM_ON,
                "00
                 00 00 02 00 00 00 8f c3
                 01
                 3f 00 00 00
                 3f 80 00 00
                 3f 00 00 00
                 00 00
                 02"
            ),
            Ok(PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: BlockPos::new(8, -61, 8),
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 2,
            })
        );
    }

    #[test]
    fn use_item_on_wraps_the_face_and_defaults_the_hand() {
        let decoded = decode_body(
            serverbound::USE_ITEM_ON,
            "07
             00 00 02 00 00 00 8f c3
             07
             3f 00 00 00
             3f 80 00 00
             3f 00 00 00
             01 01
             02",
        );
        assert_eq!(
            decoded,
            Ok(PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: BlockPos::new(8, -61, 8),
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: true,
                world_border_hit: true,
                sequence: 2,
            })
        );
    }

    #[test]
    fn decodes_use_item() {
        assert_eq!(
            decode_body(serverbound::USE_ITEM, "01 03 42 b4 00 00 c1 78 00 00"),
            Ok(PlayRequest::UseItem {
                hand: Hand::Off,
                sequence: 3,
                yaw: 90.0,
                pitch: -15.5,
            })
        );
    }

    #[test]
    fn decodes_pick_item_from_block() {
        assert_eq!(
            decode_body(
                serverbound::PICK_ITEM_FROM_BLOCK,
                "00 00 02 00 00 00 8f c3 00"
            ),
            Ok(PlayRequest::PickItemFromBlock {
                pos: BlockPos::new(8, -61, 8),
                include_data: false,
            })
        );
    }

    #[test]
    fn decodes_sign_update_with_four_lines_then_the_slot() {
        assert_eq!(
            decode_body(
                serverbound::SIGN_UPDATE,
                "00 00 02 00 00 00 8f c3
                 02 68 69
                 00
                 01 61
                 00
                 01"
            ),
            Ok(PlayRequest::SignUpdate {
                pos: BlockPos::new(8, -61, 8),
                lines: [
                    "hi".to_owned(),
                    String::new(),
                    "a".to_owned(),
                    String::new()
                ],
                slot: SignTextSlot::Front,
            })
        );
    }

    #[test]
    fn sign_update_defaults_an_unknown_slot_to_the_back() {
        let decoded = decode_body(
            serverbound::SIGN_UPDATE,
            "00 00 02 00 00 00 8f c3
             00
             00
             00
             00
             07",
        );
        assert_eq!(
            decoded,
            Ok(PlayRequest::SignUpdate {
                pos: BlockPos::new(8, -61, 8),
                lines: [String::new(), String::new(), String::new(), String::new()],
                slot: SignTextSlot::Back,
            })
        );
    }

    #[test]
    fn sign_update_rejects_a_line_longer_than_the_limit_and_short_bodies() {
        let mut payload = vec![serverbound::SIGN_UPDATE as u8];
        payload.extend(hex("00 00 02 00 00 00 8f c3"));
        write_string(&mut payload, &"竹".repeat(MAX_LINE_CHARS));
        payload.extend(hex("00 00 00 00"));
        assert!(matches!(
            PlayRequest::decode(&payload),
            Ok(PlayRequest::SignUpdate { .. })
        ));

        let mut payload = vec![serverbound::SIGN_UPDATE as u8];
        payload.extend(hex("00 00 02 00 00 00 8f c3"));
        write_string(&mut payload, &"竹".repeat(MAX_LINE_CHARS + 1));
        payload.extend(hex("00 00 00 00"));
        assert_eq!(
            PlayRequest::decode(&payload),
            Err(DecodeError::StringTooLong {
                max_chars: MAX_LINE_CHARS
            })
        );

        // 少了第四行和那一面。
        assert_eq!(
            decode_body(
                serverbound::SIGN_UPDATE,
                "00 00 02 00 00 00 8f c3  00  00  00"
            ),
            Err(DecodeError::UnexpectedEnd)
        );
    }

    fn edit_book_bytes(slot: i32, pages: &[String], title: Option<&str>) -> Vec<u8> {
        let mut payload = Vec::new();
        write_varint(&mut payload, serverbound::EDIT_BOOK);
        write_varint(&mut payload, slot);
        write_varint(&mut payload, pages.len() as i32);
        for page in pages {
            write_string(&mut payload, page);
        }
        match title {
            Some(title) => {
                payload.push(1);
                write_string(&mut payload, title);
            }
            None => payload.push(0),
        }
        payload
    }

    #[test]
    fn decodes_edit_book_pages_and_an_optional_title() {
        let pages = ["一".to_owned(), String::new(), "c".to_owned()];
        assert_eq!(
            PlayRequest::decode(&edit_book_bytes(4, &pages, None)).unwrap(),
            PlayRequest::EditBook {
                slot: 4,
                pages: pages.to_vec(),
                title: None,
            }
        );
        assert_eq!(
            PlayRequest::decode(&edit_book_bytes(40, &pages, Some(" 标题 "))).unwrap(),
            PlayRequest::EditBook {
                slot: 40,
                pages: pages.to_vec(),
                title: Some(" 标题 ".to_owned()),
            }
        );
        // 槽位合不合法是处理时的事，解码照单全收，和官方一样。
        assert_eq!(
            PlayRequest::decode(&edit_book_bytes(-1, &[], None)).unwrap(),
            PlayRequest::EditBook {
                slot: -1,
                pages: Vec::new(),
                title: None,
            }
        );
    }

    #[test]
    fn edit_book_rejects_too_many_pages_or_too_long_text() {
        let hundred = vec![String::new(); MAX_PAGES];
        assert!(PlayRequest::decode(&edit_book_bytes(0, &hundred, None)).is_ok());

        let mut too_many = Vec::new();
        write_varint(&mut too_many, serverbound::EDIT_BOOK);
        write_varint(&mut too_many, 0);
        write_varint(&mut too_many, (MAX_PAGES + 1) as i32);
        assert_eq!(
            PlayRequest::decode(&too_many),
            Err(DecodeError::InvalidCount((MAX_PAGES + 1) as i32))
        );

        let page = "竹".repeat(PAGE_EDIT_LENGTH);
        assert!(PlayRequest::decode(&edit_book_bytes(0, &[page], None)).is_ok());
        let too_long = "竹".repeat(PAGE_EDIT_LENGTH + 1);
        assert_eq!(
            PlayRequest::decode(&edit_book_bytes(0, std::slice::from_ref(&too_long), None)),
            Err(DecodeError::StringTooLong {
                max_chars: PAGE_EDIT_LENGTH
            })
        );

        let title = "a".repeat(TITLE_MAX_LENGTH);
        assert!(PlayRequest::decode(&edit_book_bytes(0, &[], Some(&title))).is_ok());
        let title = "a".repeat(TITLE_MAX_LENGTH + 1);
        assert_eq!(
            PlayRequest::decode(&edit_book_bytes(0, &[], Some(&title))),
            Err(DecodeError::StringTooLong {
                max_chars: TITLE_MAX_LENGTH
            })
        );
    }

    #[test]
    fn edit_book_rejects_trailing_bytes() {
        let mut payload = edit_book_bytes(0, &["hi".to_owned()], None);
        payload.push(0);
        assert_eq!(
            PlayRequest::decode(&payload),
            Err(DecodeError::TrailingBytes(1))
        );
    }

    #[test]
    fn decoded_packets_reject_trailing_bytes() {
        assert_eq!(
            decode_body(serverbound::KEEP_ALIVE, "00 00 00 00 00 00 00 01 00"),
            Err(DecodeError::TrailingBytes(1))
        );
        assert_eq!(
            decode_body(serverbound::MOVE_PLAYER_STATUS_ONLY, "01 00"),
            Err(DecodeError::TrailingBytes(1))
        );
    }

    #[test]
    fn unknown_and_undecoded_packets_are_not_errors() {
        assert_eq!(
            decode_body(serverbound::CLIENT_TICK_END, ""),
            Ok(PlayRequest::Other(serverbound::CLIENT_TICK_END))
        );
        // 不调用 finish，所以内容是什么都行。
        //
        // `finish` is not called, so the body can be anything.
        assert_eq!(
            decode_body(serverbound::CHAT_SESSION_UPDATE, ""),
            Err(DecodeError::UnexpectedEnd)
        );
        assert_eq!(decode_body(0x7f, "01 02 03"), Ok(PlayRequest::Other(0x7f)));
    }

    #[test]
    fn spec_frames_of_undecoded_packets_are_not_errors() {
        assert_eq!(
            decode_frame("01 2c"),
            PlayRequest::Other(serverbound::PLAYER_LOADED)
        );
        assert_eq!(
            decode_frame("01 0d"),
            PlayRequest::Other(serverbound::CLIENT_TICK_END)
        );
    }

    #[test]
    fn decodes_signed_chat_command() {
        assert_eq!(
            decode_body(
                serverbound::CHAT_COMMAND_SIGNED,
                "06 73 61 79 20 68 69
                 00 00 01 8b cf e5 68 00
                 11 22 33 44 55 66 77 88
                 00
                 00 00 00 00 01"
            ),
            Ok(PlayRequest::ChatCommand {
                command: "say hi".to_owned(),
                signed: Some(SignedCommand {
                    time_millis: 0x0000_018b_cfe5_6800,
                    salt: 0x1122_3344_5566_7788,
                    arguments: Vec::new(),
                    last_seen: LastSeenUpdate::EMPTY,
                }),
            })
        );
    }

    #[test]
    fn signed_chat_command_keeps_argument_signatures() {
        let mut body = Vec::new();
        write_string(&mut body, "say hi");
        body.extend([0; 16]);
        body.push(1);
        write_string(&mut body, "message");
        body.extend([0xab; SIGNATURE_BYTES]);
        body.extend(hex("00 00 00 00 01"));
        assert_eq!(
            decode_body(serverbound::CHAT_COMMAND_SIGNED, &hex_text(&body)),
            Ok(PlayRequest::ChatCommand {
                command: "say hi".to_owned(),
                signed: Some(SignedCommand {
                    time_millis: 0,
                    salt: 0,
                    arguments: vec![ArgumentSignature {
                        name: "message".to_owned(),
                        signature: [0xab; SIGNATURE_BYTES],
                    }],
                    last_seen: LastSeenUpdate::EMPTY,
                }),
            })
        );
    }

    #[test]
    fn decodes_chat_ack() {
        assert_eq!(
            decode_body(serverbound::CHAT_ACK, "05"),
            Ok(PlayRequest::ChatAck { offset: 5 })
        );
    }

    #[test]
    fn decodes_set_beacon_optional_effects() {
        // 两个都空：00 00。
        assert_eq!(
            decode_body(serverbound::SET_BEACON, "00 00"),
            Ok(PlayRequest::SetBeacon {
                primary: None,
                secondary: None,
            })
        );
        // 主效果 SPEED(0)，副效果 REGENERATION(9)。
        assert_eq!(
            decode_body(serverbound::SET_BEACON, "01 00 01 09"),
            Ok(PlayRequest::SetBeacon {
                primary: Some(mob_effect::SPEED),
                secondary: Some(mob_effect::REGENERATION),
            })
        );
        // 越界效果 ID 报解码错误，不 panic。
        assert!(matches!(
            decode_body(serverbound::SET_BEACON, "01 7f 00"),
            Err(DecodeError::InvalidEnum(127))
        ));
        // 尾随字节报错。
        assert!(matches!(
            decode_body(serverbound::SET_BEACON, "00 00 01"),
            Err(DecodeError::TrailingBytes(1))
        ));
    }

    #[test]
    fn decodes_command_suggestion() {
        assert_eq!(
            decode_body(serverbound::COMMAND_SUGGESTION, "07 04 2f 74 69 6d"),
            Ok(PlayRequest::CommandSuggestion {
                id: 7,
                command: "/tim".to_owned()
            })
        );
    }

    /// 测试里把现成的字节写成 `decode_body` 要的十六进制文本。
    fn hex_text(bytes: &[u8]) -> String {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
