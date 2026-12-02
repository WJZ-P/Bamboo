//! 末地的龙战：官方 `EnderDragonFight`（多维度设计稿 8.3，第 1 期，不含龙本体）。
//!
//! 一份龙战跟着末地走：存档在末地 `data/` 下的 `ender_dragon_fight.dat`（[`DragonFight::to_tag`] /
//! [`DragonFight::from_tag`]，照官方 `EnderDragonFight.CODEC`），开服时读回或新建（`init` 用世界种子
//! 洗 20 个折跃门的顺序）。运行时由拥有末地 (0, 0) 区块的岛持有（`Region::dragon_fight`），没有这样的
//! 岛时主控替它存着（见 `world/dragon_fight.rs`）。
//!
//! 状态机只通过 [`FightLevel`] 看世界：游戏层的岛实现一份，对拍的假世界实现一份。官方每刻的顺序见
//! [`DragonFight::tick`]。做了的：血条（192 格内的活玩家）、`DRAGON` 票、`scanState`（找出口门、找
//! 活着的龙）、每 100 刻数水晶、出口门（`EndPodiumFeature`）和折跃门（`EndGatewayFeature`）的放置、
//! `setDragonKilled`、`updateDragon`、`onCrystalDestroyed`、`resetSpikeCrystals`，以及重生龙
//! （第 3 期）：`tryRespawn`（出口门四边各一颗水晶）、`respawnDragon`（拆掉出口门再放未激活的）、
//! `DragonRespawnStage` 的五个阶段（光束、3001 世界事件、逐根炸掉柱顶再重放柱子、最后炸掉重生水晶
//! 生成新龙）。
//!
//! The end's dragon fight, vanilla `EnderDragonFight` (dimension design 8.3,
//! phase 1, without the dragon itself). Saved as `ender_dragon_fight.dat` in
//! the end's `data/`; held at run time by the island that owns the end's
//! chunk (0, 0), or by the master when no island does. The state machine
//! sees the world only through [`FightLevel`].

pub mod pattern;
pub mod podium;
pub(crate) mod region_level;

use std::collections::BTreeSet;

use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    packet::play::{BossAction, BossEvent},
    text::Component,
};
use mc_bamboo_world::chunk::HeightmapKind;
use tracing::{debug, info};
use uuid::Uuid;

use crate::{inbound::PlayerId, links::encode_frames};

/// `TIME_BETWEEN_PLAYER_SCANS`。
pub const TIME_BETWEEN_PLAYER_SCANS: i32 = 20;
/// `TIME_BETWEEN_CRYSTAL_SCANS`。
pub const TIME_BETWEEN_CRYSTAL_SCANS: i32 = 100;
/// `MAX_TICKS_BEFORE_DRAGON_RESPAWN`。
pub const MAX_TICKS_BEFORE_DRAGON_RESPAWN: i32 = 1200;
/// `ARENA_SIZE_CHUNKS`。
pub const ARENA_SIZE_CHUNKS: i32 = 8;
/// `ARENA_TICKET_LEVEL`：`DRAGON` 票的半径。
pub const ARENA_TICKET_LEVEL: i32 = 9;
/// `GATEWAY_COUNT`。
pub const GATEWAY_COUNT: i32 = 20;
/// `GATEWAY_DISTANCE`。
pub const GATEWAY_DISTANCE: i32 = 96;
/// `DRAGON_SPAWN_Y`。
pub const DRAGON_SPAWN_Y: i32 = 128;
/// 血条可见的范围：`EntitySelector.withinDistance(..., 192)`。
pub const PLAYER_RANGE: f64 = 192.0;
/// `spawnNewGateway` 放折跃门的高度。
pub const GATEWAY_Y: i32 = 75;
/// `spawnNewGateway` 的世界事件（`END_GATEWAY_SPAWN`）。
pub const GATEWAY_SPAWN_EVENT: i32 = 3000;
/// 重生龙各阶段的世界事件（`DRAGON_SUMMONED`）。
pub const RESPAWN_EVENT: i32 = 3001;
/// 重生龙的光束和世界事件都指向的那一格：官方写死的 `new BlockPos(0, 128, 0)`（不看原点）。
///
/// Where the respawn beams and events point: vanilla's literal (0, 128, 0).
pub const RESPAWN_TARGET: BlockPos = BlockPos::new(0, 128, 0);

/// 龙战看世界的接口：岛上的 `Region` 和对拍的假世界各实现一份。
///
/// What the dragon fight needs from the world: implemented by the island and
/// by the oracle's fake world.
pub trait FightLevel {
    /// `getMinY()`。
    fn min_y(&self) -> i32;
    /// `getBlockState`；区块没加载时是 `None`（`BlockInWorld` 的 `hasChunkAt` 为假）。
    ///
    /// `getBlockState`; `None` where the chunk is not loaded.
    fn block_state(&self, pos: BlockPos) -> Option<BlockState>;
    /// `getHeightmapPos(kind, (x, ?, z)).getY()`。
    fn heightmap_y(&self, kind: HeightmapKind, x: i32, z: i32) -> i32;
    /// `getChunk(x, z).getBlockEntities()` 里 `instanceof TheEndPortalBlockEntity` 的那些的位置
    /// （末地传送门和折跃门，后者是前者的子类）。没加载的区块是空的。
    ///
    /// The positions of the `TheEndPortalBlockEntity` instances in a chunk
    /// (end portals and gateways, the latter subclassing the former).
    fn end_portal_block_entities(&self, chunk: ChunkPos) -> Vec<BlockPos>;
    /// `getChunk(x, z, FULL, false)` 是 `LevelChunk` 且 `getFullStatus().isOrAfter(BLOCK_TICKING)`。
    fn chunk_block_ticking(&self, chunk: ChunkPos) -> bool;
    /// `areEntitiesLoaded(chunk)`。
    fn entities_loaded(&self, chunk: ChunkPos) -> bool;
    /// `scanState` 要逐个读的 17 × 17 区块都在手里（官方 `getChunk` 会同步加载，Bamboo 等它们都到齐
    /// 再扫，晚几刻）。对拍的假世界恒真。
    ///
    /// Every chunk `scanState` reads is at hand (vanilla loads them
    /// synchronously; Bamboo waits a few ticks instead). Always true in the oracle.
    fn scan_area_ready(&self) -> bool {
        true
    }
    /// 这个维度的玩家：编号、位置、`isAlive()`。
    ///
    /// This dimension's players: id, position and `isAlive()`.
    fn players(&self) -> Vec<(PlayerId, Vec3, bool)>;
    /// `getEntitiesOfClass(EndCrystal.class, box).size()`。
    fn crystals_in(&self, area: Aabb) -> i32;
    /// 碰到 `area` 的水晶都 `setPermanentlyInvulnerable(false)`、`setBeamTarget(null)`。
    ///
    /// Every crystal touching `area` loses its invulnerability and beam target.
    fn reset_crystals_in(&mut self, area: Aabb);
    /// `getEntitiesOfClass(EndCrystal.class, area)`：碰到 `area` 的活水晶的 UUID，按官方遍历顺序。
    ///
    /// The UUIDs of the live crystals touching `area`.
    fn crystals_at(&self, area: Aabb) -> Vec<[u8; 16]>;
    /// `EntityReference.getEntity(level, EndCrystal.class)`：UUID 是这个的水晶还活着时它的位置。
    ///
    /// The position of the live crystal with this UUID.
    fn crystal_position(&self, uuid: [u8; 16]) -> Option<Vec3>;
    /// UUID 是这个的水晶还活着（`EntityReference.getEntity` 找得到）。
    fn crystal_alive(&self, uuid: [u8; 16]) -> bool {
        self.crystal_position(uuid).is_some()
    }
    /// `crystal.setBeamTarget(target)`；水晶已经没了时什么都不做。
    ///
    /// `crystal.setBeamTarget(target)`; nothing when the crystal is gone.
    fn set_crystal_beam(&mut self, uuid: [u8; 16], target: Option<BlockPos>);
    /// `level.explode(crystal, x, y, z, 6, NONE)`：重生龙收尾时炸掉一颗重生水晶。水晶可能已经被前一颗
    /// 的爆炸打掉了，官方照样在 `position` 炸。
    ///
    /// The closing blast of one respawn crystal, even when it is already dead.
    fn explode_crystal(&mut self, uuid: [u8; 16], position: Vec3);
    /// `crystal.discard()`；已经没了时什么都不做。
    fn discard_crystal(&mut self, uuid: [u8; 16]);
    /// `level.explode(null, x, y, z, 5, BLOCK)`：重放柱子之前炸柱顶。
    ///
    /// The blast at a spike top before it is placed again.
    fn explode_pillar(&mut self, center: Vec3);
    /// 一串 `removeBlock(pos, false)`（换成那一格的流体方块，没有流体是空气），按给的顺序。
    ///
    /// `removeBlock(pos, false)` for each position, in order.
    fn remove_blocks(&mut self, positions: &[BlockPos]);
    /// 一串 `setBlockAndUpdate`，按给的顺序。
    ///
    /// `setBlockAndUpdate` for each write, in order.
    fn set_blocks(&mut self, writes: &[(BlockPos, BlockState)]) {
        for &(pos, state) in writes {
            self.set_block_and_update(pos, state);
        }
    }
    /// 重放柱子时的柱顶水晶：`END_CRYSTAL.create(STRUCTURE)`、光束、无敌、`snapTo`（朝向取一次性的
    /// 随机源，不占世界随机源）、`addFreshEntity`。
    ///
    /// The spike-top crystal of a replayed spike.
    fn spawn_spike_crystal(&mut self, position: Vec3, beam: Option<BlockPos>, invulnerable: bool);
    /// 重生出的龙给血条上的玩家触发 `CriteriaTriggers.SUMMONED_ENTITY`。缺省什么都不做。
    ///
    /// `SUMMONED_ENTITY` for a player on the bar when the respawned dragon
    /// appears. Nothing by default.
    fn summoned_dragon(&mut self, player: PlayerId) {
        let _ = player;
    }
    /// `getDragons()` 的 UUID，按官方遍历顺序。
    fn dragons(&self) -> Vec<[u8; 16]>;
    /// `dragon.discard()`。
    fn discard_dragon(&mut self, uuid: [u8; 16]);
    /// `createNewDragon` 的实体部分：在 `position`、朝向 `yaw` 生成一条龙（阶段 `HOLDING_PATTERN`，
    /// 龙战原点 `origin`），返回它的 UUID；生成不出来是 `None`。
    ///
    /// The entity part of `createNewDragon`; returns the dragon's UUID.
    fn create_dragon(
        &mut self,
        position: Vec3,
        yaw: f32,
        origin: BlockPos,
        fight: mc_bamboo_blocks::entity::mob::ender_dragon::FightView,
    ) -> Option<[u8; 16]>;
    /// `level.getRandom().nextFloat()`。
    fn random_float(&mut self) -> f32;
    /// `addTicketWithRadius(DRAGON, (0, 0), 9)` / `removeTicketWithRadius(...)`。
    fn set_dragon_ticket(&mut self, add: bool);
    /// `setBlockAndUpdate`（标志 3）。
    fn set_block_and_update(&mut self, pos: BlockPos, state: BlockState);
    /// `destroyBlock(pos, true, null)`。
    fn destroy_block(&mut self, pos: BlockPos);
    /// `levelEvent(type, pos, data)`。
    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32);
    /// `EnderDragon.onCrystalDestroyed`：UUID 是 `dragon` 的龙在场时交给它。缺省什么都不做
    /// （测试和龙战对拍的假世界里没有龙）。
    ///
    /// `EnderDragon.onCrystalDestroyed` for the dragon with this UUID.
    fn dragon_crystal_destroyed(&mut self, dragon: [u8; 16], crystal: &CrystalDeath) {
        let _ = (dragon, crystal);
    }
    /// 把一帧发给一名玩家（血条的包）。
    ///
    /// Send one frame to one player (the boss bar's packets).
    fn send(&mut self, player: PlayerId, frame: &[u8]);
}

/// `DragonRespawnStage`：存档里是小写名字。第 3 期才会推进它。
///
/// `DragonRespawnStage`, saved as its lower-case name. Advanced in phase 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RespawnStage {
    Start,
    PreparingToSummonPillars,
    SummoningPillars,
    SummoningDragon,
    End,
}

impl RespawnStage {
    /// `getSerializedName`。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::PreparingToSummonPillars => "preparing_to_summon_pillars",
            Self::SummoningPillars => "summoning_pillars",
            Self::SummoningDragon => "summoning_dragon",
            Self::End => "end",
        }
    }

    /// 按存档名字解析。
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Start,
            Self::PreparingToSummonPillars,
            Self::SummoningPillars,
            Self::SummoningDragon,
            Self::End,
        ]
        .into_iter()
        .find(|stage| stage.name() == name)
    }
}

/// `BossEvent.BossBarColor.PINK` 的序号。
const BAR_COLOR: i32 = 0;
/// `BossEvent.BossBarOverlay.PROGRESS` 的序号。
const BAR_OVERLAY: i32 = 0;

/// 龙战的血条：官方 `ServerBossEvent`（粉色、`PROGRESS`、放 Boss 音乐、起雾）。不存档。
///
/// The fight's boss bar, vanilla `ServerBossEvent`. Not saved.
#[derive(Debug, Clone, PartialEq)]
pub struct BossBar {
    pub uuid: [u8; 16],
    pub name: Component,
    pub progress: f32,
    pub visible: bool,
    pub darken_screen: bool,
    pub play_music: bool,
    pub create_fog: bool,
    /// `players`：收到过 add（或者在不可见时加进来）的玩家。
    pub players: BTreeSet<PlayerId>,
}

impl BossBar {
    /// `new ServerBossEvent(uuid, "entity.minecraft.ender_dragon", PINK, PROGRESS)`，然后
    /// `setPlayBossMusic(true).setCreateWorldFog(true)`（这时还没有玩家，不发包）。
    fn new(uuid: [u8; 16]) -> Self {
        Self {
            uuid,
            name: Component::translate("entity.minecraft.ender_dragon", []),
            progress: 1.0,
            visible: true,
            darken_screen: false,
            play_music: true,
            create_fog: true,
            players: BTreeSet::new(),
        }
    }

    fn flags(&self) -> u8 {
        u8::from(self.darken_screen)
            | u8::from(self.play_music) << 1
            | u8::from(self.create_fog) << 2
    }

    /// `ClientboundBossEventPacket.createAddPacket(this)`。
    pub fn add_frame(&self) -> Vec<u8> {
        encode_frames(&BossEvent {
            id: Uuid::from_bytes(self.uuid),
            action: BossAction::Add {
                name: &self.name,
                progress: self.progress,
                color: BAR_COLOR,
                overlay: BAR_OVERLAY,
                flags: self.flags(),
            },
        })
    }

    /// `createRemovePacket(id)`。
    pub fn remove_frame(&self) -> Vec<u8> {
        encode_frames(&BossEvent {
            id: Uuid::from_bytes(self.uuid),
            action: BossAction::Remove,
        })
    }

    /// `addPlayer`：真的加进来且可见时发 add。
    pub fn add_player(&mut self, level: &mut dyn FightLevel, player: PlayerId) {
        if self.players.insert(player) && self.visible {
            level.send(player, &self.add_frame());
        }
    }

    /// `removePlayer`：真的删掉且可见时发 remove。
    pub fn remove_player(&mut self, level: &mut dyn FightLevel, player: PlayerId) {
        if self.players.remove(&player) && self.visible {
            level.send(player, &self.remove_frame());
        }
    }

    /// `setVisible`：变了才动，给全部玩家发 add 或 remove。
    pub fn set_visible(&mut self, level: &mut dyn FightLevel, visible: bool) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        let frame = if visible {
            self.add_frame()
        } else {
            self.remove_frame()
        };
        for &player in &self.players {
            level.send(player, &frame);
        }
    }

    /// `setName`：变了才广播 update（可见时）。
    ///
    /// `setName`: broadcast an update when the name changes (while visible).
    pub fn set_name(&mut self, level: &mut dyn FightLevel, name: Component) {
        if self.name == name {
            return;
        }
        self.name = name;
        if !self.visible {
            return;
        }
        let frame = encode_frames(&BossEvent {
            id: Uuid::from_bytes(self.uuid),
            action: BossAction::UpdateName(&self.name),
        });
        for &player in &self.players {
            level.send(player, &frame);
        }
    }

    /// `setProgress`：值变了才广播（可见时）。
    pub fn set_progress(&mut self, level: &mut dyn FightLevel, progress: f32) {
        if self.progress == progress {
            return;
        }
        self.progress = progress;
        if !self.visible {
            return;
        }
        let frame = encode_frames(&BossEvent {
            id: Uuid::from_bytes(self.uuid),
            action: BossAction::UpdateProgress(progress),
        });
        for &player in &self.players {
            level.send(player, &frame);
        }
    }
}

/// 一颗被打掉的末影水晶（`onCrystalDestroyed` 的参数）。
///
/// One destroyed end crystal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrystalDeath {
    pub uuid: [u8; 16],
    /// 水晶的实体编号（龙比它是不是自己在吸的那颗）。
    pub uid: i32,
    /// `crystal.blockPosition()`。
    pub pos: BlockPos,
    /// 水晶的精确位置。
    pub position: Vec3,
    /// 打掉它的玩家（`source.getEntity() instanceof Player`）。
    pub attacker: Option<i32>,
}

/// 一份龙战：存档的字段加上运行时的计数和血条。
///
/// One dragon fight: the saved fields plus the runtime counters and bar.
#[derive(Debug, Clone, PartialEq)]
pub struct DragonFight {
    pub needs_state_scanning: bool,
    pub dragon_killed: bool,
    pub previously_killed: bool,
    pub respawn_stage: Option<RespawnStage>,
    pub respawn_time: i32,
    pub dragon_uuid: Option<[u8; 16]>,
    pub exit_portal_location: Option<BlockPos>,
    /// `gateways`：还没生成的折跃门序号，`spawnNewGateway` 从尾巴取。
    pub gateways: Vec<i32>,
    /// `respawnCrystals`（`EntityReference` 的 UUID）。
    pub respawn_crystals: Vec<[u8; 16]>,
    pub ticks_since_dragon_seen: i32,
    pub alive_crystals: i32,
    pub ticks_since_crystals_scanned: i32,
    pub ticks_since_last_player_scan: i32,
    pub skip_arena_loaded_check: bool,
    /// `origin`：龙战原点，官方恒为 `BlockPos.ZERO`。
    pub origin: BlockPos,
    /// 世界种子：`init` 和 `EndSpikeFeature.getSpikesForLevel` 用。
    pub seed: i64,
    pub boss: BossBar,
    /// 这一刻想要的 `DRAGON` 票（玩家集合非空），主控据此挂票撤票。
    ///
    /// Whether the `DRAGON` ticket is wanted this tick; the master follows it.
    pub ticket: bool,
    /// `setDirty`：存盘时总是写，这里只给测试看。
    pub dirty: bool,
}

impl DragonFight {
    /// `createDefault()` 之后 `init(level, seed, ZERO)`。`boss_uuid` 是官方
    /// `Mth.createInsecureUUID(level.getRandom())` 的位置。
    ///
    /// `createDefault()` followed by `init(level, seed, ZERO)`.
    pub fn create(seed: i64, boss_uuid: [u8; 16]) -> Self {
        let mut fight = Self {
            needs_state_scanning: true,
            dragon_killed: false,
            previously_killed: false,
            respawn_stage: None,
            respawn_time: 0,
            dragon_uuid: None,
            exit_portal_location: None,
            gateways: Vec::new(),
            respawn_crystals: Vec::new(),
            ticks_since_dragon_seen: 0,
            alive_crystals: 0,
            ticks_since_crystals_scanned: 0,
            ticks_since_last_player_scan: 21,
            skip_arena_loaded_check: false,
            origin: BlockPos::new(0, 0, 0),
            seed,
            boss: BossBar::new(boss_uuid),
            ticket: false,
            dirty: false,
        };
        fight.init(seed);
        fight
    }

    /// 读一份存档（`ender_dragon_fight.dat` 的 `data`），再 `init`。读不出来（官方 codec 报错的
    /// 那些情况）时是 `None`，调用方按官方 `readSavedData` 失败处理成新建。
    ///
    /// Read a saved `data` compound, then `init`; `None` where the official
    /// codec fails, which the caller treats as a fresh fight.
    pub fn from_tag(tag: &Tag, seed: i64, boss_uuid: [u8; 16]) -> Option<Self> {
        let Tag::Compound(_) = tag else {
            return None;
        };
        let field = |key: &str| field(tag, key);
        // `Codec.BOOL` / `Codec.INT` 经 `NbtOps.getNumberValue`：任何数值标签都认（`byteValue` /
        // `intValue`），别的类型报错。
        // `Codec.BOOL` / `Codec.INT` through `NbtOps.getNumberValue`: any
        // numeric tag (`byteValue` / `intValue`), anything else fails.
        let boolean = |key: &str, default: bool| -> Option<bool> {
            match field(key) {
                None => Some(default),
                Some(tag) => number(tag).map(|(byte, _)| byte != 0),
            }
        };
        let respawn_stage = match field("respawn_stage") {
            None => None,
            Some(Tag::String(name)) => Some(RespawnStage::from_name(name)?),
            Some(_) => return None,
        };
        let respawn_time = match field("respawn_time") {
            None => 0,
            Some(tag) => number(tag)?.1,
        };
        // `lenientOptionalFieldOf`：读不懂就当没有。
        let dragon_uuid = field("dragon_uuid").and_then(uuid_of);
        let exit_portal_location = field("exit_portal_location").and_then(block_pos_of);
        let gateways = field("gateways").and_then(int_stream).unwrap_or_default();
        // `optionalFieldOf("respawn_crystals", List.of())`：列表元素读不懂时整份失败。
        let respawn_crystals = match field("respawn_crystals") {
            None => Vec::new(),
            Some(Tag::List(items)) => items.iter().map(uuid_of).collect::<Option<Vec<_>>>()?,
            Some(_) => return None,
        };
        let mut fight = Self::create(seed, boss_uuid);
        fight.needs_state_scanning = boolean("needs_state_scanning", true)?;
        fight.dragon_killed = boolean("dragon_killed", false)?;
        fight.previously_killed = boolean("previously_killed", false)?;
        fight.respawn_stage = respawn_stage;
        fight.respawn_time = respawn_time;
        fight.dragon_uuid = dragon_uuid;
        fight.exit_portal_location = exit_portal_location;
        fight.gateways = gateways;
        fight.respawn_crystals = respawn_crystals;
        fight.dirty = false;
        fight.init(seed);
        Some(fight)
    }

    /// `EnderDragonFight.CODEC` 编出的 `data`，键按 codec 的字段顺序。
    ///
    /// The `data` compound of `EnderDragonFight.CODEC`, in field order.
    pub fn to_tag(&self) -> Tag {
        let mut entries = vec![
            (
                "needs_state_scanning".to_owned(),
                Tag::Byte(i8::from(self.needs_state_scanning)),
            ),
            (
                "dragon_killed".to_owned(),
                Tag::Byte(i8::from(self.dragon_killed)),
            ),
            (
                "previously_killed".to_owned(),
                Tag::Byte(i8::from(self.previously_killed)),
            ),
        ];
        if let Some(stage) = self.respawn_stage {
            entries.push((
                "respawn_stage".to_owned(),
                Tag::String(stage.name().to_owned()),
            ));
        }
        entries.push(("respawn_time".to_owned(), Tag::Int(self.respawn_time)));
        if let Some(uuid) = self.dragon_uuid {
            entries.push(("dragon_uuid".to_owned(), uuid_tag(uuid)));
        }
        if let Some(pos) = self.exit_portal_location {
            entries.push((
                "exit_portal_location".to_owned(),
                Tag::IntArray(vec![pos.x, pos.y, pos.z]),
            ));
        }
        if !self.gateways.is_empty() {
            entries.push((
                "gateways".to_owned(),
                Tag::List(self.gateways.iter().map(|&gate| Tag::Int(gate)).collect()),
            ));
        }
        if !self.respawn_crystals.is_empty() {
            entries.push((
                "respawn_crystals".to_owned(),
                Tag::List(
                    self.respawn_crystals
                        .iter()
                        .map(|&id| uuid_tag(id))
                        .collect(),
                ),
            ));
        }
        Tag::Compound(entries)
    }

    /// `init(level, seed, origin)` 里和存档有关的那一半：`gateways` 空的时候把 0..20 用
    /// `RandomSource.createThreadLocalInstance(seed)` 洗一遍（`Util.shuffle`），`setDirty`。
    ///
    /// The saved-state half of `init`: shuffle 0..20 with the world seed when
    /// `gateways` is empty.
    fn init(&mut self, seed: i64) {
        self.seed = seed;
        if self.gateways.is_empty() {
            let mut gateways: Vec<i32> = (0..GATEWAY_COUNT).collect();
            mc_bamboo_blocks::LegacyRandom::new(seed).shuffle(&mut gateways);
            self.gateways = gateways;
            self.dirty = true;
        }
    }

    /// `skipArenaLoadedCheck()`。
    pub fn skip_arena_loaded_check(&mut self) {
        self.skip_arena_loaded_check = true;
    }

    /// `getPodiumLocation(origin)`。
    pub fn podium_location(&self) -> BlockPos {
        self.origin
    }

    /// `EnderDragonFight.tick`（`ServerLevel.tick` 在 `emptyTime < 300` 时调）。
    ///
    /// `EnderDragonFight.tick`.
    pub fn tick(&mut self, level: &mut dyn FightLevel) {
        self.boss.set_visible(level, !self.dragon_killed);
        self.ticks_since_last_player_scan += 1;
        if self.ticks_since_last_player_scan >= TIME_BETWEEN_PLAYER_SCANS {
            self.update_players(level);
            self.ticks_since_last_player_scan = 0;
        }
        if self.boss.players.is_empty() {
            self.ticket = false;
            level.set_dragon_ticket(false);
            return;
        }
        self.ticket = true;
        level.set_dragon_ticket(true);
        if !self.is_arena_loaded(level) {
            return;
        }
        if self.needs_state_scanning {
            if !level.scan_area_ready() {
                return;
            }
            self.scan_state(level);
            self.needs_state_scanning = false;
            self.dirty = true;
        }
        if let Some(stage) = self.respawn_stage {
            // 重生水晶里还活着的那些（按存的顺序），一颗都没了就中止。
            // The respawn crystals still alive, in saved order; none left aborts.
            let crystals: Vec<([u8; 16], Vec3)> = self
                .respawn_crystals
                .iter()
                .filter_map(|&uuid| level.crystal_position(uuid).map(|at| (uuid, at)))
                .collect();
            if crystals.is_empty() {
                self.abort_respawn_sequence(level);
                return;
            }
            // `stage.tick(level, this, crystals, respawnTime++)`：传自增前的值。
            // The stage sees the value before the increment.
            let time = self.respawn_time;
            self.respawn_time = time.wrapping_add(1);
            self.tick_respawn_stage(level, stage, &crystals, time);
            self.dirty = true;
        }
        if !self.dragon_killed {
            let due = self.dragon_uuid.is_none() || {
                self.ticks_since_dragon_seen += 1;
                self.ticks_since_dragon_seen >= MAX_TICKS_BEFORE_DRAGON_RESPAWN
            };
            if due {
                self.find_or_create_dragon(level);
                self.ticks_since_dragon_seen = 0;
            }
            self.ticks_since_crystals_scanned += 1;
            if self.ticks_since_crystals_scanned >= TIME_BETWEEN_CRYSTAL_SCANS {
                self.update_crystal_count(level);
                self.ticks_since_crystals_scanned = 0;
            }
        }
    }

    /// 血条中心：`(origin.x, 128 + origin.y, origin.z)`。
    fn arena_center(&self) -> Vec3 {
        Vec3::new(
            f64::from(self.origin.x),
            f64::from(DRAGON_SPAWN_Y + self.origin.y),
            f64::from(self.origin.z),
        )
    }

    /// `updatePlayers`：`validPlayer` 的都 `addPlayer`，原来在、现在不在的 `removePlayer`。
    fn update_players(&mut self, level: &mut dyn FightLevel) {
        let center = self.arena_center();
        let range = PLAYER_RANGE * PLAYER_RANGE;
        let valid: BTreeSet<PlayerId> = level
            .players()
            .into_iter()
            .filter(|&(_, position, alive)| alive && position.distance_to_sqr(center) <= range)
            .map(|(id, _, _)| id)
            .collect();
        for &player in &valid {
            self.boss.add_player(level, player);
        }
        let gone: Vec<PlayerId> = self
            .boss
            .players
            .iter()
            .filter(|player| !valid.contains(player))
            .copied()
            .collect();
        for player in gone {
            self.boss.remove_player(level, player);
        }
    }

    /// `isArenaLoaded`：官方的 z 循环从 `8 + cz` 开始，只查了 `cz + 8` 那一行（字节码如此）。
    ///
    /// `isArenaLoaded`; vanilla's z loop starts at `8 + cz`, so only that row is checked.
    fn is_arena_loaded(&self, level: &dyn FightLevel) -> bool {
        if self.skip_arena_loaded_check {
            return true;
        }
        let center = self.origin.chunk();
        let z = center.z + ARENA_SIZE_CHUNKS;
        for x in center.x - ARENA_SIZE_CHUNKS..=center.x + ARENA_SIZE_CHUNKS {
            if !level.chunk_block_ticking(ChunkPos::new(x, z)) {
                return false;
            }
        }
        for x in center.x - 1..=center.x + 1 {
            for z in center.z - 1..=center.z + 1 {
                if !level.entities_loaded(ChunkPos::new(x, z)) {
                    return false;
                }
            }
        }
        true
    }

    /// `scanState`。
    fn scan_state(&mut self, level: &mut dyn FightLevel) {
        info!("Scanning for legacy world dragon fight...");
        let active = has_active_exit_portal(level);
        if active {
            info!("Found that the dragon has been killed in this world already.");
            self.previously_killed = true;
        } else {
            info!("Found that the dragon has not yet been killed in this world.");
            self.previously_killed = false;
            if self.find_exit_portal(level).is_none() {
                self.spawn_exit_portal(level, false);
            }
        }
        let dragons = level.dragons();
        if let Some(&first) = dragons.first() {
            self.dragon_uuid = Some(first);
            info!(
                "Found that there's a dragon still alive ({})",
                Uuid::from_bytes(first)
            );
            self.dragon_killed = false;
            if !active {
                info!("But we didn't have a portal, let's remove it.");
                level.discard_dragon(first);
                self.dragon_uuid = None;
            }
        } else {
            self.dragon_killed = true;
        }
        if !self.previously_killed && self.dragon_killed {
            self.dragon_killed = false;
        }
        self.dirty = true;
    }

    /// `findOrCreateDragon`。
    fn find_or_create_dragon(&mut self, level: &mut dyn FightLevel) {
        let dragons = level.dragons();
        if let Some(&first) = dragons.first() {
            debug!("Haven't seen our dragon, but found another one to use.");
            self.dragon_uuid = Some(first);
            self.dirty = true;
        } else {
            debug!("Haven't seen the dragon, respawning it");
            self.create_new_dragon(level);
        }
    }

    /// `createNewDragon`：`snapTo(x, 128 + y, z, level.random.nextFloat() * 360, 0)`。
    fn create_new_dragon(&mut self, level: &mut dyn FightLevel) -> Option<[u8; 16]> {
        let position = self.arena_center();
        let yaw = level.random_float() * 360.0;
        let uuid = level.create_dragon(position, yaw, self.origin, self.view())?;
        self.dragon_uuid = Some(uuid);
        self.dirty = true;
        Some(uuid)
    }

    /// `findExitPortal`：先在原点 ±8 区块的末地传送门方块实体上套图样，再从 `MOTION_BLOCKING` 高度
    /// 往下逐格套。找到而且 `exitPortalLocation` 还空着时记下中心。返回出口门中心。
    ///
    /// `findExitPortal`; returns the exit portal's centre.
    pub fn find_exit_portal(&mut self, level: &dyn FightLevel) -> Option<BlockPos> {
        self.find_exit_match(level).map(|found| found.center())
    }

    /// `findExitPortal` 本身：返回对上的图样（[`pattern::Match`]）。
    ///
    /// `findExitPortal` itself, returning the matched pattern.
    fn find_exit_match(&mut self, level: &dyn FightLevel) -> Option<pattern::Match> {
        let found = self.search_exit_pattern(level)?;
        if self.exit_portal_location.is_none() {
            self.exit_portal_location = Some(found.center());
            self.dirty = true;
        }
        Some(found)
    }

    /// `findExitPortal` 的两轮搜索：原点 ±8 区块里的末地门方块实体，然后原点那一列从
    /// `MOTION_BLOCKING` 高度往下。
    fn search_exit_pattern(&self, level: &dyn FightLevel) -> Option<pattern::Match> {
        let center = self.origin.chunk();
        for x in center.x - ARENA_SIZE_CHUNKS..=center.x + ARENA_SIZE_CHUNKS {
            for z in center.z - ARENA_SIZE_CHUNKS..=center.z + ARENA_SIZE_CHUNKS {
                for pos in level.end_portal_block_entities(ChunkPos::new(x, z)) {
                    if let Some(found) = pattern::find(level, pos) {
                        return Some(found);
                    }
                }
            }
        }
        let podium = self.podium_location();
        let top = level.heightmap_y(HeightmapKind::MotionBlocking, podium.x, podium.z);
        let mut y = top;
        while y >= level.min_y() {
            if let Some(found) = pattern::find(level, BlockPos::new(podium.x, y, podium.z)) {
                return Some(found);
            }
            y -= 1;
        }
        None
    }

    /// `updateCrystalCount`：每根柱子顶上的水晶数加起来。
    pub fn update_crystal_count(&mut self, level: &dyn FightLevel) {
        self.ticks_since_crystals_scanned = 0;
        self.alive_crystals = 0;
        for spike in mc_bamboo_worldgen::feature::end_spike::spikes_for_seed(self.seed) {
            self.alive_crystals += level.crystals_in(spike_top_box(&spike));
        }
        debug!("Found {} end crystals still alive", self.alive_crystals);
    }

    /// `setDragonKilled(dragon)`：UUID 是这一场的龙才算。
    ///
    /// `setDragonKilled(dragon)`; only this fight's dragon counts.
    pub fn set_dragon_killed(&mut self, level: &mut dyn FightLevel, dragon: [u8; 16]) {
        if self.dragon_uuid != Some(dragon) {
            return;
        }
        self.boss.set_progress(level, 0.0);
        self.boss.set_visible(level, false);
        self.spawn_exit_portal(level, true);
        self.spawn_new_gateway(level);
        if !self.previously_killed {
            let podium = self.podium_location();
            let y = level.heightmap_y(HeightmapKind::MotionBlocking, podium.x, podium.z);
            level.set_block_and_update(
                BlockPos::new(podium.x, y, podium.z),
                BlockState(blocks::DRAGON_EGG),
            );
        }
        self.previously_killed = true;
        self.dragon_killed = true;
        self.dirty = true;
    }

    /// `updateDragon(dragon)`：是这一场的龙才把血条进度设成 `progress`（生命 / 最大生命）、
    /// 清零没见到龙的刻数；龙有自定义名（`hasCustomName`）时血条改成它的显示名。显示名官方还带
    /// 队伍格式、悬停和插入文本，血条上看不出来，这里只用名字本身（和凋灵的血条一样）。
    ///
    /// `updateDragon(dragon)`: for the fight's own dragon only, set the bar
    /// progress, reset the unseen counter and rename the bar after a named
    /// dragon (the bare custom name, as for the wither's bar).
    pub fn update_dragon(
        &mut self,
        level: &mut dyn FightLevel,
        dragon: [u8; 16],
        progress: f32,
        name: Option<&Tag>,
    ) {
        if self.dragon_uuid != Some(dragon) {
            return;
        }
        self.boss.set_progress(level, progress);
        self.ticks_since_dragon_seen = 0;
        if let Some(name) = name {
            self.boss.set_name(level, Component::trusted(name.clone()));
        }
    }

    /// `removeAllGateways()`。
    pub fn remove_all_gateways(&mut self) {
        self.gateways.clear();
        self.dirty = true;
    }

    /// `spawnNewGateway()`：从 `gateways` 尾巴取一个序号，放在半径 96 的圆上、`y = 75`。
    pub fn spawn_new_gateway(&mut self, level: &mut dyn FightLevel) {
        let Some(index) = self.gateways.pop() else {
            return;
        };
        level_gateway(level, gateway_position(index));
        self.dirty = true;
    }

    /// `spawnExitPortal(activated)`：第一次先定位置（`MOTION_BLOCKING_NO_LEAVES` 高度的下一格，基岩上
    /// 往下找到 63 为止，不低于 `minY + 1`），然后放 `END_PODIUM_ACTIVE` / `INACTIVE`。
    ///
    /// `spawnExitPortal(activated)`.
    pub fn spawn_exit_portal(&mut self, level: &mut dyn FightLevel, active: bool) {
        let location = match self.exit_portal_location {
            Some(location) => location,
            None => {
                let podium = self.podium_location();
                let top =
                    level.heightmap_y(HeightmapKind::MotionBlockingNoLeaves, podium.x, podium.z);
                let mut location = BlockPos::new(podium.x, top - 1, podium.z);
                while level
                    .block_state(location)
                    .is_some_and(|state| state.is(blocks::BEDROCK))
                    && location.y > 63
                {
                    location = location.below();
                }
                let location =
                    BlockPos::new(location.x, (level.min_y() + 1).max(location.y), location.z);
                self.exit_portal_location = Some(location);
                self.dirty = true;
                location
            }
        };
        // `Feature.place` 恒为真之后的 `waitForLightBeforeSending` 只影响官方发区块的时机，Bamboo
        // 的光照随方块改动一起发。
        // The `waitForLightBeforeSending` after the placement only affects
        // vanilla's chunk send timing; Bamboo sends light with the block changes.
        podium::place(level, location, active);
    }

    /// `onCrystalDestroyed(crystal, source)`：重生中且是重生水晶之一 → 中止重生；否则重数水晶，
    /// 再交给这一场的龙（`getEntity(dragonUUID) instanceof EnderDragon` →
    /// `EnderDragon.onCrystalDestroyed`）。
    ///
    /// `onCrystalDestroyed`: abort a respawn, or recount and tell the dragon.
    pub fn on_crystal_destroyed(&mut self, level: &mut dyn FightLevel, crystal: &CrystalDeath) {
        if self.respawn_stage.is_some() && self.respawn_crystals.contains(&crystal.uuid) {
            self.abort_respawn_sequence(level);
        } else {
            self.update_crystal_count(level);
            if let Some(dragon) = self.dragon_uuid {
                level.dragon_crystal_destroyed(dragon, crystal);
            }
        }
    }

    /// `abortRespawnSequence`。
    fn abort_respawn_sequence(&mut self, level: &mut dyn FightLevel) {
        debug!("Aborting respawn sequence");
        self.respawn_stage = None;
        self.respawn_time = 0;
        self.reset_spike_crystals(level);
        self.spawn_exit_portal(level, true);
        self.dirty = true;
    }

    /// `tryRespawn`（`EndCrystalItem.useOn` 放下水晶之后调）：龙已经死了而且没在重生时，出口门
    /// 上面一格往北、东、南、西各数三格，四格里都有水晶就 `respawnDragon`。出口门位置还不知道时先
    /// `findExitPortal`，找不到就放一个激活的。
    ///
    /// `tryRespawn`: with the dragon dead and no respawn running, a crystal
    /// three blocks north, east, south and west of the cell above the exit
    /// portal starts `respawnDragon`.
    pub fn try_respawn(&mut self, level: &mut dyn FightLevel) {
        if !self.dragon_killed || self.respawn_stage.is_some() {
            return;
        }
        if self.exit_portal_location.is_none() {
            debug!("Tried to respawn, but need to find the portal first.");
            if self.find_exit_match(level).is_none() {
                debug!("Couldn't find a portal, so we made one.");
                self.spawn_exit_portal(level, true);
            } else {
                debug!("Found the exit portal & saved its location for next time.");
            }
        }
        let Some(exit) = self.exit_portal_location else {
            return;
        };
        let above = exit.above();
        let mut crystals = Vec::new();
        for direction in Direction::HORIZONTAL {
            let cell = above.relative_by(direction, 3);
            let found = level.crystals_at(block_box(cell));
            if found.is_empty() {
                return;
            }
            crystals.extend(found);
        }
        debug!("Found all crystals, respawning dragon.");
        self.respawn_dragon(level, crystals);
    }

    /// `respawnDragon(crystals)`：出口门图样的 7 × 7 × 5 格里，基岩和末地门都换成末地石，直到再也
    /// 找不到出口门；然后进 `START`、放未激活的出口门、记下这些水晶。
    ///
    /// `respawnDragon(crystals)`: turn the bedrock and portal blocks of every
    /// matched exit pattern into end stone, then start the sequence.
    fn respawn_dragon(&mut self, level: &mut dyn FightLevel, crystals: Vec<[u8; 16]>) {
        if !self.dragon_killed || self.respawn_stage.is_some() {
            return;
        }
        let mut previous = None;
        while let Some(found) = self.find_exit_match(level) {
            // 写不进去（区块不在这个岛上）时同一个图样会一直对上：官方不会这样，这里停下免得死循环。
            // A write that cannot land would match the same pattern forever;
            // stop instead of looping.
            if previous == Some(found) {
                break;
            }
            previous = Some(found);
            for width in 0..pattern::WIDTH {
                for height in 0..pattern::HEIGHT {
                    for depth in 0..pattern::DEPTH {
                        let pos = found.block(width, height, depth);
                        if level.block_state(pos).is_some_and(|state| {
                            state.is(blocks::BEDROCK) || state.is(blocks::END_PORTAL)
                        }) {
                            level.set_block_and_update(pos, BlockState(blocks::END_STONE));
                        }
                    }
                }
            }
        }
        self.respawn_stage = Some(RespawnStage::Start);
        self.respawn_time = 0;
        self.spawn_exit_portal(level, false);
        self.respawn_crystals = crystals;
        self.dirty = true;
    }

    /// `setRespawnStage(stage)`：清零计时；`END` 时重生结束（`dragonKilled` 置假）并生成新龙，
    /// 血条上的玩家各触发一次 `SUMMONED_ENTITY`。重生水晶的列表官方不清。
    ///
    /// `setRespawnStage(stage)`; `END` finishes the respawn with a new dragon.
    fn set_respawn_stage(&mut self, level: &mut dyn FightLevel, stage: RespawnStage) {
        // 官方在没有重生时抛 `IllegalStateException`；只有阶段自己的 tick 调它，到不了这里。
        // Vanilla throws when no respawn runs; only the stages call this.
        if self.respawn_stage.is_none() {
            return;
        }
        self.respawn_time = 0;
        if stage == RespawnStage::End {
            self.respawn_stage = None;
            self.dragon_killed = false;
            if self.create_new_dragon(level).is_some() {
                for &player in &self.boss.players {
                    level.summoned_dragon(player);
                }
            }
        } else {
            self.respawn_stage = Some(stage);
        }
        self.dirty = true;
    }

    /// `DragonRespawnStage.tick(level, fight, crystals, time)`。`crystals` 是这一刻开头还活着的
    /// 重生水晶和它们的位置。
    ///
    /// `DragonRespawnStage.tick`; `crystals` are the respawn crystals alive at
    /// the start of the tick, with their positions.
    fn tick_respawn_stage(
        &mut self,
        level: &mut dyn FightLevel,
        stage: RespawnStage,
        crystals: &[([u8; 16], Vec3)],
        time: i32,
    ) {
        match stage {
            RespawnStage::Start => {
                for &(uuid, _) in crystals {
                    level.set_crystal_beam(uuid, Some(RESPAWN_TARGET));
                }
                self.set_respawn_stage(level, RespawnStage::PreparingToSummonPillars);
            }
            RespawnStage::PreparingToSummonPillars => {
                if time < 100 {
                    if matches!(time, 0 | 50..=52) || time >= 95 {
                        level.level_event(RESPAWN_EVENT, RESPAWN_TARGET, 0);
                    }
                } else {
                    self.set_respawn_stage(level, RespawnStage::SummoningPillars);
                }
            }
            RespawnStage::SummoningPillars => {
                let start = time % 40 == 0;
                let end = time % 40 == 39;
                if !start && !end {
                    return;
                }
                let spikes = mc_bamboo_worldgen::feature::end_spike::spikes_for_seed(self.seed);
                // 负的计时（坏存档）官方在 `List.get` 抛异常，这里什么都不做。
                // A negative time (a broken save) throws in vanilla; nothing here.
                let Ok(index) = usize::try_from(time / 40) else {
                    return;
                };
                match spikes.get(index) {
                    Some(spike) if start => {
                        let top = BlockPos::new(spike.center_x, spike.height + 1, spike.center_z);
                        for &(uuid, _) in crystals {
                            level.set_crystal_beam(uuid, Some(top));
                        }
                    }
                    Some(spike) => replay_spike(level, spike),
                    None if start => {
                        self.set_respawn_stage(level, RespawnStage::SummoningDragon);
                    }
                    None => {}
                }
            }
            RespawnStage::SummoningDragon => {
                if time >= 100 {
                    self.set_respawn_stage(level, RespawnStage::End);
                    self.reset_spike_crystals(level);
                    for &(uuid, position) in crystals {
                        level.set_crystal_beam(uuid, None);
                        level.explode_crystal(uuid, position);
                        level.discard_crystal(uuid);
                    }
                } else if time >= 80 {
                    level.level_event(RESPAWN_EVENT, RESPAWN_TARGET, 0);
                } else if time == 0 {
                    for &(uuid, _) in crystals {
                        level.set_crystal_beam(uuid, Some(RESPAWN_TARGET));
                    }
                } else if time < 5 {
                    level.level_event(RESPAWN_EVENT, RESPAWN_TARGET, 0);
                }
            }
            RespawnStage::End => {}
        }
    }

    /// `resetSpikeCrystals`：每根柱子顶上的水晶去掉无敌和光束。
    pub fn reset_spike_crystals(&mut self, level: &mut dyn FightLevel) {
        for spike in mc_bamboo_worldgen::feature::end_spike::spikes_for_seed(self.seed) {
            level.reset_crystals_in(spike_top_box(&spike));
        }
    }

    /// `aliveCrystals()`。
    pub const fn alive_crystals(&self) -> i32 {
        self.alive_crystals
    }

    /// `hasPreviouslyKilledDragon()`。
    pub const fn has_previously_killed_dragon(&self) -> bool {
        self.previously_killed
    }

    /// 给龙看的快照（方块层的 [`FightView`](mc_bamboo_blocks::entity::mob::ender_dragon::FightView)）。
    ///
    /// The snapshot the dragon reads.
    pub const fn view(&self) -> mc_bamboo_blocks::entity::mob::ender_dragon::FightView {
        mc_bamboo_blocks::entity::mob::ender_dragon::FightView {
            dragon_uuid: self.dragon_uuid,
            alive_crystals: self.alive_crystals,
            previously_killed: self.previously_killed,
        }
    }
}

/// 在持有龙战的岛上做一件事。龙战这时从岛上取出来了，期间方块层报来的水晶被毁、龙的
/// `updateDragon` 等龙战效果（比如重生水晶的爆炸打掉别的水晶）先攒着，龙战放回去以后再按原来的
/// 顺序交给它：官方是当场嵌套调用，中间没有别的东西会看这些结果。
///
/// Run something on the island holding the fight. Fight effects raised
/// meanwhile (a respawn blast killing another crystal) are queued and handed
/// to the fight once it is back, in their original order.
fn with_fight(
    region: &mut crate::region::Region,
    f: impl FnOnce(&mut DragonFight, &mut region_level::RegionFightLevel<'_>),
) {
    let Some(mut fight) = region.dragon_fight.take() else {
        return;
    };
    let deferred = {
        let mut level = region_level::RegionFightLevel::new(region);
        f(&mut fight, &mut level);
        level.into_deferred()
    };
    region.dragon_fight = Some(fight);
    if !deferred.is_empty() {
        crate::interaction::send_effects(region, None, &deferred);
    }
}

/// 岛上一刻的龙战：`ServerLevel.tick` 在方块事件之后、实体之前（`emptyTime < 300`）调。
///
/// The island's dragon-fight tick, after block events and before entities.
pub(crate) fn tick_island(region: &mut crate::region::Region) {
    with_fight(region, |fight, level| fight.tick(level));
}

/// 方块层报来一颗水晶被打掉（[`mc_bamboo_blocks::Effect::EndCrystalDestroyed`]）：持有龙战的岛
/// 交给它；龙战不在这个岛上时不管（下一次定时数水晶会补上）。
///
/// A crystal was destroyed; the island holding the fight forwards it.
pub(crate) fn crystal_destroyed(region: &mut crate::region::Region, crystal: &CrystalDeath) {
    with_fight(region, |fight, level| {
        fight.on_crystal_destroyed(level, crystal)
    });
}

/// 方块层报来一条末影龙被 `/kill`（[`mc_bamboo_blocks::Effect::EnderDragonKilled`]）：
/// `EnderDragon.kill` 里的 `updateDragon` 和 `setDragonKilled`，持有龙战的岛才做，两步都只认
/// 这一场的龙。
///
/// An ender dragon was killed: `updateDragon` then `setDragonKilled` on the
/// island holding the fight, both only for its own dragon.
pub(crate) fn dragon_killed(
    region: &mut crate::region::Region,
    dragon: [u8; 16],
    progress: f32,
    name: Option<&Tag>,
) {
    with_fight(region, |fight, level| {
        fight.update_dragon(level, dragon, progress, name);
        fight.set_dragon_killed(level, dragon);
    });
}

/// 方块层报来末影龙这一刻的 `updateDragon`（[`mc_bamboo_blocks::Effect::EnderDragonUpdated`]）：
/// 持有龙战的岛才做，只认这一场的龙。
///
/// The dragon's `updateDragon` this tick, on the island holding the fight.
pub(crate) fn dragon_updated(
    region: &mut crate::region::Region,
    dragon: [u8; 16],
    progress: f32,
    name: Option<&Tag>,
) {
    with_fight(region, |fight, level| {
        fight.update_dragon(level, dragon, progress, name);
    });
}

/// 方块层报来末地里放下了一颗末影水晶（[`mc_bamboo_blocks::Effect::DragonRespawnTry`]）：持有
/// 龙战的岛 `tryRespawn`。放水晶的玩家和出口门总在同一个岛上（出口门在原点，龙战跟着原点走）。
///
/// An end crystal was placed in the end: `tryRespawn` on the island holding
/// the fight.
pub(crate) fn try_respawn(region: &mut crate::region::Region) {
    with_fight(region, |fight, level| fight.try_respawn(level));
}

/// 拆岛时的龙战：原点所在的区块搬走就整份跟过去。分到没有龙战那一边的玩家先从血条上摘下来
/// （可见时 remove 包写进他们自己的链路，链路跟着玩家走）。`moving` 是搬走的玩家。
///
/// Island split: the fight moves when its origin chunk does. Players ending
/// on the side without it are taken off the bar first.
pub(crate) fn split_off(
    region: &mut crate::region::Region,
    chunks: &BTreeSet<ChunkPos>,
    moving: &BTreeSet<PlayerId>,
) -> Option<Box<DragonFight>> {
    let fight = region.dragon_fight.as_mut()?;
    let goes = chunks.contains(&fight.origin.chunk());
    let parted: Vec<PlayerId> = fight
        .boss
        .players
        .iter()
        .filter(|player| moving.contains(player) != goes)
        .copied()
        .collect();
    for player in parted {
        fight.boss.players.remove(&player);
        if fight.boss.visible {
            region.links.send_frames(player, &fight.boss.remove_frame());
        }
    }
    if goes {
        region.dragon_fight.take()
    } else {
        None
    }
}

/// `hasActiveExitPortal`：-8..8 × -8..8 区块（绝对坐标，不看原点）里有没有末地传送门方块实体。
fn has_active_exit_portal(level: &dyn FightLevel) -> bool {
    (-ARENA_SIZE_CHUNKS..=ARENA_SIZE_CHUNKS).any(|x| {
        (-ARENA_SIZE_CHUNKS..=ARENA_SIZE_CHUNKS).any(|z| {
            !level
                .end_portal_block_entities(ChunkPos::new(x, z))
                .is_empty()
        })
    })
}

/// `EndSpike.getTopBoundingBox()`：柱子半径围成的方柱，从 `DimensionType.MIN_Y` 到 `MAX_Y`。
pub fn spike_top_box(spike: &mc_bamboo_worldgen::feature::end_spike::EndSpike) -> Aabb {
    /// `DimensionType.MIN_Y` / `MAX_Y`。
    const MIN_Y: f64 = -2032.0;
    const MAX_Y: f64 = 2031.0;
    Aabb::new(
        f64::from(spike.center_x - spike.radius),
        MIN_Y,
        f64::from(spike.center_z - spike.radius),
        f64::from(spike.center_x + spike.radius),
        MAX_Y,
        f64::from(spike.center_z + spike.radius),
    )
}

/// `spawnNewGateway()` 的位置：`floor(96 * cos(2 * (-π + 0.15707963267948966 * i)))`，z 用 sin。
pub fn gateway_position(index: i32) -> BlockPos {
    let angle = 2.0 * (-std::f64::consts::PI + 0.157_079_632_679_489_66 * f64::from(index));
    BlockPos::new(
        mc_bamboo_core::mth::floor(f64::from(GATEWAY_DISTANCE) * angle.cos()),
        GATEWAY_Y,
        mc_bamboo_core::mth::floor(f64::from(GATEWAY_DISTANCE) * angle.sin()),
    )
}

/// `spawnNewGateway(pos)`：3000 世界事件，然后放 `END_GATEWAY_DELAYED`（没有出口、不精确）。
fn level_gateway(level: &mut dyn FightLevel, pos: BlockPos) {
    level.level_event(GATEWAY_SPAWN_EVENT, pos, 0);
    podium::place_gateway(level, pos);
}

/// `SUMMONING_PILLARS` 每根柱子的最后一刻：以柱顶为中心的 21 × 21 × 21 逐格 `removeBlock`，在柱顶
/// 炸一下（`(float) cx + 0.5f`），再用 `EndSpikeFeature(List.of(spike), true, (0, 128, 0))` 把这根
/// 柱子放回去（`isCenterWithinChunk` 恒真）：黑曜石和笼子、无敌并且光束指向 (0, 128, 0) 的柱顶水晶、
/// 脚下的基岩和火（下面是基岩，`FireBlock.getState` 给默认的火）。
///
/// The last tick of each spike in `SUMMONING_PILLARS`: clear around the top,
/// blast it and place the spike again with an invulnerable crystal beaming
/// at (0, 128, 0).
fn replay_spike(
    level: &mut dyn FightLevel,
    spike: &mc_bamboo_worldgen::feature::end_spike::EndSpike,
) {
    let (cx, h, cz) = (spike.center_x, spike.height, spike.center_z);
    // `betweenClosed`：x 最快、z 最慢。 / `betweenClosed`: x fastest, z slowest.
    let mut cleared = Vec::with_capacity(21 * 21 * 21);
    for z in cz - 10..=cz + 10 {
        for y in h - 10..=h + 10 {
            for x in cx - 10..=cx + 10 {
                cleared.push(BlockPos::new(x, y, z));
            }
        }
    }
    level.remove_blocks(&cleared);
    level.explode_pillar(Vec3::new(
        f64::from(cx as f32 + 0.5),
        f64::from(h),
        f64::from(cz as f32 + 0.5),
    ));
    let mut writes = Vec::new();
    mc_bamboo_worldgen::feature::end_spike::spike_blocks(spike, level.min_y(), |x, y, z, state| {
        writes.push((BlockPos::new(x, y, z), BlockState(state)));
    });
    level.set_blocks(&writes);
    level.spawn_spike_crystal(
        Vec3::new(f64::from(cx) + 0.5, f64::from(h + 1), f64::from(cz) + 0.5),
        Some(RESPAWN_TARGET),
        true,
    );
    let crystal = BlockPos::new(cx, h + 1, cz);
    level.set_block_and_update(crystal.below(), BlockState(blocks::BEDROCK));
    level.set_block_and_update(crystal, BlockState(blocks::FIRE));
}

/// `new AABB(pos)`：一整格。
fn block_box(pos: BlockPos) -> Aabb {
    Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y + 1),
        f64::from(pos.z + 1),
    )
}

/// 复合标签里的一个键。
fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

/// 数值标签的 `byteValue()` 和 `intValue()`（Java 的截断和饱和转换）；不是数值是 `None`。
///
/// A numeric tag's `byteValue()` and `intValue()`; `None` for anything else.
fn number(tag: &Tag) -> Option<(i8, i32)> {
    Some(match *tag {
        Tag::Byte(value) => (value, i32::from(value)),
        Tag::Short(value) => (value as i8, i32::from(value)),
        Tag::Int(value) => (value as i8, value),
        Tag::Long(value) => (value as i8, value as i32),
        Tag::Float(value) => ((value as i32) as i8, value as i32),
        Tag::Double(value) => ((value as i32) as i8, value as i32),
        _ => return None,
    })
}

/// `Codec.INT_STREAM` / `Codec.INT.listOf()` 经 `NbtOps`：整数数组直接用，别的集合标签逐个取
/// `intValue`，有一个不是数值就失败。
///
/// `Codec.INT_STREAM` / `Codec.INT.listOf()` through `NbtOps`.
fn int_stream(tag: &Tag) -> Option<Vec<i32>> {
    match tag {
        Tag::IntArray(words) => Some(words.clone()),
        Tag::ByteArray(bytes) => Some(bytes.iter().map(|&byte| i32::from(byte)).collect()),
        Tag::LongArray(longs) => Some(longs.iter().map(|&long| long as i32).collect()),
        Tag::List(items) => items
            .iter()
            .map(|item| number(item).map(|(_, value)| value))
            .collect(),
        _ => None,
    }
}

/// `UUIDUtil.CODEC`：四个整数。
fn uuid_of(tag: &Tag) -> Option<[u8; 16]> {
    let words = int_stream(tag)?;
    if words.len() != 4 {
        return None;
    }
    let mut bytes = [0; 16];
    for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    Some(bytes)
}

/// `UUIDUtil.CODEC` 的写法。
fn uuid_tag(bytes: [u8; 16]) -> Tag {
    Tag::IntArray(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| i32::from_be_bytes(*chunk))
            .collect(),
    )
}

/// `BlockPos.CODEC`：三个整数。
fn block_pos_of(tag: &Tag) -> Option<BlockPos> {
    let words = int_stream(tag)?;
    (words.len() == 3).then(|| BlockPos::new(words[0], words[1], words[2]))
}

#[cfg(test)]
mod tests;
