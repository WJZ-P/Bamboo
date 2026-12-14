//! 船、竹筏和它们的运输船版本，对应官方 `AbstractBoat` / `Boat` / `Raft` /
//! `AbstractChestBoat` / `ChestBoat` / `ChestRaft`。
//!
//! 船不是生物：没有 `LivingEntity` 的生命值和属性，伤害靠 `VehicleEntity` 的同步数据
//! （受伤时间、受伤方向、伤害值）累计。乘客名单和生物一样存在实体上，玩家 ID 和生物 ID
//! 混在一张表里。这里只放数据结构和类型推导，逐刻的物理在 [`super::boat`] 的 tick 函数里。
//!
//! Boats, rafts and their chest variants, vanilla `AbstractBoat` / `Boat` / `Raft` /
//! `AbstractChestBoat` / `ChestBoat` / `ChestRaft`. A boat is not a mob: it has no
//! `LivingEntity` health, and damage accumulates through `VehicleEntity`'s synced data
//! (hurt time, hurt direction, damage). Its passenger list is stored like a mob's, mixing
//! player and mob ids. This module holds the data and type lookups; the per-tick physics
//! lives in the tick function.

use mc_bamboo_core::{BlockPos, Direction, Vec3, mth};
use mc_bamboo_data::{blocks, tags::fluid_tags};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    shape::{Aabb, CollisionContext},
    state::{FluidState, SupportType},
};

use super::{
    Entity, EntityPublic, EntityUid, KindPublic,
    ctx::{BlockView, Command, EntityCtx},
    item::{apply_current, flow_vector, friction},
    mob::DamageKind,
    physics::Moved,
};

/// 桨每次前进的角度，官方 `PADDLE_SPEED`（π/8 的 f32，位模式与字面量 `0.3926991f` 相同）。
///
/// How far a paddle advances per tick, vanilla `PADDLE_SPEED` (π/8 as f32, the
/// same bits as the literal `0.3926991f`).
pub const PADDLE_SPEED: f32 = std::f32::consts::FRAC_PI_8;
/// 划桨音效的阈值角，官方 `PADDLE_SOUND_TIME`（π/4）。
///
/// The paddle-sound threshold angle, vanilla `PADDLE_SOUND_TIME` (π/4).
pub const PADDLE_SOUND_TIME: f64 = 0.785_398_185_253_143_3;
/// 失控多少刻后把乘客甩下去，官方 `TIME_TO_EJECT`。
///
/// Ticks out of control before ejecting the passengers, vanilla `TIME_TO_EJECT`.
pub const TIME_TO_EJECT: f32 = 60.0;
/// 气泡柱的气泡时间，官方 `BUBBLE_TIME`。
///
/// The bubble-column bubble time, vanilla `BUBBLE_TIME`.
pub const BUBBLE_TIME: i32 = 60;
/// 船的默认重力加速度，官方 `AbstractBoat.getDefaultGravity()`。
///
/// The default gravity, vanilla `AbstractBoat.getDefaultGravity()`.
pub const DEFAULT_GRAVITY: f64 = 0.04;

/// 船在水里、水下、流动水下、陆上、空中的状态，官方 `AbstractBoat.Status`。
///
/// The boat's fluid / ground status, vanilla `AbstractBoat.Status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    /// 浮在水面，`IN_WATER`。
    InWater,
    /// 完全没入水源，`UNDER_WATER`。
    UnderWater,
    /// 没入流动水，`UNDER_FLOWING_WATER`。
    UnderFlowingWater,
    /// 在地上，`ON_LAND`。
    OnLand,
    /// 在空中，`IN_AIR`。
    #[default]
    InAir,
}

/// 运输船多出来的状态：27 格物品栏和战利品表。
///
/// The extra chest-boat state: a 27-slot inventory and a loot table.
#[derive(Debug, Clone, PartialEq)]
pub struct ChestBoat {
    /// `itemStacks`：27 格，全部以 `ItemStack.EMPTY` 起步。
    pub items: Vec<ItemStack>,
    /// `lootTable`。
    pub loot_table: Option<String>,
    /// `lootTableSeed`。
    pub loot_table_seed: i64,
}

impl Default for ChestBoat {
    fn default() -> Self {
        Self {
            items: vec![ItemStack::empty(); 27],
            loot_table: None,
            loot_table_seed: 0,
        }
    }
}

/// 船的完整状态（串行 tick 里用的那份，见 [`super::Entity`] 的说明）。
///
/// The full boat state used in the serial tick, mirroring the `Mob` pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct Boat {
    /// 当前或等待读档重连的牵引者。 / Attached or pending leash holder.
    pub leash: Option<super::mob::leash::LeashData>,
    /// 待同步的拴绳和音效事件。 / Pending leash and sound events.
    pub events: Vec<super::mob::MobEvent>,
    /// 注册表实体类型 ID，决定木种、是不是竹筏、是不是运输船。
    pub entity_type: i32,
    /// 实体的可选自定义名。 / The entity's optional custom name.
    pub custom_name: Option<Tag>,
    /// 是否显示自定义名。 / Whether the name is visible.
    pub custom_name_visible: bool,
    /// `Entity.isSilent`（`DATA_SILENT`，存档键 `Silent`）：岩浆烧伤声和划桨声都看它。
    ///
    /// `Entity.isSilent` (`DATA_SILENT`, save key `Silent`): gates the lava burn sound and the
    /// paddle sound.
    pub silent: bool,
    /// `VehicleEntity.DATA_ID_HURT`。
    pub hurt_time: i32,
    /// 永久无敌的载具仍可被创造模式的攻击者摧毁。
    /// A creative attacker can still damage a permanently invulnerable vehicle.
    pub invulnerable: bool,
    /// `VehicleEntity.DATA_ID_HURTDIR`。
    pub hurt_dir: i32,
    /// `VehicleEntity.DATA_ID_DAMAGE`。
    pub damage: f32,
    /// `DATA_ID_PADDLE_LEFT`。
    pub paddle_left: bool,
    /// `DATA_ID_PADDLE_RIGHT`。
    pub paddle_right: bool,
    /// `DATA_ID_BUBBLE_TIME`。
    pub bubble_time: i32,
    /// `paddlePositions`：左右桨的动画角度。
    pub paddle_positions: [f32; 2],
    /// `outOfControlTicks`。
    pub out_of_control_ticks: f32,
    /// `deltaRotation`。
    pub delta_rotation: f32,
    pub input_left: bool,
    pub input_right: bool,
    pub input_up: bool,
    pub input_down: bool,
    /// `waterLevel`。
    pub water_level: f64,
    /// `landFriction`。
    pub land_friction: f32,
    pub status: Status,
    pub old_status: Status,
    /// 官方构造时 `status` / `oldStatus` 都是 null，第一刻 `oldStatus == IN_AIR`
    /// 不成立；这里显式记「有没有 tick 过」，避免第一刻误进「空中→水」分支。
    ///
    /// Vanilla leaves `status` / `oldStatus` null until the first tick, so
    /// `oldStatus == IN_AIR` is false on that tick. This flag avoids entering
    /// the air-to-water branch on the very first tick.
    pub status_initialized: bool,
    /// `lastYd`。
    pub last_yd: f64,
    /// `Entity.moveDist`。
    pub move_dist: f32,
    /// `Entity.nextStep`。
    pub next_step: f32,
    pub is_above_bubble_column: bool,
    pub bubble_column_direction_is_down: bool,
    pub bubble_multiplier: f32,
    pub bubble_angle: f32,
    pub bubble_angle_o: f32,
    /// `EntityFluidInteraction.isEyeInFluid(WATER)`：眼睛是否落在水里。它和
    /// `Entity.in_water`（`isInFluid(WATER)`，碰到水）是两个独立状态，
    /// `canAddPassenger` 用的是这一个。
    pub eye_in_water: bool,
    /// 运输船的物品栏；普通船是 `None`。
    pub chest: Option<ChestBoat>,
}

impl Boat {
    /// `AbstractBoat.<init>` / `AbstractChestBoat.<init>`：桨位置归零，`blocksBuilding` 为真。
    pub fn new(entity_type: i32) -> Self {
        Self {
            entity_type,
            leash: None,
            events: Vec::new(),
            custom_name: None,
            custom_name_visible: false,
            silent: false,
            hurt_time: 0,
            invulnerable: false,
            hurt_dir: 1,
            damage: 0.0,
            paddle_left: false,
            paddle_right: false,
            bubble_time: 0,
            paddle_positions: [0.0; 2],
            out_of_control_ticks: 0.0,
            delta_rotation: 0.0,
            input_left: false,
            input_right: false,
            input_up: false,
            input_down: false,
            water_level: 0.0,
            land_friction: 0.0,
            status: Status::InAir,
            old_status: Status::InAir,
            status_initialized: false,
            last_yd: 0.0,
            move_dist: 0.0,
            next_step: 1.0,
            is_above_bubble_column: false,
            bubble_column_direction_is_down: false,
            bubble_multiplier: 0.0,
            bubble_angle: 0.0,
            bubble_angle_o: 0.0,
            eye_in_water: false,
            chest: is_chest(entity_type).then(ChestBoat::default),
        }
    }

    /// 是不是运输船（`AbstractChestBoat`）。
    pub const fn is_chest(&self) -> bool {
        is_chest(self.entity_type)
    }

    /// 官方 `getDropItem()`：破坏后掉落的物品 ID。
    pub fn drop_item(&self) -> i32 {
        drop_item(self.entity_type)
    }

    /// `VehicleEntity.destroy` 给掉落的载具物品写上实体名字。
    ///
    /// `VehicleEntity.destroy` copies the entity name onto the dropped vehicle item.
    pub fn drop_stack(&self) -> ItemStack {
        super::hanging::item_with_custom_name(self.drop_item(), self.custom_name.as_ref())
    }
}

/// 别人读得到的那一半（同步和别的实体读），字段和 [`Boat`] 一一对应。
///
/// The public snapshot other entities and the sync layer read.
#[derive(Debug, Clone, PartialEq)]
pub struct BoatPublic {
    /// 同步给新观察者的牵引者。 / Holder sent to newly tracking players.
    pub leash_holder: Option<EntityUid>,
    pub entity_type: i32,
    /// 实体的可选自定义名。 / The entity's optional custom name.
    pub custom_name: Option<Tag>,
    /// 是否显示自定义名。 / Whether the name is visible.
    pub custom_name_visible: bool,
    /// `DATA_SILENT`。 / `DATA_SILENT`.
    pub silent: bool,
    pub hurt_time: i32,
    pub hurt_dir: i32,
    pub damage: f32,
    pub paddle_left: bool,
    pub paddle_right: bool,
    pub bubble_time: i32,
}

impl BoatPublic {
    /// 从完整状态取一份公开快照。
    pub fn of(boat: &Boat) -> Self {
        Self {
            leash_holder: boat.leash.as_ref().and_then(|data| data.holder),
            entity_type: boat.entity_type,
            custom_name: boat.custom_name.clone(),
            custom_name_visible: boat.custom_name_visible,
            silent: boat.silent,
            hurt_time: boat.hurt_time,
            hurt_dir: boat.hurt_dir,
            damage: boat.damage,
            paddle_left: boat.paddle_left,
            paddle_right: boat.paddle_right,
            bubble_time: boat.bubble_time,
        }
    }
}

/// 按注册表实体类型判断是不是运输船。
pub const fn is_chest(entity_type: i32) -> bool {
    use mc_bamboo_data::registries::entity_type as ids;
    matches!(
        entity_type,
        ids::ACACIA_CHEST_BOAT
            | ids::BAMBOO_CHEST_RAFT
            | ids::BIRCH_CHEST_BOAT
            | ids::CHERRY_CHEST_BOAT
            | ids::DARK_OAK_CHEST_BOAT
            | ids::JUNGLE_CHEST_BOAT
            | ids::MANGROVE_CHEST_BOAT
            | ids::OAK_CHEST_BOAT
            | ids::PALE_OAK_CHEST_BOAT
            | ids::POPLAR_CHEST_BOAT
            | ids::SPRUCE_CHEST_BOAT
    )
}

/// 官方 `EntityType.getDescriptionId()`：实体默认显示名的翻译键
/// `entity.minecraft.<type>`。`AbstractChestBoat` 没有覆写 `getDisplayName()`，
/// 菜单 provider 就是船自己，27 格菜单标题走这个键，不是 `container.chest`。
///
/// Vanilla `EntityType.getDescriptionId()`: the default display-name key
/// `entity.minecraft.<type>`. `AbstractChestBoat` does not override
/// `getDisplayName()`, so the menu title uses this key, not `container.chest`.
pub fn display_name_key(entity_type: i32) -> String {
    let name = mc_bamboo_data::entity_types::FACTS
        .get(entity_type as usize)
        .map(|facts| facts.name)
        .unwrap_or("minecraft:oak_chest_boat");
    format!("entity.{}", name.replace(':', "."))
}

/// `AbstractBoat.supportQuadLeash()`：船作为被拴的一方支持四点拴绳。
///
/// Vanilla `AbstractBoat.supportQuadLeash()`: a boat supports a quad leash
/// when it is the leashed entity.
pub const fn supports_quad_leash() -> bool {
    true
}

/// `AbstractBoat.getLeashOffset()`：单点拴绳的附着点
/// `Vec3(0, 0.88f * bbHeight, 0.64f * bbWidth)`（先按 f32 乘再提升）。
///
/// Vanilla `AbstractBoat.getLeashOffset()`.
pub fn leash_offset(width: f32, height: f32) -> Vec3 {
    Vec3::new(
        0.0,
        f64::from(0.88_f32 * height),
        f64::from(0.64_f32 * width),
    )
}

/// `AbstractBoat.getQuadLeashOffsets()` =
/// `createQuadLeashOffsets(this, 0.0, 0.64, 0.382, 0.88)`，复用快乐恶魂的
/// `create_quad_leash_offsets`（就是 `Leashable.createQuadLeashOffsets`）。
///
/// Vanilla `AbstractBoat.getQuadLeashOffsets()`, reusing the happy ghast's
/// `create_quad_leash_offsets`.
pub fn quad_leash_offsets(width: f32, height: f32) -> [Vec3; 4] {
    crate::entity::mob::happy_ghast::create_quad_leash_offsets(
        width, height, 0.0, 0.64, 0.382, 0.88,
    )
}

/// `Entity.getQuadLeashHolderOffsets()` 的默认实现（船没有覆写）：
/// `createQuadLeashOffsets(this, 0.0, 0.5, 0.5, 0.0)`。
///
/// Vanilla `Entity.getQuadLeashHolderOffsets()` default, which a boat inherits.
pub fn quad_leash_holder_offsets(width: f32, height: f32) -> [Vec3; 4] {
    crate::entity::mob::happy_ghast::create_quad_leash_offsets(width, height, 0.0, 0.5, 0.5, 0.0)
}

/// `isMobControlled` 只看第一名乘客是否继承 `Mob`，盔甲架和假人不算。
/// Only the first passenger counts for `isMobControlled`. Stands and mannequins are not mobs.
pub fn is_mob_controlled(entities: &super::EntityStore, passengers: &[EntityUid]) -> bool {
    passengers
        .first()
        .and_then(|&id| entities.public_at(id))
        .is_some_and(
            |row| matches!(&row.kind, super::KindPublic::Mob(mob) if mob.mob_type.is_mob_class()),
        )
}

/// 这个注册表实体类型是不是船（含竹筏和运输船）。
pub const fn is_boat_entity_type(entity_type: i32) -> bool {
    use mc_bamboo_data::registries::entity_type as ids;
    matches!(
        entity_type,
        ids::ACACIA_BOAT
            | ids::ACACIA_CHEST_BOAT
            | ids::BAMBOO_RAFT
            | ids::BAMBOO_CHEST_RAFT
            | ids::BIRCH_BOAT
            | ids::BIRCH_CHEST_BOAT
            | ids::CHERRY_BOAT
            | ids::CHERRY_CHEST_BOAT
            | ids::DARK_OAK_BOAT
            | ids::DARK_OAK_CHEST_BOAT
            | ids::JUNGLE_BOAT
            | ids::JUNGLE_CHEST_BOAT
            | ids::MANGROVE_BOAT
            | ids::MANGROVE_CHEST_BOAT
            | ids::OAK_BOAT
            | ids::OAK_CHEST_BOAT
            | ids::PALE_OAK_BOAT
            | ids::PALE_OAK_CHEST_BOAT
            | ids::POPLAR_BOAT
            | ids::POPLAR_CHEST_BOAT
            | ids::SPRUCE_BOAT
            | ids::SPRUCE_CHEST_BOAT
    )
}

/// 按注册表实体类型查破坏后掉落的物品 ID（官方 `BoatItem` 构造时给的 `Supplier`）。
pub const fn drop_item(entity_type: i32) -> i32 {
    use mc_bamboo_data::items;
    use mc_bamboo_data::registries::entity_type as ids;
    match entity_type {
        ids::ACACIA_BOAT => items::ACACIA_BOAT,
        ids::ACACIA_CHEST_BOAT => items::ACACIA_CHEST_BOAT,
        ids::BAMBOO_RAFT => items::BAMBOO_RAFT,
        ids::BAMBOO_CHEST_RAFT => items::BAMBOO_CHEST_RAFT,
        ids::BIRCH_BOAT => items::BIRCH_BOAT,
        ids::BIRCH_CHEST_BOAT => items::BIRCH_CHEST_BOAT,
        ids::CHERRY_BOAT => items::CHERRY_BOAT,
        ids::CHERRY_CHEST_BOAT => items::CHERRY_CHEST_BOAT,
        ids::DARK_OAK_BOAT => items::DARK_OAK_BOAT,
        ids::DARK_OAK_CHEST_BOAT => items::DARK_OAK_CHEST_BOAT,
        ids::JUNGLE_BOAT => items::JUNGLE_BOAT,
        ids::JUNGLE_CHEST_BOAT => items::JUNGLE_CHEST_BOAT,
        ids::MANGROVE_BOAT => items::MANGROVE_BOAT,
        ids::MANGROVE_CHEST_BOAT => items::MANGROVE_CHEST_BOAT,
        ids::OAK_BOAT => items::OAK_BOAT,
        ids::OAK_CHEST_BOAT => items::OAK_CHEST_BOAT,
        ids::PALE_OAK_BOAT => items::PALE_OAK_BOAT,
        ids::PALE_OAK_CHEST_BOAT => items::PALE_OAK_CHEST_BOAT,
        ids::POPLAR_BOAT => items::POPLAR_BOAT,
        ids::POPLAR_CHEST_BOAT => items::POPLAR_CHEST_BOAT,
        ids::SPRUCE_BOAT => items::SPRUCE_BOAT,
        ids::SPRUCE_CHEST_BOAT => items::SPRUCE_CHEST_BOAT,
        // 非船的注册表类型不会走到这里；给一个明确的空值兜底。
        _ => items::AIR,
    }
}

/// 船物品 ID → 注册表实体类型 ID（官方 `BoatItem` 构造时给的 `EntityType`）。
/// 非船物品返回 `None`。
///
/// Boat item id to registry entity type (the `EntityType` a `BoatItem` carries).
/// `None` for non-boat items.
pub const fn entity_type_for_item(item: i32) -> Option<i32> {
    use mc_bamboo_data::items;
    use mc_bamboo_data::registries::entity_type as ids;
    Some(match item {
        items::ACACIA_BOAT => ids::ACACIA_BOAT,
        items::ACACIA_CHEST_BOAT => ids::ACACIA_CHEST_BOAT,
        items::BAMBOO_RAFT => ids::BAMBOO_RAFT,
        items::BAMBOO_CHEST_RAFT => ids::BAMBOO_CHEST_RAFT,
        items::BIRCH_BOAT => ids::BIRCH_BOAT,
        items::BIRCH_CHEST_BOAT => ids::BIRCH_CHEST_BOAT,
        items::CHERRY_BOAT => ids::CHERRY_BOAT,
        items::CHERRY_CHEST_BOAT => ids::CHERRY_CHEST_BOAT,
        items::DARK_OAK_BOAT => ids::DARK_OAK_BOAT,
        items::DARK_OAK_CHEST_BOAT => ids::DARK_OAK_CHEST_BOAT,
        items::JUNGLE_BOAT => ids::JUNGLE_BOAT,
        items::JUNGLE_CHEST_BOAT => ids::JUNGLE_CHEST_BOAT,
        items::MANGROVE_BOAT => ids::MANGROVE_BOAT,
        items::MANGROVE_CHEST_BOAT => ids::MANGROVE_CHEST_BOAT,
        items::OAK_BOAT => ids::OAK_BOAT,
        items::OAK_CHEST_BOAT => ids::OAK_CHEST_BOAT,
        items::PALE_OAK_BOAT => ids::PALE_OAK_BOAT,
        items::PALE_OAK_CHEST_BOAT => ids::PALE_OAK_CHEST_BOAT,
        items::POPLAR_BOAT => ids::POPLAR_BOAT,
        items::POPLAR_CHEST_BOAT => ids::POPLAR_CHEST_BOAT,
        items::SPRUCE_BOAT => ids::SPRUCE_BOAT,
        items::SPRUCE_CHEST_BOAT => ids::SPRUCE_CHEST_BOAT,
        _ => return None,
    })
}

/// 这个船实体类型是不是竹筏（`Raft` / `ChestRaft`，骑乘高度不同）。
///
/// Whether this boat entity type is a raft (`Raft` / `ChestRaft`), whose ride
/// height differs.
pub const fn is_raft(entity_type: i32) -> bool {
    use mc_bamboo_data::registries::entity_type as ids;
    matches!(entity_type, ids::BAMBOO_RAFT | ids::BAMBOO_CHEST_RAFT)
}

/// 官方 `AbstractBoat.getPassengerAttachmentPoint`：单乘客用 `getSinglePassengerXOffset()`
/// （普通船 0、运输船 0.15），两名乘客时按下标取 0.2 / -0.6，动物乘客再各加 0.2。
/// 高度是 `rideHeight(dimensions)`（船 `height/3`、筏 `height*0.8888889`），点
/// `(0, rideHeight, z)` 绕 `-yRot * 0.017453292f` 旋转。玩家不是动物。
///
/// Vanilla `AbstractBoat.getPassengerAttachmentPoint`: a single passenger uses
/// `getSinglePassengerXOffset()` (0, or 0.15 for chest boats); with two
/// passengers the index picks 0.2 / -0.6, plus 0.2 for an animal passenger.
/// The height is `rideHeight(dimensions)` (boat `height/3`, raft
/// `height*0.8888889`); the point `(0, rideHeight, z)` rotates by
/// `-yRot * 0.017453292f`. A player is not an animal.
pub fn passenger_attachment_point(
    entity_type: i32,
    yaw: f32,
    index: usize,
    passenger_count: usize,
    passenger_is_animal: bool,
) -> Vec3 {
    let mut z = if is_chest(entity_type) {
        0.15_f32
    } else {
        0.0_f32
    };
    if passenger_count > 1 {
        z = if index == 0 { 0.2_f32 } else { -0.6_f32 };
    }
    if passenger_is_animal {
        z += 0.2_f32;
    }
    let height = mc_bamboo_data::entity_types::FACTS
        .get(entity_type as usize)
        .map_or(0.5625_f32, |facts| facts.height);
    let ride_height = if is_raft(entity_type) {
        height * 0.888_888_9_f32
    } else {
        height / 3.0_f32
    };
    let angle = -yaw * 0.017_453_292_f32;
    let sin = f64::from(mth::sin(f64::from(angle)));
    let cos = f64::from(mth::cos(f64::from(angle)));
    // `Vec3(0, rideHeight, z).yRot(angle)`：x' = z*sin，z' = z*cos。
    Vec3::new(
        f64::from(z) * sin,
        f64::from(ride_height),
        f64::from(z) * cos,
    )
}

/// `Entity.move` 末尾的移动事件：船是 `MovementEmission.EVENTS`，不是乘客时发 `STEP` /
/// `SWIM`。玩家开的船状态在 `kind` 里。
///
/// The movement events at the end of `Entity.move`: boats are `MovementEmission.EVENTS` and
/// post `STEP` / `SWIM` unless riding. A player-driven boat keeps its state in `kind`.
pub(crate) fn emit_movement(me: &mut Entity, ctx: &mut dyn EntityCtx, moved: &Moved) {
    let super::EntityKind::Boat(boat) = &me.kind else {
        return;
    };
    if me.vehicle.is_some() {
        return;
    }
    let (mut move_dist, mut next_step) = (boat.move_dist, boat.next_step);
    let event = me.movement_events(ctx.blocks(), (&mut move_dist, &mut next_step), false, moved);
    if let super::EntityKind::Boat(boat) = &mut me.kind {
        boat.move_dist = move_dist;
        boat.next_step = next_step;
    }
    me.emit_movement_event(ctx, event);
}

/// 船的一刻，`AbstractBoat.tick` 的服务端路径：状态判定、漂浮物理、移动、气泡柱、
/// 水流和桨动画。玩家控制时位置由客户端 `move_vehicle` 决定，服务端只清速度。
///
/// One boat tick, the server path of `AbstractBoat.tick`: status, buoyancy,
/// movement, bubble columns, currents and paddle animation. A player-controlled
/// boat has its position set by the client `move_vehicle` packet, so the server
/// only clears its velocity.
pub fn tick(me: &mut Entity, ctx: &mut dyn EntityCtx) {
    let super::EntityKind::Boat(boat_box) = &me.kind else {
        return;
    };
    // 把状态复制到局部：物理里要同时读方块视图、改位置和这份状态，绕开借用纠缠。
    let mut boat = (**boat_box).clone();
    if boat.leash.is_some() {
        super::mob::leash::tick_leash(me, &mut boat, ctx);
    }
    let view = ctx.blocks();

    let had_status = boat.status_initialized;
    if had_status {
        boat.old_status = boat.status;
    }
    boat.status = get_status(&mut boat, me, view);
    boat.status_initialized = true;
    if matches!(boat.status, Status::UnderWater | Status::UnderFlowingWater) {
        boat.out_of_control_ticks += 1.0;
    } else {
        boat.out_of_control_ticks = 0.0;
    }
    // 服务端 `outOfControlTicks >= 60` 时的 `ejectPassengers()` 由骑乘层接入。
    if boat.hurt_time > 0 {
        boat.hurt_time -= 1;
    }
    if boat.damage > 0.0 {
        boat.damage -= 1.0;
    }

    // 官方 `Entity.tick()` 的 `updateFluidInteraction`（super.tick）在
    // `floatBoat` 之前：水流先加进 delta，再被 `floatBoat` 的阻力乘一次。
    let (splashed, touching_lava) = apply_water_current(&mut boat, me, view);
    // `isInLava()` = `!firstTick && isInFluid(LAVA)`；`baseTick` 的着火伤害看它。
    // `isInLava()` = `!firstTick && isInFluid(LAVA)`; `baseTick`'s fire damage reads it.
    let in_lava = touching_lava && !me.first_tick;
    if splashed {
        // `doWaterSplashEffect`：`AbstractBoat.getControllingPassenger()` 只认第一位乘客是玩家，
        // 音量按那名玩家服务端的速度乘 0.9（见 `motion::splash_controller`，不是零）；否则按船
        // 自己的速度乘 0.2。不静音放 `GENERIC_SPLASH`（NEUTRAL），再发来源是船自己的 `SPLASH`。
        // `doWaterSplashEffect`: `AbstractBoat.getControllingPassenger()` only takes a player
        // first passenger, whose server velocity sets the volume times 0.9 (see
        // `motion::splash_controller`; it is not zero); otherwise the boat's own speed times 0.2.
        // `GENERIC_SPLASH` (NEUTRAL) unless silent, then `SPLASH` from the boat itself.
        let controller = me
            .passengers
            .first()
            .copied()
            .filter(|&uid| uid < super::FIRST_ENTITY_ID)
            .map(|player| super::mob::motion::rider_delta(ctx, player));
        let splash = super::mob::motion::splash(me, controller);
        splash.play(me, ctx, mc_bamboo_data::sounds::NEUTRAL, boat.silent);
    }
    if let super::EntityKind::Boat(active) = &mut me.kind {
        active.hurt_time = boat.hurt_time;
        active.damage = boat.damage;
    }
    if me.remaining_fire_ticks > 0 {
        let hit = me.remaining_fire_ticks % 20 == 0 && !in_lava;
        me.remaining_fire_ticks -= 1;
        if hit && super::ctx::vehicle_environment_hit(me, ctx, DamageKind::OnFire, 1.0) {
            return;
        }
    }
    me.shared_burning = me.remaining_fire_ticks > 0;
    // `baseTick` 末尾 `firstTick = false`。 / `baseTick` ends with `firstTick = false`.
    me.first_tick = false;
    let view = ctx.blocks();

    // 服务端 `isLocalInstanceAuthoritative()` = `!isClientAuthoritative()`，后者
    // 只在控制者是玩家时为真。无人 / 动物控制的船由服务端跑 `floatBoat` + `move`。
    if !first_passenger_is_player(me) {
        boat.paddle_left = false;
        boat.paddle_right = false;
        float_boat(&mut boat, me, view, had_status);
        // `AbstractBoat.checkFallDamage`：记的是 `move` 碰撞清零之前的速度 y。
        boat.last_yd = me.delta.y;
        // 服务端自己跑的 `move` 在里面发移动事件（和活塞、潜影盒推的一样），记的是 `kind` 里那份
        // 计步；这两项在移动之前没动过，移动之后抄回局部副本，免得最后写回时被旧值盖掉。
        // A server-run `move` posts its movement events inside, like a piston or shulker box
        // push, stepping the counters in `kind`. They are untouched before the move, so copy
        // them back into the local state lest the final write-back restore the old values.
        if me.move_entity(ctx, me.delta).is_some()
            && let super::EntityKind::Boat(moved) = &me.kind
        {
            boat.move_dist = moved.move_dist;
            boat.next_step = moved.next_step;
        }
    } else {
        me.delta = Vec3::default();
        boat.delta_rotation = 0.0;
    }

    for _ in 0..2 {
        let mut triggers = me.apply_effects_from_blocks(ctx.blocks());
        let columns = triggers.take_bubble_columns();
        if triggers.has_fire_damage() {
            if let super::EntityKind::Boat(active) = &mut me.kind {
                boat.damage = active.damage;
                boat.hurt_time = active.hurt_time;
                boat.hurt_dir = active.hurt_dir;
                std::mem::swap(&mut **active, &mut boat);
            }
            if triggers.emit_contact(me, ctx) {
                return;
            }
            if let super::EntityKind::Boat(active) = &mut me.kind {
                std::mem::swap(&mut **active, &mut boat);
                active.damage = boat.damage;
                active.hurt_time = boat.hurt_time;
                active.hurt_dir = boat.hurt_dir;
            }
        } else {
            triggers.emit(me, ctx);
        }
        for (pos, down) in columns {
            bubble_column_inside(&mut boat, me, ctx, pos, down);
        }
    }
    tick_bubble_column(&mut boat, me, ctx);

    for index in 0..2 {
        let paddling = if index == 0 {
            boat.paddle_left
        } else {
            boat.paddle_right
        };
        if paddling {
            let before = f64::from(boat.paddle_positions[index] % 6.283_185_5_f32);
            let after = f64::from((boat.paddle_positions[index] + PADDLE_SPEED) % 6.283_185_5_f32);
            // 静音的船整段跳过；`getPaddleSound()` 重新 `getStatus()`，空中没有声音也不取数。
            // A silent boat skips it all; `getPaddleSound()` re-runs `getStatus()`, and in the
            // air there is no sound and no draw.
            if !boat.silent && before <= PADDLE_SOUND_TIME && after >= PADDLE_SOUND_TIME {
                let sound = match get_status(&mut boat, me, ctx.blocks()) {
                    Status::InWater | Status::UnderWater | Status::UnderFlowingWater => {
                        Some("minecraft:entity.boat.paddle_water")
                    }
                    Status::OnLand => Some("minecraft:entity.boat.paddle_land"),
                    Status::InAir => None,
                };
                if let Some(sound) = sound {
                    // `getViewVector(1)`：左桨在 `(+z, -x)`，右桨在 `(-z, +x)`。
                    // `getViewVector(1)`: the left paddle sits at `(+z, -x)`, the right at
                    // `(-z, +x)`.
                    let view = Vec3::view_vector(me.y_rot, 0.0);
                    let (dx, dz) = if index == 1 {
                        (-view.z, view.x)
                    } else {
                        (view.z, -view.x)
                    };
                    let pitch = 0.8 + 0.4 * me.random.next_float();
                    ctx.emit(
                        Command::PlaySound {
                            sound: mc_bamboo_data::sounds::sound_event(sound),
                            source: mc_bamboo_data::sounds::NEUTRAL,
                            position: Vec3::new(
                                me.position.x + dx,
                                me.position.y,
                                me.position.z + dz,
                            ),
                            volume: 1.0,
                            pitch,
                        },
                        me,
                    );
                }
            }
            boat.paddle_positions[index] += PADDLE_SPEED;
        } else {
            boat.paddle_positions[index] = 0.0;
        }
    }

    // `AbstractBoat.tick` 第 9 步：`getBoundingBox().inflate(0.2, -0.01, 0.2)`
    // 内的实体，满足 boarding 条件的 `startRiding(this)`，其余走
    // `AbstractBoat.push(entity)`。`Entity.push` 两边都推，船自己没乘客时
    // （`!isVehicle()`）也被反推。
    let my_box = me.bounding_box();
    let push_box = my_box.inflate(0.2, -0.01, 0.2);
    let self_pushable = me.passengers.is_empty();
    let max_passengers = if boat.is_chest() { 1 } else { 2 };
    // 服务端且控制者不是玩家时才拉动物上船（`getControllingPassenger()`）。
    let can_board = !first_passenger_is_player(me);
    // 推挤名单里座位已满才落选的上船候选记 `spare`：落地时若前面的候选没上成、空出座位，
    // 它就补上，否则照常推挤。 / Boarding candidates left out only for lack of seats are
    // `spare` in the push list: at commit they take a seat a failed candidate freed, else
    // they are pushed as before.
    let mut push_targets: Vec<(EntityUid, bool, bool)> = Vec::new();
    let mut board_targets: Vec<(EntityUid, bool)> = Vec::new();
    // `EntitySelector.pushableBy(this)` 的队伍一半：船自己的队伍（按实体号导出的 UUID）
    // 和对方的碰撞规则。上船和推挤用的是同一张名单，都要先过这一关。
    // The team half of `EntitySelector.pushableBy(this)`: the boat's own team (by the
    // UUID derived from its entity id) against the other's collision rule. Boarding and
    // pushing share that list, so both pass this gate first.
    let view = ctx.blocks();
    let teams = super::mob::living::PushTeams::of_team(view, || view.entity_team(&me.uuid));
    ctx.for_each_other_in(push_box, &mut |public| {
        let pushable = super::minecart::is_pushable(public, view);
        if !pushable
            || public.removed
            || me.passengers.contains(&public.uid)
            || !teams.allows_entity(public, view)
        {
            return;
        }
        let other_box = public.bounding_box();
        // `AbstractBoat.push` 的高度门控：对方是船时比它的 minY 与本船 maxY，
        // 不是船时比它的 minY 与本船 minY。
        let pushable = if matches!(public.kind, KindPublic::Boat(_)) {
            other_box.min_y < my_box.max_y
        } else {
            other_box.min_y <= my_box.min_y
        };
        // 官方 boarding 分支：`passengers.size() < max && !entity.isPassenger()
        // && hasEnoughSpaceFor(entity) && entity instanceof LivingEntity
        // && !entity.is(CANNOT_BE_PUSHED_ONTO_BOATS)`。
        if can_board
            && !boat.eye_in_water
            && public.vehicle.is_none()
            && let KindPublic::Mob(mob) = &public.kind
            && !mob
                .mob_type
                .in_entity_tag("minecraft:cannot_be_pushed_onto_boats")
            && other_box.max_x - other_box.min_x < 1.375
        {
            if me.passengers.len() + board_targets.len() < max_passengers {
                // `canRide` 因上船冷却拒绝时，既不占乘客名额，也不走推挤分支。
                // A boarding cooldown makes `canRide` fail without reserving a seat or pushing.
                if public.boarding_cooldown <= 0 {
                    board_targets.push((public.uid, pushable));
                }
                return;
            }
            // 座位已满时官方走推挤；能上船的记成补位候选。
            // With every seat taken vanilla pushes; one that could board is a spare.
            if public.boarding_cooldown <= 0 {
                push_targets.push((public.uid, true, pushable));
                return;
            }
        }
        if pushable {
            push_targets.push((public.uid, false, true));
        }
    });
    let mut players = Vec::new();
    view.for_each_player(&mut |player| {
        if player.alive
            && !player.spectator
            && player.position.y <= my_box.min_y
            && super::minecart::player_bounds(player).intersects(push_box)
            && !me.passengers.contains(&player.uid)
            && !view.player_on_climbable(player)
            && teams.allows(player.team, view)
            && let Some((dx, dz)) = super::mob::living::push_amount(me.position, player.position)
        {
            players.push((player.uid, Vec3::new(dx, 0.0, dz)));
        }
    });
    let from = me.position;
    // 精确驱动的上船命令当场落地，乘客名单马上变；并行驱动要到落地才挂上。下面推玩家时
    // 按「这一刻有生物上船」算，两个驱动都不再把船推回去。
    // The precise driver lands boarding at once and the passenger list changes right away; the
    // parallel driver links riders at commit. The player push below counts a mob boarding this
    // tick, so neither driver pushes the boat back.
    let mut boarding = false;
    for (uid, pushable) in board_targets {
        if super::hooks::active(super::hooks::RIDE)
            && super::hooks::ride_detached(
                me,
                me.kind.entity_type(),
                uid,
                me.id,
                true,
                super::hooks::RideReason::Voluntary,
            )
        {
            continue;
        }
        boarding = true;
        ctx.emit(
            Command::BoardBoat {
                passenger: uid,
                push: pushable.then_some((from, self_pushable)),
            },
            me,
        );
    }
    for (uid, spare, pushable) in push_targets {
        let command = if spare {
            Command::BoardBoat {
                passenger: uid,
                push: pushable.then_some((from, self_pushable)),
            }
        } else {
            Command::PushMob {
                other: uid,
                from,
                self_pushable,
            }
        };
        ctx.emit(command, me);
    }
    for (target, push) in players {
        if me.passengers.is_empty() && !boarding {
            me.delta = me.delta.subtract(push);
        }
        ctx.emit(Command::ContactPush { target, push }, me);
    }
    if let super::EntityKind::Boat(boat_box) = &mut me.kind {
        boat.damage = boat_box.damage;
        boat.hurt_time = boat_box.hurt_time;
        boat.hurt_dir = boat_box.hurt_dir;
        **boat_box = boat;
    }
}

/// `Command::BoardBoat` 落地：持岛线程按当前状态复核 `entity.startRiding(this)` 的条件。船还在、
/// 还有座位，乘客还在、没有在骑、不会成环，才把两边挂上。并行驱动里两条船可能按刻初快照
/// 挑中同一头生物，落地按 uid 升序，先落地的上船，和精确驱动先 tick 的船先上一致。复核失败
/// 返回假，调用方照官方改走 `push(entity)`。
///
/// Land `Command::BoardBoat`: the island thread rechecks `entity.startRiding(this)` against the
/// current state. Both sides are linked only while the boat stands with a free seat and the
/// passenger stands, rides nothing and would not close a loop. On the parallel driver two
/// boats may pick the same mob from the tick-start snapshot; landing goes by ascending uid, so
/// the first to land boards it, as the first boat to tick does on the precise driver. A
/// failed recheck returns false and the caller pushes instead, as vanilla does.
pub(super) fn board_at_commit(
    me: &mut Entity,
    passenger: EntityUid,
    world: &mut crate::world::World,
) -> bool {
    let super::EntityKind::Boat(boat) = &me.kind else {
        return false;
    };
    let max_passengers = if boat.is_chest() { 1 } else { 2 };
    if me.removed || me.passengers.len() >= max_passengers || me.passengers.contains(&passenger) {
        return false;
    }
    let table = world.level().entities_table();
    if !table
        .public_at(passenger)
        .is_some_and(|rider| !rider.removed && rider.vehicle.is_none())
    {
        return false;
    }
    let mut at = me.vehicle;
    while let Some(uid) = at {
        if uid == passenger {
            return false;
        }
        at = table.public_at(uid).and_then(|public| public.vehicle);
    }
    // `addPassenger`：生物乘客追加到名单末尾，名单随本地状态写回实体。
    // `addPassenger`: a mob passenger goes to the end of the list, written back with the boat.
    super::riding::add_passenger(&mut me.passengers, passenger, false);
    let vehicle = me.id;
    world.with_entity_mut(passenger, &mut |rider| {
        rider.vehicle = Some(vehicle);
        // `Shulker.startRiding`：潜影贝上船前先贴到下面。
        // `Shulker.startRiding`: a shulker sits on its bottom face before boarding.
        super::mob::shulker::on_start_riding(rider);
    });
    world.finish_vehicle_pickup(me.position, passenger, vehicle);
    true
}

/// `getStatus`：`isUnderwater` → `checkInWater` → 地面摩擦 → `IN_AIR`。
fn get_status(boat: &mut Boat, me: &Entity, view: &dyn BlockView) -> Status {
    if let Some(status) = is_underwater(me, view) {
        boat.water_level = me.bounding_box().max_y;
        return status;
    }
    if check_in_water(boat, me, view) {
        return Status::InWater;
    }
    let ground = get_ground_friction(me, view);
    if ground > 0.0 {
        boat.land_friction = ground;
        return Status::OnLand;
    }
    Status::InAir
}

/// `isUnderwater`：AABB 顶面之上还有水源格 → `UNDER_WATER`；有流动水 →
/// `UNDER_FLOWING_WATER`；否则返回 `None`。
fn is_underwater(me: &Entity, view: &dyn BlockView) -> Option<Status> {
    let bb = me.bounding_box();
    let ceiling = bb.max_y + 0.001;
    let (x0, x1) = (mth::floor(bb.min_x), mth::ceil(bb.max_x));
    let (y0, y1) = (mth::floor(bb.max_y), mth::ceil(ceiling));
    let (z0, z1) = (mth::floor(bb.min_z), mth::ceil(bb.max_z));
    let mut source = false;
    for x in x0..x1 {
        for y in y0..y1 {
            for z in z0..z1 {
                let pos = BlockPos::new(x, y, z);
                let fluid = view.fluid_state(pos);
                if !fluid.is_tagged(fluid_tags::WATER) {
                    continue;
                }
                let top = (y as f32) + view.fluid_height(fluid, pos);
                if ceiling < f64::from(top) {
                    if fluid.is_source() {
                        source = true;
                    } else {
                        return Some(Status::UnderFlowingWater);
                    }
                }
            }
        }
    }
    source.then_some(Status::UnderWater)
}

/// `checkInWater`：扫 AABB 里的水，把 `waterLevel` 记成最高水面，返回船底是否浸在水里。
fn check_in_water(boat: &mut Boat, me: &Entity, view: &dyn BlockView) -> bool {
    let bb = me.bounding_box();
    let (x0, x1) = (mth::floor(bb.min_x), mth::ceil(bb.max_x));
    let (y0, y1) = (mth::floor(bb.min_y), mth::ceil(bb.min_y + 0.001));
    let (z0, z1) = (mth::floor(bb.min_z), mth::ceil(bb.max_z));
    let mut found = false;
    boat.water_level = -f64::MAX;
    for x in x0..x1 {
        for y in y0..y1 {
            for z in z0..z1 {
                let pos = BlockPos::new(x, y, z);
                let fluid = view.fluid_state(pos);
                if !fluid.is_tagged(fluid_tags::WATER) {
                    continue;
                }
                let top = (y as f32) + view.fluid_height(fluid, pos);
                boat.water_level = boat.water_level.max(f64::from(top));
                if bb.min_y < f64::from(top) {
                    found = true;
                }
            }
        }
    }
    found
}

/// `getWaterLevelAbove`：从 AABB 顶面逐层向上找第一层水面没到顶的水位。
fn get_water_level_above(boat: &Boat, me: &Entity, view: &dyn BlockView) -> f32 {
    let bb = me.bounding_box();
    let (x0, x1) = (mth::floor(bb.min_x), mth::ceil(bb.max_x));
    let (z0, z1) = (mth::floor(bb.min_z), mth::ceil(bb.max_z));
    let y0 = mth::floor(bb.max_y);
    let y1 = mth::ceil(bb.max_y - boat.last_yd);
    for y in y0..y1 {
        let mut max_height = 0.0f32;
        'columns: for x in x0..x1 {
            for z in z0..z1 {
                let pos = BlockPos::new(x, y, z);
                let fluid = view.fluid_state(pos);
                if fluid.is_tagged(fluid_tags::WATER) {
                    max_height = max_height.max(view.fluid_height(fluid, pos));
                }
                if max_height >= 1.0 {
                    break 'columns;
                }
            }
        }
        if max_height < 1.0 {
            return (y as f32) + max_height;
        }
    }
    (y1 + 1) as f32
}

/// `getGroundFriction`：底部薄片碰到的方块摩擦均值；无碰撞块时是 NaN，
/// `getStatus` 里 `NaN > 0` 为假，与官方一致。
fn get_ground_friction(me: &Entity, view: &dyn BlockView) -> f32 {
    let bb = me.bounding_box();
    // 官方底部薄片 `(minX, minY-0.001, minZ, maxX, minY, maxZ)`。
    let thin = Aabb::new(
        bb.min_x,
        bb.min_y - 0.001,
        bb.min_z,
        bb.max_x,
        bb.min_y,
        bb.max_z,
    );
    // 逐格扫描的范围比薄片大一圈；外圈边界由下面的角落 / 外圈规则排除。
    let (x0, x1) = (mth::floor(thin.min_x) - 1, mth::ceil(thin.max_x) + 1);
    let (y0, y1) = (mth::floor(thin.min_y) - 1, mth::ceil(thin.max_y) + 1);
    let (z0, z1) = (mth::floor(thin.min_z) - 1, mth::ceil(thin.max_z) + 1);
    // `state.getCollisionShape(level, pos)` 走空上下文。
    let context = CollisionContext::Empty;
    let mut sum = 0.0f32;
    let mut count = 0i32;
    for x in x0..x1 {
        let edge_x = x == x0 || x == x1 - 1;
        for z in z0..z1 {
            let edge_z = z == z0 || z == z1 - 1;
            // x / z 都在外圈时整列跳过。
            let corners = i32::from(edge_x) + i32::from(edge_z);
            if corners == 2 {
                continue;
            }
            for y in y0..y1 {
                // 有一个方向在外圈时，y 的外圈两层也跳过。
                if corners > 0 && (y == y0 || y == y1 - 1) {
                    continue;
                }
                let pos = BlockPos::new(x, y, z);
                let state = view.block_state(pos);
                if state.is(blocks::LILY_PAD) {
                    continue;
                }
                // `Shapes.joinIsNotEmpty(state.getCollisionShape(...).move(pos),
                // shape, AND)`：把这一格的碰撞形状平移到世界坐标后与薄片求交。
                let boxes = crate::shape::block_collision_boxes(
                    state,
                    pos,
                    context,
                    view.moving_piston_shape(pos).as_deref(),
                    view.shulker_box_shape(pos),
                );
                let meets = boxes.iter().any(|bounds| {
                    bounds
                        .moved(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z))
                        .intersects(thin)
                });
                if !meets {
                    continue;
                }
                sum += friction(state);
                count += 1;
            }
        }
    }
    // 官方是 `f10 / (float)i11`：没有碰撞块时 0/0 = NaN，`getStatus` 里
    // `NaN > 0` 为假，正好等价于 IN_AIR。
    sum / count as f32
}

/// `floatBoat`：按状态算这一刻的加速度和阻力，必要时把船直接抬到水面。
fn float_boat(boat: &mut Boat, me: &mut Entity, view: &dyn BlockView, had_status: bool) {
    let mut gravity = -DEFAULT_GRAVITY;
    let mut lift = 0.0f64;
    // 官方初值 `0.05f` 在走完状态分支前从不会被读：每个分支都会覆盖它。
    // Vanilla's `0.05f` initial value is never read: every status branch overwrites it.
    let drag: f32;
    let bb = me.bounding_box();
    let height = f64::from(me.dimensions.1);
    if had_status
        && boat.old_status == Status::InAir
        && boat.status != Status::InAir
        && boat.status != Status::OnLand
    {
        boat.water_level = me.y_at(1.0);
        let above = get_water_level_above(boat, me, view);
        let target = f64::from(above - me.dimensions.1) + 0.101;
        let dy = target - me.position.y;
        let moved = Aabb::new(
            bb.min_x,
            bb.min_y + dy,
            bb.min_z,
            bb.max_x,
            bb.max_y + dy,
            bb.max_z,
        );
        if view
            .block_collisions(moved, me.collision_context())
            .is_empty()
        {
            me.position = Vec3::new(me.position.x, target, me.position.z);
            me.delta = me.delta.multiply(1.0, 0.0, 1.0);
            boat.last_yd = 0.0;
        }
        boat.status = Status::InWater;
        return;
    }
    match boat.status {
        Status::InWater => {
            lift = (boat.water_level - me.position.y) / height;
            drag = 0.9;
        }
        Status::UnderFlowingWater => {
            gravity = -0.0007;
            drag = 0.9;
        }
        Status::UnderWater => {
            lift = 0.009_999_999_776_482_582;
            drag = 0.45;
        }
        Status::InAir => {
            drag = 0.9;
        }
        Status::OnLand => {
            drag = boat.land_friction;
            if first_passenger_is_player(me) {
                boat.land_friction /= 2.0;
            }
        }
    }
    me.delta = Vec3::new(
        me.delta.x * f64::from(drag),
        me.delta.y + gravity,
        me.delta.z * f64::from(drag),
    );
    boat.delta_rotation *= drag;
    if lift > 0.0 {
        let y = (me.delta.y + lift * (DEFAULT_GRAVITY / 0.65)) * 0.75;
        me.delta = Vec3::new(me.delta.x, y, me.delta.z);
    }
}

/// `BubbleColumnBlock.entityInside`：上方没有碰撞箱也没有流体时是 `onAboveBubbleColumn`，
/// 否则是 `Entity.onInsideBubbleColumn`（船没覆写）。
///
/// `BubbleColumnBlock.entityInside`: `onAboveBubbleColumn` when the block above has neither
/// a collision shape nor a fluid, otherwise `Entity.onInsideBubbleColumn` (not overridden).
fn bubble_column_inside(
    boat: &mut Boat,
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    pos: BlockPos,
    down: bool,
) {
    if !super::bubble_column::open_above(ctx.blocks(), pos) {
        // `handleOnInsideBubbleColumn`：`canSimulateMovement()` 对船就是控制者不是玩家。
        // `handleOnInsideBubbleColumn`: for a boat `canSimulateMovement()` means no player drives.
        if !first_passenger_is_player(me) {
            me.delta = super::bubble_column::entity_speed(me.delta, down, false);
        }
        me.reset_fall_distance();
        return;
    }
    // `AbstractBoat.onAboveBubbleColumn`。
    boat.is_above_bubble_column = true;
    boat.bubble_column_direction_is_down = down;
    if boat.bubble_time == 0 {
        boat.bubble_time = BUBBLE_TIME;
    }
    // `AbstractBoat.isUnderWater()` 覆写成看这一刻的 `status`。
    // `AbstractBoat.isUnderWater()` is overridden to read this tick's `status`.
    if matches!(boat.status, Status::UnderWater | Status::UnderFlowingWater) {
        return;
    }
    if me.random.next_int_bounded(100) != 0 {
        return;
    }
    // 服务端的 `playLocalSound` 和 `addParticle` 什么都不做，但参数照样取了三次随机：
    // 音调、粒子 x、粒子 z。
    // On the server `playLocalSound` and `addParticle` do nothing, yet their arguments
    // still draw three floats: the pitch, the particle x and the particle z.
    let _ = me.random.next_float();
    let _ = me.random.next_float();
    let _ = me.random.next_float();
    // `gameEvent(SPLASH, getControllingPassenger())`：船的控制者只可能是第一名玩家乘客。
    // A boat's controlling passenger can only be a first passenger that is a player.
    let source_entity = me
        .passengers
        .first()
        .copied()
        .filter(|_| first_passenger_is_player(me));
    ctx.emit(
        Command::GameEvent {
            event: crate::game_event::GameEvent::Splash,
            position: me.position,
            context: crate::game_event::dispatch::EventContext {
                source_entity,
                ..Default::default()
            },
        },
        me,
    );
}

/// `tickBubbleColumn`：气泡时间到点后施加向上 / 向下的气泡冲量。
fn tick_bubble_column(boat: &mut Boat, me: &mut Entity, ctx: &mut dyn EntityCtx) {
    if !boat.is_above_bubble_column {
        boat.bubble_time = 0;
    }
    if boat.bubble_time > 0 {
        boat.bubble_time -= 1;
        let elapsed = BUBBLE_TIME - boat.bubble_time - 1;
        if elapsed > 0 && boat.bubble_time == 0 {
            boat.bubble_time = 0;
            let down = boat.bubble_column_direction_is_down;
            if down {
                // `ejectPassengers()`：清乘客名单，把被甩的乘客交给游戏层。
                let ejected = std::mem::take(&mut me.passengers).into_vec();
                ctx.emit(Command::BoatBubbleEvent { event: 71, ejected }, me);
            } else {
                ctx.emit(
                    Command::BoatBubbleEvent {
                        event: 72,
                        ejected: Vec::new(),
                    },
                    me,
                );
            }
            handle_bubble_column_effect(me, down);
        }
        // 字节码只在 `bubbleTime > 0` 这一刻把 `isAboveBubbleColumn` 置回 false。
        boat.is_above_bubble_column = false;
    }
}

/// `handleBubbleColumnEffect`。
fn handle_bubble_column_effect(me: &mut Entity, down: bool) {
    if down {
        me.delta = me.delta.add(Vec3::new(0.0, -0.7, 0.0));
    } else {
        me.delta = Vec3::new(me.delta.x, 0.6, me.delta.z);
    }
}

/// `Entity.updateFluidInteraction` 的水流推动部分：扫 AABB 内每个水格，累加
/// `flow_vector`，用累积的水面高度（Java `Math.max`）缩放不足 0.4 的推力，
/// 最后 `apply_current`。同时分别记下 `isInFluid(WATER)` 与
/// `isEyeInFluid(WATER)` 两个独立状态。
///
/// The water-current half of `Entity.updateFluidInteraction`: scan water cells,
/// accumulate `flow_vector`, scale by the accumulated (Java max) fluid height
/// below 0.4, and apply the current. It also records the two separate
/// `isInFluid(WATER)` and `isEyeInFluid(WATER)` states.
///
/// 返回这一刻是否刚碰到水（`!wasTouchingWater && !firstTick`），调用方据此溅水；以及同一次
/// 扫描里的 `isInFluid(LAVA)`（有岩浆面不低于盒底）。
/// Returns whether the boat just touched water (`!wasTouchingWater && !firstTick`), for the
/// caller's splash, and `isInFluid(LAVA)` from the same scan (a lava surface at or above the
/// bottom of the box).
#[must_use]
fn apply_water_current(boat: &mut Boat, me: &mut Entity, view: &dyn BlockView) -> (bool, bool) {
    let bounds = me.bounding_box().deflated(0.001);
    let x0 = mth::floor(bounds.min_x);
    let x1 = mth::ceil(bounds.max_x) - 1;
    let y0 = mth::floor(bounds.min_y);
    let y1 = mth::ceil(bounds.max_y) - 1;
    let z0 = mth::floor(bounds.min_z);
    let z1 = mth::ceil(bounds.max_z) - 1;
    // `hasFluidAndLoaded`：任何一个相关区块没加载就整段跳过。
    if !fluid_area_loaded(view, x0 - 1, y0, z0 - 1, x1 + 1, z1 + 1) {
        return (false, false);
    }
    let entity_min_y = me.position.y;
    let mut in_lava = false;
    let block_x = mth::floor(me.position.x);
    let block_z = mth::floor(me.position.z);
    // `Entity.getEyePosition()`：船的 `eyeHeight` 是官方 `EntityTypes` 里的
    // 0.5625（等于实体高度），不是 `EntityDimensions` 默认的 `height * 0.85`。
    let eye = me.position.y + f64::from(me.eye_height());
    let mut eyes_inside = false;
    let mut current = Vec3::default();
    let mut height = 0.0f64;
    let mut count = 0i32;
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let pos = BlockPos::new(x, y, z);
                let fluid = view.fluid_state(pos);
                if fluid.is_empty() {
                    continue;
                }
                if !fluid.is_tagged(fluid_tags::WATER) {
                    in_lava = in_lava
                        || (fluid.is_lava()
                            && f64::from(y) + f64::from(view.fluid_height(fluid, pos))
                                >= bounds.min_y);
                    continue;
                }
                let fy = f64::from(y);
                let top = fy + f64::from(view.fluid_height(fluid, pos));
                if top < bounds.min_y {
                    continue;
                }
                // `Entity.updateFluidInteraction` 的 eye tracker：眼睛落在这一格
                // 水面下方时记 `eyes_inside`，供 `isEyeInFluid(WATER)` 判定。
                if x == block_x && z == block_z && eye >= fy {
                    let camera = fy + f64::from(camera_height(view, fluid, pos));
                    if eye <= camera {
                        eyes_inside = true;
                    }
                }
                height = mth::java_max(top - entity_min_y, height);
                let mut flow = flow_vector(view, pos, fluid);
                if height < 0.4 {
                    flow = flow.scale(height);
                }
                current = current.add(flow);
                count += 1;
            }
        }
    }
    // `isInFluid(WATER)` = `getFluidHeight(WATER) > 0`，记在 `Entity.in_water`；
    // `isEyeInFluid(WATER)` 是独立的眼睛跟踪器状态，记在船上，供
    // `canAddPassenger` 的 `!isEyeInFluid(WATER)` 门控。
    let in_water = height > 0.0;
    let splashed = in_water && !me.in_water && !me.first_tick;
    me.in_water = in_water;
    boat.eye_in_water = eyes_inside;
    // `isPushedByFluid()` 为真且碰到水才施力。
    if height > 0.0 && count > 0 {
        apply_current(me, &current, 0.014);
    }
    (splashed, in_lava)
}

/// `FlowingFluid.getFlow` 用的相机高度：水源且上方方块顶面结实时为 1.0，
/// 否则是流体自身高度。
fn camera_height(view: &dyn BlockView, fluid: FluidState, pos: BlockPos) -> f32 {
    if fluid.is_source()
        && view
            .block_state(pos.above())
            .is_face_sturdy(Direction::Down, SupportType::Full)
    {
        1.0
    } else {
        view.fluid_height(fluid, pos)
    }
}

/// `Entity.updateFluidInteraction` 的加载检查：按区块坐标逐格看。
fn fluid_area_loaded(view: &dyn BlockView, x0: i32, y0: i32, z0: i32, x1: i32, z1: i32) -> bool {
    for chunk_z in (z0 >> 4)..=(z1 >> 4) {
        for chunk_x in (x0 >> 4)..=(x1 >> 4) {
            let probe = BlockPos::new(
                chunk_x << 4,
                y0.max(view.min_y()).min(view.max_y()),
                chunk_z << 4,
            );
            if !view.is_loaded(probe) {
                return false;
            }
        }
    }
    true
}

/// `AbstractBoat.positionRider` 末尾的 `clampRotation` / `calculatePassengerBodyYRot`：
/// 动物且满员时身体朝向是船朝向 + 90/270（按乘客 ID 奇偶），否则就是船朝向。
/// 生物乘客把 `yRot`/`yBodyRot` 设成它并 `clampHeadRotationToBody`；其它乘客
/// （玩家）把与船朝向的差限制在 ±105°。
///
/// `AbstractBoat`'s `clampRotation` / `calculatePassengerBodyYRot`: animal
/// passengers at full capacity face the boat yaw plus 90/270; mobs take that
/// body yaw, other passengers are clamped to ±105° around it.
pub fn clamp_passenger_rotation(passenger: &mut Entity, vehicle: &EntityPublic) {
    let KindPublic::Boat(boat) = &vehicle.kind else {
        return;
    };
    let max = if is_chest(boat.entity_type) { 1 } else { 2 };
    let animal = passenger
        .kind
        .mob()
        .is_some_and(|mob| mob.mob_type.is_animal());
    let body_y_rot = if animal && vehicle.passengers.len() == max {
        let offset = if passenger.id.rem_euclid(2) == 0 {
            90.0
        } else {
            270.0
        };
        vehicle.yaw + offset
    } else {
        vehicle.yaw
    };
    if passenger.kind.mob().is_some() {
        // `AbstractBoat.clampRotation` 的 Mob 分支：`setYRot(bodyYRot)` 后
        // `Mob.clampHeadRotationToBody()`（字节码 1831，limit = getMaxHeadYRot() = 75）。
        passenger.y_rot = body_y_rot;
        if let Some(mob) = passenger.kind.mob_mut() {
            mob.y_body_rot = body_y_rot;
            let limit = 75.0_f32;
            let head = mob.y_head_rot;
            let delta = mth::wrap_degrees(mob.y_body_rot - head);
            let clamped = mth::clamp_f32(mth::wrap_degrees(mob.y_body_rot - head), -limit, limit);
            mob.y_head_rot = head + delta - clamped;
        }
    } else {
        // `AbstractBoat.clampRotation` 非 Mob 分支：`clamp(diff, -105, 105)`。
        let diff = mth::wrap_degrees(passenger.y_rot - body_y_rot);
        let clamped = mth::clamp_f32(diff, -105.0, 105.0);
        passenger.y_rot = passenger.y_rot + clamped - diff;
    }
}

/// 第一乘客是不是玩家：玩家 ID 从 1 起，实体 ID 从 `FIRST_ENTITY_ID` 起。
pub(crate) fn first_passenger_is_player(me: &Entity) -> bool {
    me.passengers
        .first()
        .is_some_and(|&uid| uid < super::FIRST_ENTITY_ID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::FIRST_ENTITY_ID;
    use crate::{
        BlockGameRules, BlockHit,
        shape::CollisionContext,
        state::{BlockState, FluidState, SupportType},
    };
    use mc_bamboo_core::{Direction, LightLayer};
    use mc_bamboo_data::registries::entity_type as ids;

    /// `AbstractBoat` 的 `Leashable` 覆写：`supportQuadLeash`=true、
    /// `getLeashOffset` / `getQuadLeashOffsets` / `getQuadLeashHolderOffsets`
    /// 的偏移（复用 `create_quad_leash_offsets`），以及 `isMobControlled`
    /// （第一名乘客是生物）。
    #[test]
    fn boat_leash_offsets_and_quad_support_match_vanilla() {
        let (wf, hf) = (1.375_f32, 0.5625_f32);
        assert!(supports_quad_leash());

        // `Vec3(0, 0.88f * bbHeight, 0.64f * bbWidth)`：f32 乘完再提升。
        let single = leash_offset(wf, hf);
        assert_eq!(single.x, 0.0);
        assert_eq!(single.y, f64::from(0.88_f32 * hf));
        assert_eq!(single.z, f64::from(0.64_f32 * wf));

        // `createQuadLeashOffsets(w,h, 0.0, 0.64, 0.382, 0.88)`：
        // A=0, B=0.64w, C=0.382w, D=0.88h。
        let (w, h) = (f64::from(wf), f64::from(hf));
        let (a, b, c, d) = (0.0, 0.64 * w, 0.382 * w, 0.88 * h);
        let expected = [
            (-c, d, b + a),
            (-c, d, -b + a),
            (c, d, -b + a),
            (c, d, b + a),
        ];
        for (got, want) in quad_leash_offsets(wf, hf).iter().zip(expected.iter()) {
            assert_eq!((got.x, got.y, got.z), *want);
        }

        // holder 侧默认 `createQuadLeashOffsets(w,h, 0.0, 0.5, 0.5, 0.0)`。
        let holder = quad_leash_holder_offsets(wf, hf);
        assert_eq!(
            (holder[0].x, holder[0].y, holder[0].z),
            (-0.5 * w, 0.0, 0.5 * w)
        );

        use crate::entity::{EntityStore, mob::MobType};
        let mut entities = EntityStore::with_next_id(FIRST_ENTITY_ID);
        let rider = entities.spawn(Entity::cow(Vec3::default()));
        let stand = entities.spawn(Entity::by_mob_type(MobType::ArmorStand, Vec3::default()));
        let item = entities.spawn(Entity::experience_orb(Vec3::default(), 1));
        assert!(is_mob_controlled(&entities, &[rider, 1]));
        assert!(!is_mob_controlled(&entities, &[1, rider]));
        assert!(!is_mob_controlled(&entities, &[]));
        assert!(!is_mob_controlled(&entities, &[stand, rider]));
        assert!(!is_mob_controlled(&entities, &[item]));
    }

    /// 空世界：没有方块、流体、漏斗，全部区块都加载。`floatBoat` 只在
    /// 「空中→水/陆」分支用方块视图，这里四个场景都把 `old_status` 设成
    /// 和 `status` 相同，不会走到那个分支。
    struct EmptyView;

    impl BlockView for EmptyView {
        fn block_state(&self, _: BlockPos) -> BlockState {
            BlockState::AIR
        }
        fn moving_piston_shape(&self, _: BlockPos) -> Option<Vec<Aabb>> {
            None
        }
        fn shulker_box_shape(&self, _: BlockPos) -> Option<Aabb> {
            None
        }
        fn fluid_state(&self, _: BlockPos) -> FluidState {
            BlockState::AIR.fluid()
        }
        fn block_collisions(&self, _: Aabb, _: CollisionContext) -> Vec<(BlockPos, Vec<Aabb>)> {
            Vec::new()
        }
        fn find_supporting_block(&self, _: Vec3, _: Aabb, _: CollisionContext) -> Option<BlockPos> {
            None
        }
        fn clip_fall_damage_resetting(&self, _: Vec3, _: Vec3) -> bool {
            false
        }
        fn clip_collider_source_water(
            &self,
            _: Vec3,
            _: Vec3,
            _: CollisionContext,
        ) -> Option<BlockHit> {
            None
        }
        fn clip_collider(&self, _: Vec3, _: Vec3, _: CollisionContext) -> Option<BlockHit> {
            None
        }
        fn is_face_sturdy(&self, _: BlockPos, _: Direction, _: SupportType) -> bool {
            false
        }
        fn is_loaded(&self, _: BlockPos) -> bool {
            true
        }
        fn is_in_world_bounds(&self, _: BlockPos) -> bool {
            true
        }
        fn min_y(&self) -> i32 {
            -64
        }
        fn max_y(&self) -> i32 {
            320
        }
        fn brightness(&self, _: LightLayer, _: BlockPos) -> i32 {
            15
        }
        fn block_game_rules(&self) -> BlockGameRules {
            BlockGameRules::vanilla()
        }
        fn fluid_height(&self, _: FluidState, _: BlockPos) -> f32 {
            0.0
        }
        fn any_hopper_in(&self, _: BlockPos, _: BlockPos) -> bool {
            false
        }
    }

    fn scenario(status: Status) -> (Entity, Boat) {
        let mut me = Entity::boat(ids::OAK_BOAT, Vec3::new(0.0, 64.0, 0.0));
        me.delta = Vec3::new(1.0, 0.5, -1.0);
        let mut boat = Boat::new(ids::OAK_BOAT);
        boat.status = status;
        boat.old_status = status;
        boat.delta_rotation = 2.0;
        boat.water_level = 64.5;
        (me, boat)
    }

    #[test]
    fn in_air_uses_0_9_drag_and_gravity() {
        let (mut me, mut boat) = scenario(Status::InAir);
        float_boat(&mut boat, &mut me, &EmptyView, true);
        assert_eq!(me.delta.x, f64::from(0.9_f32));
        assert_eq!(me.delta.y, 0.5 - 0.04);
        assert_eq!(me.delta.z, -f64::from(0.9_f32));
        assert_eq!(boat.delta_rotation, 2.0 * 0.9_f32);
    }

    #[test]
    fn under_water_uses_0_45_drag_and_0_01_lift() {
        let (mut me, mut boat) = scenario(Status::UnderWater);
        float_boat(&mut boat, &mut me, &EmptyView, true);
        let expected_y = (0.5 - 0.04 + 0.009_999_999_776_482_582_f64 * (0.04 / 0.65)) * 0.75;
        assert_eq!(me.delta.x, f64::from(0.45_f32));
        assert_eq!(me.delta.y, expected_y);
        assert_eq!(me.delta.z, -f64::from(0.45_f32));
        assert_eq!(boat.delta_rotation, 2.0 * 0.45_f32);
    }

    #[test]
    fn under_flowing_water_uses_0_9_drag_and_small_gravity() {
        let (mut me, mut boat) = scenario(Status::UnderFlowingWater);
        float_boat(&mut boat, &mut me, &EmptyView, true);
        assert_eq!(me.delta.x, f64::from(0.9_f32));
        assert_eq!(me.delta.y, 0.5 - 0.0007);
        assert_eq!(me.delta.z, -f64::from(0.9_f32));
        assert_eq!(boat.delta_rotation, 2.0 * 0.9_f32);
    }

    #[test]
    fn in_water_uses_0_9_drag_and_water_level_lift() {
        let (mut me, mut boat) = scenario(Status::InWater);
        float_boat(&mut boat, &mut me, &EmptyView, true);
        let lift = (boat.water_level - me.position.y) / f64::from(me.dimensions.1);
        let expected_y = (0.5 - 0.04 + lift * (0.04 / 0.65)) * 0.75;
        assert_eq!(me.delta.x, f64::from(0.9_f32));
        assert_eq!(me.delta.y, expected_y);
        assert_eq!(me.delta.z, -f64::from(0.9_f32));
        assert_eq!(boat.delta_rotation, 2.0 * 0.9_f32);
    }

    /// `AbstractBoat.tick` 第 9 步：船 AABB 里没骑东西、比船窄的动物被拉上船，
    /// 船的乘客名单和动物的 `vehicle` 在同一刻一起更新。
    #[test]
    fn animals_in_the_boat_board_it() {
        use crate::{BlockTicks, World, entity::EntityKind, testing::TestLevel};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let boat = world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5)));
        let cow = world.spawn_entity(Entity::cow(Vec3::new(0.5, 64.0, 0.5)));
        world.tick_entities_kept();
        let passengers = world.entity(boat).and_then(|entity| match &entity.kind {
            EntityKind::Boat(_) => Some(entity.passengers.to_vec()),
            _ => None,
        });
        assert_eq!(passengers, Some(vec![cow]));
        assert_eq!(
            world.entity(cow).and_then(|entity| entity.vehicle),
            Some(boat)
        );
    }

    #[test]
    fn a_boat_waits_for_the_passengers_boarding_cooldown() {
        use crate::{BlockTicks, World, testing::TestLevel};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let position = Vec3::new(0.5, 64.0, 0.5);
        let boat = world.spawn_entity(Entity::boat(ids::OAK_BOAT, position));
        let mut cow = Entity::cow(position);
        cow.boarding_cooldown = 1;
        cow.with_mob(|_, mob| mob.no_ai = true);
        let cow = world.spawn_entity(cow);

        world.tick_entities_kept();
        let passenger = world.entity(cow).expect("the cow is alive");
        assert_eq!(passenger.vehicle, None);
        assert_eq!(passenger.boarding_cooldown, 0);
        assert!(world.entity(boat).unwrap().passengers.is_empty());

        world.tick_entities_kept();
        assert_eq!(world.entity(cow).unwrap().vehicle, Some(boat));
        assert_eq!(world.entity(boat).unwrap().passengers.as_slice(), &[cow]);
    }

    /// `AbstractBoat.tick` 的划桨声：玩家划桨、桨的角度越过 `PADDLE_SOUND_TIME` 的那一刻，在
    /// 左桨旁放 `paddle_land`（船在地上），音高 `0.8 + 0.4 * nextFloat`；静音的船整段跳过，也不
    /// 取随机数。改坏确认：去掉静音门控时第二个断言失败。
    ///
    /// The paddle sound in `AbstractBoat.tick`: on the tick a player's paddle crosses
    /// `PADDLE_SOUND_TIME`, `paddle_land` plays beside the left paddle (the boat is on land) with a
    /// pitch of `0.8 + 0.4 * nextFloat`; a silent boat skips it all, draw included.
    #[test]
    fn a_paddling_boat_plays_the_paddle_sound_unless_silent() {
        use crate::{BlockTicks, Effect, World, entity::EntityKind, testing::TestLevel};

        let run = |silent: bool| {
            let mut level = TestLevel::new();
            for x in -2..=2 {
                for z in -2..=2 {
                    level.set(
                        BlockPos::new(x, 63, z),
                        BlockState(mc_bamboo_data::blocks::STONE),
                    );
                }
            }
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let boat = world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5)));
            world.with_entity_mut(boat, &mut |entity| {
                entity.random = crate::entity::JavaRandom::new(5);
                entity.y_rot = 90.0;
                // 玩家的编号在实体编号之下：第一乘客是玩家时服务端不清桨。
                // Player ids sit below entity ids: with a player first, the server keeps the
                // paddles.
                entity.passengers.push(1);
                if let EntityKind::Boat(data) = &mut entity.kind {
                    data.silent = silent;
                    data.paddle_left = true;
                    data.paddle_positions[0] = 0.5;
                }
            });
            let _ = world.drain_effects();
            let kept = world.tick_one_entity_kept(boat).expect("船还在");
            let sounds: Vec<_> = world
                .drain_effects()
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::Sound {
                        sound,
                        x,
                        y,
                        z,
                        volume,
                        pitch,
                        ..
                    } => Some((sound, x, y, z, volume, pitch)),
                    _ => None,
                })
                .collect();
            (sounds, kept.random)
        };
        let mut expected = crate::entity::JavaRandom::new(5);
        let pitch = 0.8 + 0.4 * expected.next_float();
        let view = Vec3::view_vector(90.0, 0.0);
        let (sounds, mut random) = run(false);
        assert_eq!(
            sounds,
            vec![(
                i32::from(mc_bamboo_data::sounds::sound_event(
                    "minecraft:entity.boat.paddle_land"
                )),
                0.5 + view.z,
                64.0,
                0.5 - view.x,
                1.0,
                pitch,
            )]
        );
        assert_eq!(random.next_long(), expected.next_long());
        let (sounds, mut random) = run(true);
        assert!(sounds.is_empty(), "静音的船不放划桨声");
        assert_eq!(
            random.next_long(),
            crate::entity::JavaRandom::new(5).next_long()
        );
    }

    #[test]
    fn drop_veto_keeps_destroyed_vehicle_removed() {
        use crate::{
            BlockTicks, World,
            entity::{
                hooks::{self, testing},
                mob::DamageSource,
            },
            testing::TestLevel,
        };
        let mut level = TestLevel::new();
        let sink = testing::listen(&mut level, hooks::DROP_ITEM, true);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let source = DamageSource::player(900_000, Vec3::new(0.5, 64., 3.5), false);
        let boat = world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64., 0.5)));
        assert!(world.hurt_vehicle_directly(boat, &source, 5.));
        assert!(world.live_entities().is_empty());
        assert_eq!(testing::kinds(&sink), [ids::OAK_BOAT]);
    }

    /// `ContainerEntity.chestVehicleDestroyed`：玩家亲手打掉运输船时，看得见他的空闲猪灵记仇；
    /// 普通船和箭（直接伤害者不是玩家）都不惹。
    ///
    /// `ContainerEntity.chestVehicleDestroyed`: a player breaking a chest boat by hand angers
    /// the idle piglins that can see them; a plain boat or an arrow (whose direct entity is not
    /// the player) does not.
    #[test]
    fn a_player_breaking_a_chest_boat_angers_piglins() {
        use crate::entity::mob::{
            DamageKind, DamageSource, MobType,
            brain::memory::{MemoryType, MemoryValue, NearestVisible},
        };
        use crate::{BlockTicks, World, testing::TestLevel};

        const PLAYER: EntityUid = 900_000;
        const PLAYER_UUID: [u8; 16] = [7; 16];
        let angry_at = |chest: bool, arrow: bool| {
            let mut level = TestLevel::new();
            let mut view =
                crate::entity::mob::throttle::test_player(PLAYER, Vec3::new(0.5, 64.0, 3.5));
            view.uuid = Some(PLAYER_UUID);
            level.players.push(view);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let piglin = world.spawn_entity(Entity::by_mob_type(
                MobType::Piglin,
                Vec3::new(4.5, 64.0, 3.5),
            ));
            world.with_entity_mut(piglin, &mut |entity| {
                if let Some(brain) = entity.kind.mob_mut().and_then(|mob| mob.brain.as_mut()) {
                    let mut visible = NearestVisible::new([PLAYER].into(), vec![None]);
                    visible.visible = vec![Some(true)];
                    brain.memories.set(
                        MemoryType::NearestVisibleLivingEntities,
                        MemoryValue::Visible(visible),
                    );
                }
            });
            let kind = if chest {
                ids::OAK_CHEST_BOAT
            } else {
                ids::OAK_BOAT
            };
            let boat = world.spawn_entity(Entity::boat(kind, Vec3::new(0.5, 64.0, 0.5)));
            let mut source = DamageSource::player(PLAYER, Vec3::new(0.5, 64.0, 3.5), false);
            if arrow {
                source.kind = DamageKind::Arrow;
                source.direct = Some(boat + 1);
            }
            assert!(world.hurt_vehicle_directly(boat, &source, 5.0));
            assert!(world.entity(boat).is_none(), "50 damage breaks the boat");
            world.entity(piglin).and_then(|entity| {
                entity
                    .kind
                    .mob()
                    .and_then(|mob| mob.brain.as_ref())
                    .and_then(|brain| brain.memories.uuid(MemoryType::AngryAt))
            })
        };
        assert_eq!(angry_at(true, false), Some(PLAYER_UUID));
        assert_eq!(angry_at(false, false), None);
        assert_eq!(angry_at(true, true), None);
    }
}
