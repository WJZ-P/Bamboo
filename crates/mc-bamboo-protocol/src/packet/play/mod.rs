//! Play 状态：玩家已经在世界里。
//!
//! 按主题分成几个子模块，所有公开项都从这里导出。

mod advancement;
mod block;
mod border;
mod chat;
mod command;
mod custom_payload;
mod debug;
mod entity;
mod explosion;
mod gamerule;
mod map;
mod menu;
mod movement;
mod particle;
mod player_info;
mod query;
mod recipe;
mod request;
mod resource_pack;
mod scoreboard;
mod secure;
mod sound;
mod title;
mod waypoint;

pub use advancement::*;
pub use block::*;
pub use border::*;
pub use chat::*;
pub use command::*;
pub use custom_payload::*;
pub use debug::*;
pub use entity::*;
pub use explosion::*;
pub use gamerule::*;
pub use map::*;
pub use menu::*;
pub use movement::*;
pub use particle::*;
pub use player_info::*;
pub use query::*;
pub use recipe::*;
pub use request::*;
pub use resource_pack::*;
pub use scoreboard::*;
pub use secure::*;
pub use sound::*;
pub use title::*;
pub use waypoint::*;

use mc_bamboo_data::packets::play::clientbound;

use super::ClientboundPacket;
use mc_bamboo_core::{BlockPos, ChunkPos};

use crate::{
    codec::{
        write_bool, write_byte_array, write_f32, write_i32, write_i64, write_string, write_varint,
        write_varlong,
    },
    text::Component,
};

/// 游戏模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

/// 进入世界时发送的第一个数据包。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Login<'a> {
    pub entity_id: i32,
    /// 官方 `ClientboundLoginPacket.hardcore`，来自 `LevelData.isHardcore()`。
    ///
    /// Official `ClientboundLoginPacket.hardcore`, from `LevelData.isHardcore()`.
    pub hardcore: bool,
    pub dimensions: &'a [&'a str],
    pub max_players: i32,
    pub view_distance: i32,
    pub simulation_distance: i32,
    /// 登录与重生共用的玩家出生信息。
    /// Spawn information shared by login and respawn.
    pub info: CommonPlayerSpawnInfo<'a>,
    pub online_mode: bool,
    /// 官方 `ClientboundLoginPacket.enforcesSecureChat`。
    ///
    /// Official `ClientboundLoginPacket.enforcesSecureChat`.
    pub enforces_secure_chat: bool,
    /// 官方 `reducedDebugInfo`：`PlayerList.placeNewPlayer` 读 `REDUCED_DEBUG_INFO`。
    ///
    /// Official `reducedDebugInfo`: `PlayerList.placeNewPlayer` reads `REDUCED_DEBUG_INFO`.
    pub reduced_debug_info: bool,
    /// 官方 `showDeathScreen`：`PlayerList.placeNewPlayer` 读
    /// `IMMEDIATE_RESPAWN`，规则开着就不显示死亡界面（客户端收到
    /// `player_combat_kill` 后直接发 `PERFORM_RESPAWN`）。
    ///
    /// Official `showDeathScreen`: `PlayerList.placeNewPlayer` reads
    /// `IMMEDIATE_RESPAWN`; with the rule on the client skips the death
    /// screen and sends `PERFORM_RESPAWN` right after `player_combat_kill`.
    pub show_death_screen: bool,
    /// 官方 `doLimitedCrafting`：`PlayerList.placeNewPlayer` 读 `LIMITED_CRAFTING`。
    ///
    /// Official `doLimitedCrafting`: `PlayerList.placeNewPlayer` reads `LIMITED_CRAFTING`.
    pub do_limited_crafting: bool,
}

impl ClientboundPacket for Login<'_> {
    const ID: i32 = clientbound::LOGIN;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.entity_id.to_be_bytes());
        // 极限模式。
        // Hardcore.
        write_bool(out, self.hardcore);
        write_varint(out, self.dimensions.len() as i32);
        for dimension in self.dimensions {
            write_string(out, dimension);
        }
        write_varint(out, self.max_players);
        write_varint(out, self.view_distance);
        write_varint(out, self.simulation_distance);
        // 依次是：隐藏调试信息、显示死亡画面、限制合成。
        // Reduced debug info, show death screen, do limited crafting.
        write_bool(out, self.reduced_debug_info);
        write_bool(out, self.show_death_screen);
        write_bool(out, self.do_limited_crafting);

        self.info.write(out);
        write_bool(out, self.online_mode);
        // 强制安全聊天。官方 `enforcesSecureChat`，要正版验证、配置打开、而且公钥已经取到。
        //
        // Enforced secure chat. Official `enforcesSecureChat`: online mode, the config flag, and keys already fetched.
        write_bool(out, self.enforces_secure_chat);
    }
}

/// 同步等级、进度条和总经验，官方 `ClientboundSetExperiencePacket`。
///
/// Sends the level, progress bar and total experience, vanilla
/// `ClientboundSetExperiencePacket`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetExperience {
    pub experience_progress: f32,
    pub experience_level: i32,
    pub total_experience: i32,
}

impl ClientboundPacket for SetExperience {
    const ID: i32 = clientbound::SET_EXPERIENCE;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_f32(out, self.experience_progress);
        write_varint(out, self.experience_level);
        write_varint(out, self.total_experience);
    }
}

/// 同步玩家自己的血量、饥饿和饱和度，官方 `ClientboundSetHealthPacket`。
/// 只发给这名玩家；别的玩家看到的血量走 `set_entity_data` 的 `Health` 项。
///
/// Vanilla `ClientboundSetHealthPacket`. Only the player receives it; other
/// players see health through the `Health` item of `set_entity_data`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetHealth {
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
}

impl ClientboundPacket for SetHealth {
    const ID: i32 = clientbound::SET_HEALTH;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_f32(out, self.health);
        write_varint(out, self.food);
        write_f32(out, self.saturation);
    }
}

/// 玩家受伤动画，官方 `ClientboundHurtAnimationPacket`。
/// 发给正在跟踪这名玩家的人（包括自己），`yaw` 是相对玩家朝向的伤害方向。
///
/// Vanilla `ClientboundHurtAnimationPacket`. Sent to the trackers including
/// the player; `yaw` is the incoming direction relative to the player's yaw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HurtAnimation {
    pub entity_id: i32,
    pub yaw: f32,
}

impl ClientboundPacket for HurtAnimation {
    const ID: i32 = clientbound::HURT_ANIMATION;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.entity_id);
        write_f32(out, self.yaw);
    }
}

/// 存档卷剩余空间不足时给管理员的空包。
/// Empty notification to administrators when the world volume is low on space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LowDiskSpaceWarning;

impl ClientboundPacket for LowDiskSpaceWarning {
    const ID: i32 = clientbound::LOW_DISK_SPACE_WARNING;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// 进入战斗，官方 `ClientboundPlayerCombatEnterPacket`。没有包体，只发给玩家自己。
///
/// Vanilla `ClientboundPlayerCombatEnterPacket`: no body, only to the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerCombatEnter;

impl ClientboundPacket for PlayerCombatEnter {
    const ID: i32 = clientbound::PLAYER_COMBAT_ENTER;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// 离开战斗，官方 `ClientboundPlayerCombatEndPacket`。`duration` 是战斗经过的刻数。
///
/// Vanilla `ClientboundPlayerCombatEndPacket`: leaves combat; `duration` is
/// the number of ticks the combat lasted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerCombatEnd {
    pub duration: i32,
}

impl ClientboundPacket for PlayerCombatEnd {
    const ID: i32 = clientbound::PLAYER_COMBAT_END;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.duration);
    }
}

/// 死亡界面，官方 `ClientboundPlayerCombatKillPacket`。只发给死者自己。
///
/// Vanilla `ClientboundPlayerCombatKillPacket`: the death screen, sent to the
/// dead player only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerCombatKill<'a> {
    pub player_id: i32,
    pub message: &'a Component,
}

impl ClientboundPacket for PlayerCombatKill<'_> {
    const ID: i32 = clientbound::PLAYER_COMBAT_KILL;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.player_id);
        self.message.write(out);
    }
}

/// 重生时客户端要保留什么，官方 `ClientboundRespawnPacket.KEEP_*`。
pub mod respawn_keep {
    pub const ATTRIBUTE_MODIFIERS: u8 = 1;
    pub const ENTITY_DATA: u8 = 2;
    pub const ALL_DATA: u8 = ATTRIBUTE_MODIFIERS | ENTITY_DATA;
}

/// 登录包和重生包共用的出生信息。
/// Spawn information shared by the login and respawn packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommonPlayerSpawnInfo<'a> {
    pub dimension_type: i32,
    pub dimension: &'a str,
    pub hashed_seed: i64,
    pub game_mode: GameMode,
    /// `GameType.OPTIONAL_STREAM_CODEC`：0 表示没有，否则是 id+1。
    pub previous_game_mode: Option<GameMode>,
    pub is_debug: bool,
    pub is_flat: bool,
    /// `LastDeathLocation`，`GlobalPos` 的可选形式：0 或 1 + 维度 + 打包坐标。
    pub last_death: Option<(&'a str, BlockPos)>,
    pub portal_cooldown: i32,
    pub sea_level: i32,
}

impl CommonPlayerSpawnInfo<'_> {
    fn write(&self, out: &mut Vec<u8>) {
        write_varint(out, self.dimension_type);
        write_string(out, self.dimension);
        out.extend_from_slice(&self.hashed_seed.to_be_bytes());
        write_varint(out, self.game_mode as i32);
        // `OPTIONAL_STREAM_CODEC` 的「空」是 0，非空时写 id+1。
        match self.previous_game_mode {
            Some(mode) => write_varint(out, i32::from(mode as u8) + 1),
            None => write_varint(out, 0),
        }
        write_bool(out, self.is_debug);
        write_bool(out, self.is_flat);
        match self.last_death {
            Some((dimension, pos)) => {
                write_bool(out, true);
                write_string(out, dimension);
                out.extend_from_slice(&pos.pack().to_be_bytes());
            }
            None => write_bool(out, false),
        }
        write_varint(out, self.portal_cooldown);
        write_varint(out, self.sea_level);
    }
}

/// 重生，官方 `ClientboundRespawnPacket`。`data_to_keep` 见 [`respawn_keep`]。
///
/// Vanilla `ClientboundRespawnPacket`; `data_to_keep` uses [`respawn_keep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Respawn<'a> {
    pub info: CommonPlayerSpawnInfo<'a>,
    pub data_to_keep: u8,
}

impl ClientboundPacket for Respawn<'_> {
    const ID: i32 = clientbound::RESPAWN;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.info.write(out);
        out.push(self.data_to_keep);
    }
}

/// 同步世界难度，官方 `ClientboundChangeDifficultyPacket`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangeDifficulty {
    /// `Difficulty.getId()`。
    pub difficulty: u8,
    pub locked: bool,
}

impl ClientboundPacket for ChangeDifficulty {
    const ID: i32 = clientbound::CHANGE_DIFFICULTY;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.push(self.difficulty);
        write_bool(out, self.locked);
    }
}

/// 同步世界出生点，官方 `ClientboundSetDefaultSpawnPositionPacket`。
///
/// 包体是 `LevelData.RespawnData`：`GlobalPos`（维度标识符 + 打包的方块坐标）
/// 加上水平角、俯仰角两个 Float。Bamboo 只有一个维度。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetDefaultSpawnPosition {
    pub dimension: &'static str,
    pub pos: BlockPos,
    pub yaw: f32,
    pub pitch: f32,
}

impl ClientboundPacket for SetDefaultSpawnPosition {
    const ID: i32 = clientbound::SET_DEFAULT_SPAWN_POSITION;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_string(out, self.dimension);
        out.extend_from_slice(&self.pos.pack().to_be_bytes());
        write_f32(out, self.yaw);
        write_f32(out, self.pitch);
    }
}

/// 玩家能力，创造模式靠它才能飞行。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerAbilities {
    pub invulnerable: bool,
    pub flying: bool,
    pub can_fly: bool,
    pub instant_build: bool,
    pub flying_speed: f32,
    pub walking_speed: f32,
}

impl ClientboundPacket for PlayerAbilities {
    const ID: i32 = clientbound::PLAYER_ABILITIES;

    fn write_body(&self, out: &mut Vec<u8>) {
        let flags = u8::from(self.invulnerable)
            | u8::from(self.flying) << 1
            | u8::from(self.can_fly) << 2
            | u8::from(self.instant_build) << 3;
        out.push(flags);
        out.extend_from_slice(&self.flying_speed.to_be_bytes());
        out.extend_from_slice(&self.walking_speed.to_be_bytes());
    }
}

/// 位置包的相对标志位，官方 `net.minecraft.world.entity.Relative`。
///
/// 相对字段在包里传的是差值，客户端加上自己当前的值。
///
/// Relative flags from official `net.minecraft.world.entity.Relative`.
/// A flagged field is a delta; the client adds its current value.
pub mod relative {
    pub const X: i32 = 0x01;
    pub const Y: i32 = 0x02;
    pub const Z: i32 = 0x04;
    pub const Y_ROT: i32 = 0x08;
    pub const X_ROT: i32 = 0x10;
    pub const DELTA_X: i32 = 0x20;
    pub const DELTA_Y: i32 = 0x40;
    pub const DELTA_Z: i32 = 0x80;
    /// 速度随朝向旋转。 / Rotate velocity with the rotation change.
    pub const ROTATE_DELTA: i32 = 0x100;
    /// `Relative.ALL` 用于保留动量与朝向的相对传送。
    /// `Relative.ALL` for relative teleports preserving momentum and rotation.
    pub const ALL: i32 = X | Y | Z | Y_ROT | X_ROT | DELTA_X | DELTA_Y | DELTA_Z | ROTATE_DELTA;
}

/// 把玩家传送到一个位置，客户端要用 [`PlayRequest::AcceptTeleportation`] 确认。
///
/// Teleports the player. The client confirms with [`PlayRequest::AcceptTeleportation`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerPosition {
    pub teleport_id: i32,
    /// 坐标。`relative` 里标了的轴是差值，没标的是绝对值。
    ///
    /// Coordinates. Axes set in `relative` are deltas; the others are absolute.
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
    /// 哪些字段是相对值，见 [`relative`]。
    ///
    /// Which fields are relative. See [`relative`].
    pub relative: i32,
}

impl ClientboundPacket for PlayerPosition {
    const ID: i32 = clientbound::PLAYER_POSITION;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.teleport_id);
        for coordinate in [self.x, self.y, self.z] {
            out.extend_from_slice(&coordinate.to_be_bytes());
        }
        // 速度。
        out.extend_from_slice(&[0; 24]);
        out.extend_from_slice(&self.yaw.to_be_bytes());
        out.extend_from_slice(&self.pitch.to_be_bytes());
        out.extend_from_slice(&self.relative.to_be_bytes());
    }
}

/// 官方 `ClientboundPlayerRotationPacket`：`Entity.forceSetRotation`（`/rotate`）改玩家朝向。
/// 标了相对的角是增量。
///
/// Official `ClientboundPlayerRotationPacket`: `Entity.forceSetRotation` (`/rotate`) turns
/// the player. A relative angle is a delta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerRotation {
    pub yaw: f32,
    pub relative_yaw: bool,
    pub pitch: f32,
    pub relative_pitch: bool,
}

impl ClientboundPacket for PlayerRotation {
    const ID: i32 = clientbound::PLAYER_ROTATION;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_f32(out, self.yaw);
        write_bool(out, self.relative_yaw);
        write_f32(out, self.pitch);
        write_bool(out, self.relative_pitch);
    }
}

/// 官方 `ClientboundSetCameraPacket`：客户端的镜头附到这个实体上（旁观者附身，`/spectate`）；
/// 实体是玩家自己时回到自己身上。
///
/// Official `ClientboundSetCameraPacket`: the client's camera attaches to this entity (a
/// spectator possessing it, `/spectate`); the player's own id brings it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetCamera {
    pub entity_id: i32,
}

impl ClientboundPacket for SetCamera {
    const ID: i32 = clientbound::SET_CAMERA;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.entity_id);
    }
}

/// 官方 `EntityAnchorArgument.Anchor`，按枚举序号上线。
///
/// Official `EntityAnchorArgument.Anchor`, sent by ordinal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookAnchor {
    Feet = 0,
    Eyes = 1,
}

/// 官方 `ClientboundPlayerLookAtPacket`：让玩家从自己的 `from` 锚点看向一点；看实体时另带
/// 实体 ID 和它身上的锚点，坐标是服务端按那个锚点算好的位置。
///
/// Official `ClientboundPlayerLookAtPacket`: the player looks from its own `from` anchor at a
/// point; when looking at an entity the entity id and its anchor follow, and the
/// coordinates are the position the server computed from that anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerLookAt {
    pub from: LookAnchor,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub entity: Option<(i32, LookAnchor)>,
}

impl ClientboundPacket for PlayerLookAt {
    const ID: i32 = clientbound::PLAYER_LOOK_AT;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.from as i32);
        for coordinate in [self.x, self.y, self.z] {
            out.extend_from_slice(&coordinate.to_be_bytes());
        }
        write_bool(out, self.entity.is_some());
        if let Some((entity, anchor)) = self.entity {
            write_varint(out, entity);
            write_varint(out, anchor as i32);
        }
    }
}

/// `ClockNetworkState` 的一项：注册名对应的 `totalTicks` / `partialTick` / `rate`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockState {
    pub clock: i32,
    pub ticks: i64,
    pub partial: f32,
    pub rate: f32,
}

/// 当前每秒刻数和冻结标记。
/// The current tick rate and frozen flag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickingState {
    pub rate: f32,
    pub frozen: bool,
}

impl ClientboundPacket for TickingState {
    const ID: i32 = clientbound::TICKING_STATE;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.rate.to_be_bytes());
        out.push(u8::from(self.frozen));
    }
}

/// 冻结期间还要执行多少刻。
/// Remaining ticks to run while frozen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickingStep(pub i32);

impl ClientboundPacket for TickingStep {
    const ID: i32 = clientbound::TICKING_STEP;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0);
    }
}

/// 同步时间。26.x 起包里带一张「时钟 → 状态」的表；官方登录时发全部时钟，
/// `/time` 只发被改的那一个，每 20 刻的周期同步发空表（只带 `gameTime`）。
///
/// Syncs time. Since 26.x the packet carries a map of clock states: login
/// sends all clocks, `/time` sends only the changed one, and the 20-tick
/// periodic sync sends an empty map with only `gameTime`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetTime<'a> {
    pub game_time: i64,
    pub clocks: &'a [ClockState],
}

impl ClientboundPacket for SetTime<'_> {
    const ID: i32 = clientbound::SET_TIME;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.game_time.to_be_bytes());
        write_varint(out, self.clocks.len() as i32);
        for clock in self.clocks {
            write_varint(out, clock.clock);
            write_varlong(out, clock.ticks);
            out.extend_from_slice(&clock.partial.to_be_bytes());
            out.extend_from_slice(&clock.rate.to_be_bytes());
        }
    }
}

/// Play 阶段的 `update_tags`（官方 `ClientboundUpdateTagsPacket`，`PlayerList.reloadResources`
/// 在 `/reload` 之后发给所有人）。包体和配置阶段那一个相同，只是包号不同。
///
/// The play-phase `update_tags` (official `ClientboundUpdateTagsPacket`, sent to everyone
/// by `PlayerList.reloadResources` after a `/reload`). Same body as the configuration
/// one, different packet id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateTags<'a> {
    pub groups: &'a [mc_bamboo_data::TagGroup],
}

impl ClientboundPacket for UpdateTags<'_> {
    const ID: i32 = clientbound::UPDATE_TAGS;

    fn write_body(&self, out: &mut Vec<u8>) {
        crate::packet::configuration::UpdateTags {
            groups: self.groups,
        }
        .write_body(out);
    }
}

/// 通知客户端开始等待区块，客户端收到后才会结束加载画面的流程。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelChunksLoadStart;

impl ClientboundPacket for LevelChunksLoadStart {
    const ID: i32 = clientbound::GAME_EVENT;

    fn write_body(&self, out: &mut Vec<u8>) {
        const LEVEL_CHUNKS_LOAD_START: u8 = 13;
        out.push(LEVEL_CHUNKS_LOAD_START);
        out.extend_from_slice(&0f32.to_be_bytes());
    }
}

/// 通用的游戏事件。和 [`LevelChunksLoadStart`] 共用 `game_event` 这个包号。
///
/// A generic game event. Shares the `game_event` packet id with [`LevelChunksLoadStart`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameEvent {
    pub event: u8,
    pub param: f32,
}

impl GameEvent {
    /// 开始下雨，参数固定是 0。
    pub const START_RAINING: u8 = 1;
    /// 停止下雨，参数固定是 0。
    pub const STOP_RAINING: u8 = 2;
    /// 玩家自己的游戏模式变了，参数是新模式。
    ///
    /// The player's own game mode changed. The parameter is the new mode.
    pub const CHANGE_GAME_MODE: u8 = 3;
    /// 播放终末之诗和片尾，官方 `WIN_GAME`（`ServerPlayer.showEndCredits` 发参数 0）。
    ///
    /// Show the end poem and credits, vanilla `WIN_GAME`
    /// (`ServerPlayer.showEndCredits` sends parameter 0).
    pub const WIN_GAME: u8 = 4;
    /// 雨强度变化，参数是 0 到 1。
    pub const RAIN_LEVEL_CHANGE: u8 = 7;
    /// 雷暴强度变化，参数是 0 到 1。
    pub const THUNDER_LEVEL_CHANGE: u8 = 8;
    /// 玩家碰到膨胀的河豚，官方 `PUFFER_FISH_STING`：客户端播蜇刺声。
    ///
    /// The player touched an inflated pufferfish, vanilla `PUFFER_FISH_STING`; the
    /// client plays the sting sound.
    pub const PUFFER_FISH_STING: u8 = 9;
    /// `ElderGuardian` 的诅咒效果，官方 `GUARDIAN_ELDER_EFFECT`：参数是静音时
    /// 0、否则 1。
    ///
    /// The elder guardian's curse, vanilla `GUARDIAN_ELDER_EFFECT`: parameter 0 when
    /// silent, 1 otherwise.
    pub const GUARDIAN_ELDER_EFFECT: u8 = 10;
    /// 客户端收到后才结束加载画面。
    pub const LEVEL_CHUNKS_LOAD_START: u8 = 13;
    /// 重生点方块失效，官方 `NO_RESPAWN_BLOCK_AVAILABLE`。
    pub const NO_RESPAWN_BLOCK_AVAILABLE: u8 = 0;
    /// `immediate_respawn` 规则变了，参数是 1 / 0。官方
    /// `MinecraftServer.onGameRuleChanged` 发给全部玩家。
    ///
    /// The `immediate_respawn` rule changed, with 1 / 0 as the parameter.
    /// Vanilla `MinecraftServer.onGameRuleChanged` broadcasts it to everyone.
    pub const IMMEDIATE_RESPAWN: u8 = 11;
    /// `limited_crafting` 规则变了，参数是 1 / 0。
    /// The `limited_crafting` rule changed, with 1 / 0 as the parameter.
    pub const LIMITED_CRAFTING: u8 = 12;
}

impl ClientboundPacket for GameEvent {
    const ID: i32 = clientbound::GAME_EVENT;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.push(self.event);
        out.extend_from_slice(&self.param.to_be_bytes());
    }
}

/// 服务端视距。 / Server view distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetChunkCacheRadius(pub i32);
impl ClientboundPacket for SetChunkCacheRadius {
    const ID: i32 = clientbound::SET_CHUNK_CACHE_RADIUS;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0);
    }
}

/// 服务端模拟距离。 / Server simulation distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetSimulationDistance(pub i32);
impl ClientboundPacket for SetSimulationDistance {
    const ID: i32 = clientbound::SET_SIMULATION_DISTANCE;
    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0);
    }
}

/// 告诉客户端以哪个区块为中心加载。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetChunkCacheCenter {
    pub x: i32,
    pub z: i32,
}

impl ClientboundPacket for SetChunkCacheCenter {
    const ID: i32 = clientbound::SET_CHUNK_CACHE_CENTER;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.x);
        write_varint(out, self.z);
    }
}

/// 让客户端卸载一个区块。这个包不走批次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgetLevelChunk {
    pub x: i32,
    pub z: i32,
}

impl ClientboundPacket for ForgetLevelChunk {
    const ID: i32 = clientbound::FORGET_LEVEL_CHUNK;

    fn write_body(&self, out: &mut Vec<u8>) {
        // 线上是一个 Long，低 32 位是 x，所以大端写出来 z 在前。
        write_i32(out, self.z);
        write_i32(out, self.x);
    }
}

/// 一批区块开始。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkBatchStart;

impl ClientboundPacket for ChunkBatchStart {
    const ID: i32 = clientbound::CHUNK_BATCH_START;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// 一批区块结束，客户端据此计算合适的发送速度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkBatchFinished {
    pub batch_size: i32,
}

impl ClientboundPacket for ChunkBatchFinished {
    const ID: i32 = clientbound::CHUNK_BATCH_FINISHED;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.batch_size);
    }
}

/// 一个区块。`body` 是 [`super::chunk::encode_chunk_body`] 的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelChunkWithLight<'a> {
    pub x: i32,
    pub z: i32,
    pub body: &'a [u8],
}

impl ClientboundPacket for LevelChunkWithLight<'_> {
    const ID: i32 = clientbound::LEVEL_CHUNK_WITH_LIGHT;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.x.to_be_bytes());
        out.extend_from_slice(&self.z.to_be_bytes());
        out.extend_from_slice(self.body);
    }
}

/// 单列的群系数据，按区块段从低到高连接调色板容器。
///
/// One chunk's biome palette containers, ordered from lowest to highest section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkBiomeData<'a> {
    pub pos: ChunkPos,
    pub data: &'a [u8],
}

/// 更新客户端已跟踪区块的群系。
///
/// Update biomes in chunks the client already tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunksBiomes<'a> {
    pub chunks: &'a [ChunkBiomeData<'a>],
}

impl ClientboundPacket for ChunksBiomes<'_> {
    const ID: i32 = clientbound::CHUNKS_BIOMES;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.chunks.len() as i32);
        for chunk in self.chunks {
            let pos = (i64::from(chunk.pos.z) << 32) | i64::from(chunk.pos.x as u32);
            write_i64(out, pos);
            write_byte_array(out, chunk.data);
        }
    }
}

/// 心跳。客户端要在时限内原样发回这个数字，否则会被断开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepAlive {
    pub id: i64,
}

impl ClientboundPacket for KeepAlive {
    const ID: i32 = clientbound::KEEP_ALIVE;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.id.to_be_bytes());
    }
}

/// 对 [`PlayRequest::PingRequest`] 的回应，`time` 原样返回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PongResponse {
    pub time: i64,
}

impl ClientboundPacket for PongResponse {
    const ID: i32 = clientbound::PONG_RESPONSE;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_i64(out, self.time);
    }
}

/// 在 Play 状态断开连接。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Disconnect<'a> {
    pub reason: &'a Component,
}

impl ClientboundPacket for Disconnect<'_> {
    const ID: i32 = clientbound::DISCONNECT;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.reason.write(out);
    }
}

/// 一组数据包的分隔符。两个分隔符之间的包在客户端主线程的同一个任务里处理。
///
/// 漏掉第二个分隔符时，后面的包全部被吞掉，所以要把两个分隔符和内容一次放进发送队列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundleDelimiter;

impl ClientboundPacket for BundleDelimiter {
    const ID: i32 = clientbound::BUNDLE_DELIMITER;

    fn write_body(&self, _out: &mut Vec<u8>) {}
}

/// `ClientboundAwardStatsPacket`：有变更的统计累计值，每项是
/// `(stat_type 注册表 ID, 条目在该类型注册表里的 ID, 累计值)`，三个都是 VarInt。
/// 官方发的是哈希映射，条目顺序不定，客户端也按映射应用。
///
/// `ClientboundAwardStatsPacket`: changed cumulative stats, each as `(stat_type registry
/// id, entry id in that type's registry, cumulative value)`, all VarInts. Official sends
/// a hash map in unspecified order and the client applies it as a map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AwardStats<'a> {
    pub stats: &'a [(i32, i32, i32)],
}

impl ClientboundPacket for AwardStats<'_> {
    const ID: i32 = clientbound::AWARD_STATS;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.stats.len() as i32);
        for &(kind, entry, value) in self.stats {
            write_varint(out, kind);
            write_varint(out, entry);
            write_varint(out, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::{body, frame, hex};

    /// `ClientboundSetCameraPacket.write`：只有一个 VarInt 实体 ID。
    #[test]
    fn set_camera_writes_the_entity_id() {
        assert_eq!(body(&SetCamera { entity_id: 300 }), [0xac, 0x02]);
    }

    /// `ClientboundPlayerRotationPacket.STREAM_CODEC`：float、bool、float、bool。
    #[test]
    fn player_rotation_writes_two_angles_with_their_relative_flags() {
        let packet = PlayerRotation {
            yaw: 90.0,
            relative_yaw: true,
            pitch: -45.5,
            relative_pitch: false,
        };
        let mut expected = 90.0_f32.to_be_bytes().to_vec();
        expected.push(1);
        expected.extend_from_slice(&(-45.5_f32).to_be_bytes());
        expected.push(0);
        assert_eq!(body(&packet), expected);
    }

    /// `ClientboundPlayerLookAtPacket.write`：起点锚点、三个 double、看不看实体；看实体时
    /// 再写实体 ID 和终点锚点。
    #[test]
    fn player_look_at_writes_the_entity_part_only_when_looking_at_one() {
        let point = PlayerLookAt {
            from: LookAnchor::Eyes,
            x: 1.5,
            y: -60.0,
            z: 2.25,
            entity: None,
        };
        let mut expected = vec![1];
        for value in [1.5_f64, -60.0, 2.25] {
            expected.extend_from_slice(&value.to_be_bytes());
        }
        expected.push(0);
        assert_eq!(body(&point), expected);
        let at_entity = PlayerLookAt {
            entity: Some((300, LookAnchor::Feet)),
            from: LookAnchor::Feet,
            ..point
        };
        let mut expected = vec![0];
        for value in [1.5_f64, -60.0, 2.25] {
            expected.extend_from_slice(&value.to_be_bytes());
        }
        expected.extend_from_slice(&[1, 0xac, 0x02, 0]);
        assert_eq!(body(&at_entity), expected);
    }

    /// 26.3 的 `set_time` 是一张时钟表：空表是周期同步，两项是进服整表。
    #[test]
    fn set_time_writes_the_official_clock_map() {
        let empty = SetTime {
            game_time: 41,
            clocks: &[],
        };
        let mut expected = 41_i64.to_be_bytes().to_vec();
        expected.push(0);
        assert_eq!(body(&empty), expected);

        let clocks = [
            ClockState {
                clock: 0,
                ticks: 18_000,
                partial: 0.0,
                rate: 1.0,
            },
            ClockState {
                clock: 1,
                ticks: 18_000,
                partial: 0.5,
                rate: 0.0,
            },
        ];
        let full = SetTime {
            game_time: 42,
            clocks: &clocks,
        };
        let mut expected = 42_i64.to_be_bytes().to_vec();
        expected.push(2);
        expected.push(0);
        // `ClockNetworkState.totalTicks` 是 VarLong，18000 = 0xd0 0x8c 0x01。
        expected.extend_from_slice(&[0xd0, 0x8c, 0x01]);
        expected.extend_from_slice(&0.0_f32.to_be_bytes());
        expected.extend_from_slice(&1.0_f32.to_be_bytes());
        expected.push(1);
        expected.extend_from_slice(&[0xd0, 0x8c, 0x01]);
        expected.extend_from_slice(&0.5_f32.to_be_bytes());
        expected.extend_from_slice(&0.0_f32.to_be_bytes());
        assert_eq!(body(&full), expected);
    }

    #[test]
    fn packet_ids_match_the_specs() {
        let ids = [
            (BundleDelimiter::ID, 0),
            (AddEntity::ID, 1),
            (AwardStats::ID, 3),
            (BlockChangedAck::ID, 4),
            (BlockEntityData::ID, 6),
            (BlockEvent::ID, 7),
            (BlockUpdate::ID, 8),
            (AddTransientBlock::ID, 37),
            (CommandSuggestions::ID, 15),
            (CommandTree::ID, 16),
            (ContainerClose::ID, 17),
            (ContainerSetContent::ID, 18),
            (ContainerSetData::ID, 19),
            (ContainerSetSlot::ID, 20),
            (DisguisedChat::ID, 33),
            (EntityEvent::ID, 34),
            (EntityPositionSync::ID, 35),
            (AddTransientBlock::ID, 37),
            (ForgetLevelChunk::ID, 38),
            (LevelEvent::ID, 47),
            (MoveEntityPos::ID, 54),
            (MoveEntityPosRot::ID, 55),
            (MoveEntityRot::ID, 57),
            (OpenBook::ID, 59),
            (OpenScreen::ID, 60),
            (OpenSignEditor::ID, 61),
            (SetSimulationDistance::ID, 113),
            (GameTestHighlightPos::ID, 41),
            (PongResponse::ID, 63),
            (PlayerInfoRemove::ID, 70),
            (PlayerInfoUpdate::ID, 71),
            (RemoveEntities::ID, 78),
            (RotateHead::ID, 85),
            (SectionBlocksUpdate::ID, 86),
            (SetCursorItem::ID, 98),
            (SetEntityData::ID, 101),
            (SetEntityLink::ID, 102),
            (SetEquipment::ID, 104),
            (SetExperience::ID, 105),
            (SetHealth::ID, 106),
            (SetHeldSlot::ID, 107),
            (HurtAnimation::ID, 43),
            (PlayerCombatEnter::ID, 68),
            (PlayerCombatEnd::ID, 67),
            (PlayerCombatKill::ID, 69),
            (Respawn::ID, 84),
            (SwingAnimation::ID, 123),
            (SystemChat::ID, 124),
            (UpdateAttributes::ID, 134),
        ];
        for (actual, expected) in ids {
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn health_packets_match_the_official_layout() {
        assert_eq!(
            body(&SetHealth {
                health: 17.5,
                food: 20,
                saturation: 5.0,
            }),
            hex("41 8c 00 00 14 40 a0 00 00")
        );
        assert_eq!(
            body(&HurtAnimation {
                entity_id: 7,
                yaw: 90.0,
            }),
            hex("07 42 b4 00 00")
        );
    }

    #[test]
    fn set_experience_matches_official_layout() {
        // 进度是 Float，等级和总经验是两个 VarInt（官方构造函数的参数顺序不同）。
        // Progress is a Float; level and total are two VarInts (the official
        // constructor takes them in the opposite order).
        assert_eq!(
            body(&SetExperience {
                experience_progress: 0.5,
                experience_level: 30,
                total_experience: 300,
            }),
            hex("3f 00 00 00 1e ac 02")
        );
        assert_eq!(
            body(&SetExperience {
                experience_progress: -0.0,
                experience_level: -1,
                total_experience: i32::MAX,
            }),
            hex("80 00 00 00 ff ff ff ff 0f ff ff ff ff 07")
        );
    }

    #[test]
    fn packs_ability_flags() {
        let abilities = PlayerAbilities {
            invulnerable: true,
            flying: false,
            can_fly: true,
            instant_build: true,
            flying_speed: 0.05,
            walking_speed: 0.1,
        };
        let mut body = Vec::new();
        abilities.write_body(&mut body);
        assert_eq!(body[0], 0b1101);
        assert_eq!(body.len(), 9);
    }

    #[test]
    fn position_has_a_fixed_layout() {
        let position = PlayerPosition {
            teleport_id: 1,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            relative: 0,
        };
        let mut body = Vec::new();
        position.write_body(&mut body);
        // ID、三个坐标、三个速度、两个角度、相对标志。
        assert_eq!(body.len(), 1 + 24 + 24 + 8 + 4);
    }

    #[test]
    fn position_frame_matches_official_bytes() {
        let position = PlayerPosition {
            teleport_id: 1,
            x: 8.5,
            y: -60.0,
            z: 8.5,
            yaw: 0.0,
            pitch: 0.0,
            relative: 0,
        };
        assert_eq!(
            frame(&position),
            hex("3e 49 01
                 40 21 00 00 00 00 00 00  c0 4e 00 00 00 00 00 00  40 21 00 00 00 00 00 00
                 00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00  00 00 00 00 00 00 00 00
                 00 00 00 00  00 00 00 00
                 00 00 00 00")
        );
    }

    #[test]
    fn level_chunks_load_start_matches_official_bytes() {
        assert_eq!(
            frame(&TickingState {
                rate: 20.0,
                frozen: true
            }),
            hex("07 82 01 41 a0 00 00 01")
        );
        assert_eq!(frame(&TickingStep(300)), hex("04 83 01 ac 02"));
        assert_eq!(frame(&LevelChunksLoadStart), hex("06 27 0d 00 00 00 00"));
    }

    #[test]
    fn difficulty_and_spawn_packets_match_official_layout() {
        assert_eq!(
            body(&ChangeDifficulty {
                difficulty: 2,
                locked: true,
            }),
            hex("02 01")
        );
        let spawn = SetDefaultSpawnPosition {
            dimension: "minecraft:overworld",
            pos: BlockPos::new(8, -60, 8),
            yaw: 0.0,
            pitch: 0.0,
        };
        // `docs/chat-join.md` 8.3 里官方 codec 写出的 body。
        assert_eq!(
            body(&spawn),
            hex("13 6d 69 6e 65 63 72 61 66 74 3a 6f 76 65 72 77 6f 72 6c 64
                 00 00 02 00 00 00 8f c4
                 00 00 00 00
                 00 00 00 00")
        );
    }

    #[test]
    fn change_game_mode_and_entity_event_match_official_layout() {
        assert_eq!(
            frame(&GameEvent {
                event: GameEvent::CHANGE_GAME_MODE,
                param: 0.0,
            }),
            hex("06 27 03 00 00 00 00")
        );
        assert_eq!(
            frame(&EntityEvent {
                entity_id: 7,
                event: 47
            }),
            hex("06 22 00 00 00 07 2f")
        );
    }

    #[test]
    fn disconnect_reason_is_an_nbt_string() {
        let reason = Component::text("hi");
        assert_eq!(body(&Disconnect { reason: &reason }), [8, 0, 2, b'h', b'i']);
    }

    #[test]
    fn management_distance_updates_use_varints() {
        assert_eq!(frame(&SetChunkCacheRadius(10)), hex("02 61 0a"));
        assert_eq!(frame(&SetSimulationDistance(128)), hex("03 71 80 01"));
    }

    #[test]
    fn set_chunk_cache_center_matches_official_bytes() {
        assert_eq!(
            frame(&SetChunkCacheCenter { x: 1, z: 0 }),
            hex("03 60 01 00")
        );
        assert_eq!(
            frame(&SetChunkCacheCenter { x: -1, z: 300 }),
            hex("08 60 ff ff ff ff 0f ac 02")
        );
    }

    #[test]
    fn forget_level_chunk_writes_z_first() {
        assert_eq!(
            frame(&ForgetLevelChunk { x: -3, z: 5 }),
            hex("09 26 00 00 00 05 ff ff ff fd")
        );
        assert_eq!(
            frame(&ForgetLevelChunk { x: -3, z: -3 }),
            hex("09 26 ff ff ff fd ff ff ff fd")
        );
    }

    #[test]
    fn chunk_batch_frames_match_official_bytes() {
        assert_eq!(frame(&ChunkBatchStart), hex("01 0c"));
        assert_eq!(
            frame(&ChunkBatchFinished { batch_size: 9 }),
            hex("02 0b 09")
        );
        assert_eq!(
            frame(&ChunkBatchFinished { batch_size: 300 }),
            hex("03 0b ac 02")
        );
    }

    #[test]
    fn pong_response_echoes_the_time() {
        let packet = PongResponse {
            time: 0x0000_018b_cfe5_6800,
        };
        assert_eq!(body(&packet), hex("00 00 01 8b cf e5 68 00"));
    }

    #[test]
    fn bundle_delimiter_is_an_empty_packet() {
        assert_eq!(frame(&BundleDelimiter), hex("01 00"));
    }

    #[test]
    fn award_stats_is_an_empty_list() {
        assert_eq!(body(&AwardStats { stats: &[] }), hex("00"));
    }

    /// `minecraft:custom` 是 stat_type 8，`minecraft:damage_dealt` 是 custom_stat 25。
    /// 带一个物品使用统计时前面先发 `minecraft:used`（2）。
    ///
    /// `minecraft:custom` is stat_type 8 and `minecraft:damage_dealt` is
    /// custom_stat 25; a dirty item-use stat (type 2) is written before it.
    #[test]
    fn award_stats_encodes_the_damage_dealt_custom_stat() {
        let packet = AwardStats {
            stats: &[(2, 7, 3), (8, 25, 42)],
        };
        assert_eq!(body(&packet), hex("02 02 07 03 08 19 2a"));
    }

    /// 自定义统计（村民交谈 37 / 交易 38）跟在 `damage_dealt` 后面，各占三项。
    #[test]
    fn award_stats_encodes_extra_custom_stats() {
        let packet = AwardStats {
            stats: &[(8, 37, 2), (8, 38, 1)],
        };
        assert_eq!(body(&packet), hex("02 08 25 02 08 26 01"));
    }
}
