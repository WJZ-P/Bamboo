//! 没有 AI 的装饰实体：方块 / 物品 / 文字展示实体（官方 `Display` 的三个子类）、交互实体
//! （`Interaction`）和标记（`Marker`）。
//!
//! 官方这几种实体的 `tick` 几乎是空的：`Display.tick` 在服务端只看载具有没有被移除，
//! `Interaction` / `Marker` 的 `tick` 直接返回，都不跑 `Entity.baseTick`。服务器上常摆几千个
//! 展示实体（全息字、装饰），所以这里把它们会同步给客户端、会存档的全部数据放进一个
//! [`Arc`]：实体表每刻拆合两半时只复制引用，追踪器用指针是否相同判断元数据有没有变，
//! 没变就不重算。只有命令（`/data`、`/tp`）和交互改得动它们，改的时候整份写时复制。
//!
//! Decorative entities without AI: block / item / text displays (the three
//! `Display` subclasses), interactions and markers. Their vanilla `tick` is
//! almost empty and none of them runs `Entity.baseTick`. Everything they sync or
//! save lives in one [`Arc`]: splitting and joining the table rows only copies the
//! reference, and the tracker skips recomputing metadata while the pointer stays
//! the same. Only commands and interactions change them, copy-on-write.

use std::sync::Arc;

use mc_bamboo_data::registries::entity_type;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::state::BlockState;

use super::{Entity, EntityKind};

mod matrix;

/// `Entity.getMaxAirSupply()` 的缺省值，`Air` 键缺了就是它。
///
/// The default `Entity.getMaxAirSupply()`, used when `Air` is absent.
pub const DEFAULT_AIR: i32 = 300;

/// 官方 `Entity` 上和存档、同步都有关、但实体表的公共字段里没有的那几项。
/// 装饰实体和坐垫自己带一份，生物的在 `Mob` 里。
///
/// The `Entity` fields that are saved and synced but absent from the table's
/// common columns. Decor entities and cushions carry their own copy; mobs keep
/// theirs in `Mob`.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityBase {
    /// `Entity.uuid`：构造时用实体随机源取，存档里有 `UUID` 就用存档的。
    ///
    /// `Entity.uuid`: drawn from the entity random in the constructor, replaced
    /// by the saved `UUID` when there is one.
    pub uuid: [u8; 16],
    /// `DATA_CUSTOM_NAME`（index 2），已按组件编解码规整过的 NBT。
    ///
    /// `DATA_CUSTOM_NAME` (index 2), as canonical component NBT.
    pub custom_name: Option<Tag>,
    /// `DATA_CUSTOM_NAME_VISIBLE`（index 3）。
    pub custom_name_visible: bool,
    /// `DATA_SILENT`（index 4）。
    pub silent: bool,
    /// `DATA_NO_GRAVITY`（index 5）。
    pub no_gravity: bool,
    /// `hasGlowingTag`：服务端的共享标志位 6（`0x40`）就是它。
    ///
    /// `hasGlowingTag`: on the server, shared flag bit 6 (`0x40`) is exactly this.
    pub glowing: bool,
    /// `Entity.invulnerable`（存档键 `Invulnerable`）。
    pub invulnerable: bool,
    /// `Entity.hasVisualFire`（存档键 `HasVisualFire`，不同步）。
    pub has_visual_fire: bool,
    /// `DATA_TICKS_FROZEN`（index 7）。这几种实体不跑 `baseTick`，读进来是多少就一直是多少。
    ///
    /// `DATA_TICKS_FROZEN` (index 7). These entities never run `baseTick`, so it
    /// keeps whatever was loaded.
    pub ticks_frozen: i32,
    /// `DATA_AIR_SUPPLY_ID`（index 1），缺省 [`DEFAULT_AIR`]。
    pub air: i32,
    /// `Entity.customData`（存档键 `data`），空的不写。
    ///
    /// `Entity.customData` (save key `data`); omitted when empty.
    pub custom_data: Option<Tag>,
}

impl Default for EntityBase {
    fn default() -> Self {
        Self {
            uuid: [0; 16],
            custom_name: None,
            custom_name_visible: false,
            silent: false,
            no_gravity: false,
            glowing: false,
            invulnerable: false,
            has_visual_fire: false,
            ticks_frozen: 0,
            air: DEFAULT_AIR,
            custom_data: None,
        }
    }
}

impl EntityBase {
    /// `DATA_SHARED_FLAGS_ID`（index 0）：这几种实体不跑 `baseTick`，着火位不会被设上，
    /// 只剩发光位。
    ///
    /// `DATA_SHARED_FLAGS_ID` (index 0): without `baseTick` the fire bit is never
    /// set, leaving only the glowing bit.
    pub const fn shared_flags(&self) -> u8 {
        if self.glowing { 0x40 } else { 0 }
    }
}

/// `com.mojang.math.Transformation` 拆开的四项：平移、左旋（`x y z w`）、缩放、右旋。
///
/// The decomposed `com.mojang.math.Transformation`: translation, left rotation
/// (`x y z w`), scale and right rotation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transformation {
    pub translation: [f32; 3],
    pub left_rotation: [f32; 4],
    pub scale: [f32; 3],
    pub right_rotation: [f32; 4],
}

impl Transformation {
    /// `Transformation.IDENTITY`。
    pub const IDENTITY: Self = Self {
        translation: [0.0; 3],
        left_rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        right_rotation: [0.0, 0.0, 0.0, 1.0],
    };
}

impl Transformation {
    /// `new Transformation(Matrix4fc)` 分解出的四项；`values` 是 `ExtraCodecs.MATRIX4F` 按行
    /// 读的 16 个数。
    ///
    /// The four parts of `new Transformation(Matrix4fc)`; `values` are the 16
    /// numbers `ExtraCodecs.MATRIX4F` reads row by row.
    pub fn from_matrix(values: [f32; 16]) -> Self {
        matrix::decompose(values)
    }
}

impl Default for Transformation {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// `Quaternionf.normalize()`（JOML 不开 FMA：`x*x + (y*y + (z*z + w*w))`，
/// `invsqrt = 1 / (float) sqrt(double)`）。
///
/// `Quaternionf.normalize()` as JOML computes it without FMA.
pub(crate) fn normalize_quaternion([x, y, z, w]: [f32; 4]) -> [f32; 4] {
    let norm = x * x + (y * y + (z * z + w * w));
    let inverse = 1.0 / (f64::from(norm).sqrt() as f32);
    [x * inverse, y * inverse, z * inverse, w * inverse]
}

/// JOML `Math.cosFromSin(sin, angle)`：开方再按角所在的半圈定符号。
///
/// JOML `Math.cosFromSin(sin, angle)`.
pub(crate) fn cos_from_sin(sin: f32, angle: f32) -> f32 {
    let cos = (f64::from(1.0 - sin * sin).sqrt()) as f32;
    let shifted = angle + std::f32::consts::FRAC_PI_2;
    let turn = 6.283_185_5_f32;
    let mut b = shifted - (shifted / turn) as i32 as f32 * turn;
    if f64::from(b) < 0.0 {
        b += turn;
    }
    if b >= std::f32::consts::PI { -cos } else { cos }
}

/// `Display.BillboardConstraints` 的存档名，按 ID 排。
///
/// The save names of `Display.BillboardConstraints`, by id.
pub const BILLBOARD_NAMES: [&str; 4] = ["fixed", "vertical", "horizontal", "center"];

/// `ItemDisplayContext` 的存档名，按 ID 排。
///
/// The save names of `ItemDisplayContext`, by id.
pub const ITEM_DISPLAY_CONTEXT_NAMES: [&str; 10] = [
    "none",
    "thirdperson_lefthand",
    "thirdperson_righthand",
    "firstperson_lefthand",
    "firstperson_righthand",
    "head",
    "gui",
    "ground",
    "fixed",
    "on_shelf",
];

/// `Display` 三个子类共有的同步字段（index 8 到 22），缺省值照 `defineSynchedData`。
///
/// The synced fields shared by the three `Display` subclasses (indices 8 to 22),
/// defaulting as in `defineSynchedData`.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayCommon {
    /// `DATA_TRANSFORMATION_INTERPOLATION_START_DELTA_TICKS_ID`（8）：存档键
    /// `start_interpolation` 只读不写，每次读档都强制置脏。
    ///
    /// Index 8: the `start_interpolation` key is read but never written, and every
    /// load forces it dirty.
    pub interpolation_start: i32,
    /// `DATA_TRANSFORMATION_INTERPOLATION_DURATION_ID`（9，`interpolation_duration`）。
    pub interpolation_duration: i32,
    /// `DATA_POS_ROT_INTERPOLATION_DURATION_ID`（10，`teleport_duration`，读时夹到 0..=59）。
    pub teleport_duration: i32,
    /// 11 到 14：`transformation`。
    pub transformation: Transformation,
    /// `DATA_BILLBOARD_RENDER_CONSTRAINTS_ID`（15），[`BILLBOARD_NAMES`] 的下标。
    pub billboard: u8,
    /// `DATA_BRIGHTNESS_OVERRIDE_ID`（16）：`Brightness.pack()`，没有覆盖时 -1。
    pub brightness: i32,
    /// `DATA_VIEW_RANGE_ID`（17）。
    pub view_range: f32,
    /// `DATA_SHADOW_RADIUS_ID`（18）。
    pub shadow_radius: f32,
    /// `DATA_SHADOW_STRENGTH_ID`（19）。
    pub shadow_strength: f32,
    /// `DATA_WIDTH_ID`（20）。
    pub width: f32,
    /// `DATA_HEIGHT_ID`（21）。
    pub height: f32,
    /// `DATA_GLOW_COLOR_OVERRIDE_ID`（22），没有覆盖时 -1。
    pub glow_color: i32,
}

impl Default for DisplayCommon {
    fn default() -> Self {
        Self {
            interpolation_start: 0,
            interpolation_duration: 0,
            teleport_duration: 0,
            transformation: Transformation::IDENTITY,
            billboard: 0,
            brightness: -1,
            view_range: 1.0,
            shadow_radius: 0.0,
            shadow_strength: 1.0,
            width: 0.0,
            height: 0.0,
            glow_color: -1,
        }
    }
}

/// `Display.TextDisplay` 自己的同步字段（index 23 到 27）。
///
/// The synced fields of `Display.TextDisplay` (indices 23 to 27).
#[derive(Debug, Clone, PartialEq)]
pub struct TextData {
    /// `DATA_TEXT_ID`（23）：文本组件的规整 NBT，缺省空文本 `""`。
    ///
    /// `DATA_TEXT_ID` (23): the canonical component NBT, empty text `""` by default.
    pub text: Tag,
    /// 读档时已发现需向世界查询的组件；完成解析后清除，不存盘、不同步。
    /// World-dependent contents found by the decoder. Cleared on resolution and never serialized.
    pub needs_resolution: bool,
    /// `DATA_LINE_WIDTH_ID`（24），缺省 200。
    pub line_width: i32,
    /// `DATA_BACKGROUND_COLOR_ID`（25），缺省 `0x40000000`。
    pub background: i32,
    /// `DATA_TEXT_OPACITY_ID`（26），缺省 -1。
    pub opacity: i8,
    /// `DATA_STYLE_FLAGS_ID`（27）：阴影 1、透视 2、默认背景 4、左对齐 8、右对齐 16。
    ///
    /// `DATA_STYLE_FLAGS_ID` (27): shadow 1, see-through 2, default background 4,
    /// align left 8, align right 16.
    pub flags: u8,
}

/// `TextDisplay.INITIAL_BACKGROUND`。
pub const TEXT_DEFAULT_BACKGROUND: i32 = 0x4000_0000;
/// `TextDisplay.INITIAL_LINE_WIDTH`。
pub const TEXT_DEFAULT_LINE_WIDTH: i32 = 200;

impl Default for TextData {
    fn default() -> Self {
        Self {
            text: Tag::String(String::new()),
            needs_resolution: false,
            line_width: TEXT_DEFAULT_LINE_WIDTH,
            background: TEXT_DEFAULT_BACKGROUND,
            opacity: -1,
            flags: 0,
        }
    }
}

/// `Interaction.PlayerAction`：哪名玩家、在哪一刻（`level.getGameTime()`）。
///
/// `Interaction.PlayerAction`: which player, at which game time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerAction {
    pub player: [u8; 16],
    pub timestamp: i64,
}

/// `Interaction` 的字段：同步的宽、高、`response`，加上只存档的最近一次攻击和交互。
///
/// The `Interaction` fields: synced width, height and `response`, plus the
/// saved-only last attack and interaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionData {
    /// `DATA_WIDTH_ID`（8），缺省 1。
    pub width: f32,
    /// `DATA_HEIGHT_ID`（9），缺省 1。
    pub height: f32,
    /// `DATA_RESPONSE_ID`（10）：为真时左键继续走攻击流程，客户端右键也挥手。
    ///
    /// `DATA_RESPONSE_ID` (10): when true a left click continues into the attack
    /// and a right click swings on the client.
    pub response: bool,
    /// `attack`。
    pub attack: Option<PlayerAction>,
    /// `interaction`。
    pub interaction: Option<PlayerAction>,
}

impl Default for InteractionData {
    fn default() -> Self {
        Self {
            width: 1.0,
            height: 1.0,
            response: false,
            attack: None,
            interaction: None,
        }
    }
}

/// 五种装饰实体各自的字段。
///
/// The per-type fields of the five decor entities.
#[derive(Debug, Clone, PartialEq)]
pub enum DecorKind {
    /// `Display.BlockDisplay`：`DATA_BLOCK_STATE_ID`（23），缺省空气。
    Block {
        display: DisplayCommon,
        state: BlockState,
    },
    /// `Display.ItemDisplay`：`DATA_ITEM_STACK_ID`（23）和 `DATA_ITEM_DISPLAY_ID`（24）。
    Item {
        display: DisplayCommon,
        stack: ItemStack,
        context: u8,
    },
    /// `Display.TextDisplay`。
    Text {
        display: DisplayCommon,
        text: TextData,
    },
    /// `Interaction`。
    Interaction(InteractionData),
    /// `Marker`：没有元数据、没有存档字段，也从不发给客户端。
    ///
    /// `Marker`: no metadata, no saved fields, never sent to clients.
    Marker,
}

/// 一个装饰实体的全部私有数据，放在 [`Arc`] 里两半共用。
///
/// All of a decor entity's own data, shared by both row halves through an [`Arc`].
#[derive(Debug, Clone, PartialEq)]
pub struct Decor {
    /// 最近的推动序号，用于追踪器消费一次速度同步。
    /// Generation of the last push, consumed once per tracker.
    pub push_generation: u32,
    pub base: EntityBase,
    /// `xRot`（存档 `Rotation[1]`，`add_entity` 的俯仰角）。展示实体用它定朝向。
    ///
    /// `xRot` (`Rotation[1]`, the `add_entity` pitch). Displays orient by it.
    pub x_rot: f32,
    pub kind: DecorKind,
}

impl Decor {
    /// 按实体类型 ID 构造缺省的装饰实体；不是这五种时是 `None`。
    ///
    /// A default decor entity for a registry type id; `None` for other types.
    pub fn of_type(entity_type: i32) -> Option<Self> {
        let kind = match entity_type {
            entity_type::BLOCK_DISPLAY => DecorKind::Block {
                display: DisplayCommon::default(),
                state: BlockState::AIR,
            },
            entity_type::ITEM_DISPLAY => DecorKind::Item {
                display: DisplayCommon::default(),
                stack: ItemStack::empty(),
                context: 0,
            },
            entity_type::TEXT_DISPLAY => DecorKind::Text {
                display: DisplayCommon::default(),
                text: TextData::default(),
            },
            entity_type::INTERACTION => DecorKind::Interaction(InteractionData::default()),
            entity_type::MARKER => DecorKind::Marker,
            _ => return None,
        };
        Some(Self {
            push_generation: 0,
            base: EntityBase::default(),
            x_rot: 0.0,
            kind,
        })
    }

    /// 注册表实体类型 ID。
    pub const fn entity_type(&self) -> i32 {
        match self.kind {
            DecorKind::Block { .. } => entity_type::BLOCK_DISPLAY,
            DecorKind::Item { .. } => entity_type::ITEM_DISPLAY,
            DecorKind::Text { .. } => entity_type::TEXT_DISPLAY,
            DecorKind::Interaction(_) => entity_type::INTERACTION,
            DecorKind::Marker => entity_type::MARKER,
        }
    }

    /// 三种展示实体共有的字段；交互实体和标记是 `None`。
    ///
    /// The fields shared by the three displays; `None` for interactions and markers.
    pub const fn display(&self) -> Option<&DisplayCommon> {
        match &self.kind {
            DecorKind::Block { display, .. }
            | DecorKind::Item { display, .. }
            | DecorKind::Text { display, .. } => Some(display),
            DecorKind::Interaction(_) | DecorKind::Marker => None,
        }
    }

    /// 交互实体的字段。
    pub const fn interaction(&self) -> Option<&InteractionData> {
        match &self.kind {
            DecorKind::Interaction(data) => Some(data),
            _ => None,
        }
    }

    /// `EntityDimensions`：交互实体按自己的宽高（`EntityDimensions.scalable`），别的都是 0x0。
    ///
    /// `EntityDimensions`: an interaction uses its own size, the rest are 0x0.
    pub const fn dimensions(&self) -> (f32, f32) {
        match &self.kind {
            DecorKind::Interaction(data) => (data.width, data.height),
            _ => (0.0, 0.0),
        }
    }

    /// `Entity.isPickable()`：只有交互实体为真。
    ///
    /// `Entity.isPickable()`: true only for interactions.
    pub const fn is_pickable(&self) -> bool {
        matches!(self.kind, DecorKind::Interaction(_))
    }

    /// 是不是标记：官方从不把它发给客户端。
    ///
    /// Whether this is a marker, which vanilla never sends to clients.
    pub const fn is_marker(&self) -> bool {
        matches!(self.kind, DecorKind::Marker)
    }
}

impl Entity {
    /// 一个缺省的装饰实体（`EntityType.create`）；类型不是这五种时是 `None`。
    ///
    /// A default decor entity (`EntityType.create`); `None` for other types.
    pub fn decor(entity_type: i32, position: mc_bamboo_core::Vec3) -> Option<Self> {
        let decor = Decor::of_type(entity_type)?;
        Some(Self::new(EntityKind::Decor(Arc::new(decor)), position))
    }

    /// 装饰实体的数据；不是装饰实体时是 `None`。
    pub fn decor_data(&self) -> Option<&Decor> {
        match &self.kind {
            EntityKind::Decor(decor) => Some(decor),
            _ => None,
        }
    }

    /// 改装饰实体的数据（写时复制：两半还共用同一份时先拷一份，追踪器据此看出变化）。
    ///
    /// Mutate a decor entity's data, copy-on-write: while the row halves still
    /// share it a copy is made first, which is how the tracker sees the change.
    pub fn decor_mut(&mut self) -> Option<&mut Decor> {
        match &mut self.kind {
            EntityKind::Decor(decor) => Some(Arc::make_mut(decor)),
            _ => None,
        }
    }
}

/// `Display.tick` / `Interaction.tick` / `Marker.tick` 在服务端的部分：什么也不做。
/// `Display.tick` 的「载具已移除就下车」由骑乘层在载具移除时统一处理。
///
/// The server side of `Display.tick` / `Interaction.tick` / `Marker.tick`:
/// nothing. `Display.tick`'s "stop riding a removed vehicle" is handled by the
/// riding layer when the vehicle goes away.
pub(crate) const fn tick(_me: &mut Entity) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_define_synched_data() {
        let text = Decor::of_type(entity_type::TEXT_DISPLAY).expect("text display");
        let display = text.display().expect("display fields");
        assert_eq!(display.brightness, -1);
        assert_eq!(display.glow_color, -1);
        assert_eq!(display.view_range, 1.0);
        assert_eq!(display.shadow_strength, 1.0);
        assert_eq!(display.transformation, Transformation::IDENTITY);
        let DecorKind::Text { text, .. } = &text.kind else {
            panic!("text kind");
        };
        assert_eq!(text.line_width, 200);
        assert_eq!(text.background, 0x4000_0000);
        assert_eq!(text.opacity, -1);
        let interaction = Decor::of_type(entity_type::INTERACTION).expect("interaction");
        assert_eq!(interaction.dimensions(), (1.0, 1.0));
        assert!(interaction.is_pickable());
        assert!(
            Decor::of_type(entity_type::MARKER)
                .expect("marker")
                .is_marker()
        );
        assert!(Decor::of_type(entity_type::PIG).is_none());
    }

    #[test]
    fn mutating_a_shared_decor_copies_it() {
        let mut entity =
            Entity::decor(entity_type::TEXT_DISPLAY, mc_bamboo_core::Vec3::default()).unwrap();
        let EntityKind::Decor(before) = &entity.kind else {
            panic!("decor");
        };
        let shared = Arc::clone(before);
        entity.decor_mut().unwrap().base.glowing = true;
        let EntityKind::Decor(after) = &entity.kind else {
            panic!("decor");
        };
        assert!(!Arc::ptr_eq(&shared, after));
        assert!(!shared.base.glowing);
        assert!(after.base.glowing);
    }
}
