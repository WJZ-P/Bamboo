//! 展示实体、交互实体和坐垫的元数据：`defineSynchedData` 的缺省值，和配对时要发的
//! 「非缺省」项（官方 `SynchedEntityData.getNonDefaultValues`，按 index 升序）。
//!
//! 官方比较缺省值用 `Object.equals`：`Float` / JOML 向量和四元数按位比（`-0.0` 不等于
//! `0.0`），`ItemStack` 按引用比（只有空堆等于缺省值）。
//!
//! Metadata of displays, interactions and cushions: the `defineSynchedData`
//! defaults and the non-default items sent on pairing, in index order. Vanilla
//! compares with `Object.equals`: floats, JOML vectors and quaternions bitwise,
//! item stacks by identity (only the empty stack equals the default).

use mc_bamboo_blocks::entity::{
    cushion::CushionPublic,
    decor::{Decor, DecorKind, DisplayCommon, EntityBase, InteractionData, TextData},
};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EntityData};

/// `Float.equals`：按位相等（`NaN` 都算相等）。
///
/// `Float.equals`: bitwise equality, all `NaN`s equal.
fn same(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn same_all(a: &[f32], b: &[f32]) -> bool {
    a.iter().zip(b).all(|(a, b)| same(*a, *b))
}

/// `Entity.defineSynchedData` 的 0 到 7 里，这几种实体可能不是缺省值的那些。
///
/// The `Entity` items 0 to 7 that may differ from their defaults here.
fn base_values(base: &EntityBase, out: &mut Vec<EntityData>) {
    let flags = base.shared_flags();
    if flags != 0 {
        out.push(EntityData::SharedFlags(flags));
    }
    if base.air != mc_bamboo_blocks::entity::decor::DEFAULT_AIR {
        out.push(EntityData::AirSupply(base.air));
    }
    if let Some(name) = &base.custom_name {
        out.push(EntityData::CustomName(name.clone()));
    }
    if base.custom_name_visible {
        out.push(EntityData::CustomNameVisible(true));
    }
    if base.silent {
        out.push(EntityData::Silent(true));
    }
    if base.no_gravity {
        out.push(EntityData::NoGravity(true));
    }
    if base.ticks_frozen != 0 {
        out.push(EntityData::TicksFrozen(base.ticks_frozen));
    }
}

/// `Entity.defineSynchedData` 的缺省值（index 6 的姿势永远是站着，不会变脏）。
///
/// The `Entity.defineSynchedData` defaults (the pose at index 6 never changes).
fn base_default(index: u8) -> Option<EntityData> {
    Some(match index {
        0 => EntityData::SharedFlags(0),
        1 => EntityData::AirSupply(mc_bamboo_blocks::entity::decor::DEFAULT_AIR),
        2 => EntityData::NoCustomName,
        3 => EntityData::CustomNameVisible(false),
        4 => EntityData::Silent(false),
        5 => EntityData::NoGravity(false),
        7 => EntityData::TicksFrozen(0),
        _ => return None,
    })
}

fn int(index: u8, value: i32) -> EntityData {
    EntityData::IndexedInt { index, value }
}

fn float(index: u8, value: f32) -> EntityData {
    EntityData::IndexedFloat { index, value }
}

fn byte(index: u8, value: u8) -> EntityData {
    EntityData::IndexedByte { index, value }
}

/// `Display` 的 8 到 22，按 index 排，`(当前值, 是否缺省)`。
///
/// `Display` items 8 to 22 in index order, as `(value, is default)`.
fn display_items(display: &DisplayCommon) -> [(EntityData, bool); 15] {
    let defaults = DisplayCommon::default();
    let t = display.transformation;
    let d = defaults.transformation;
    [
        (
            int(8, display.interpolation_start),
            display.interpolation_start == 0,
        ),
        (
            int(9, display.interpolation_duration),
            display.interpolation_duration == 0,
        ),
        (
            int(10, display.teleport_duration),
            display.teleport_duration == 0,
        ),
        (
            EntityData::IndexedVector3 {
                index: 11,
                value: t.translation,
            },
            same_all(&t.translation, &d.translation),
        ),
        (
            EntityData::IndexedVector3 {
                index: 12,
                value: t.scale,
            },
            same_all(&t.scale, &d.scale),
        ),
        (
            EntityData::IndexedQuaternion {
                index: 13,
                value: t.left_rotation,
            },
            same_all(&t.left_rotation, &d.left_rotation),
        ),
        (
            EntityData::IndexedQuaternion {
                index: 14,
                value: t.right_rotation,
            },
            same_all(&t.right_rotation, &d.right_rotation),
        ),
        (byte(15, display.billboard), display.billboard == 0),
        (int(16, display.brightness), display.brightness == -1),
        (
            float(17, display.view_range),
            same(display.view_range, defaults.view_range),
        ),
        (
            float(18, display.shadow_radius),
            same(display.shadow_radius, defaults.shadow_radius),
        ),
        (
            float(19, display.shadow_strength),
            same(display.shadow_strength, defaults.shadow_strength),
        ),
        (
            float(20, display.width),
            same(display.width, defaults.width),
        ),
        (
            float(21, display.height),
            same(display.height, defaults.height),
        ),
        (int(22, display.glow_color), display.glow_color == -1),
    ]
}

fn text_items(text: &TextData) -> [(EntityData, bool); 5] {
    let defaults = TextData::default();
    [
        (
            EntityData::IndexedComponent {
                index: 23,
                value: text.text.clone(),
            },
            text.text == defaults.text,
        ),
        (
            int(24, text.line_width),
            text.line_width == defaults.line_width,
        ),
        (
            int(25, text.background),
            text.background == defaults.background,
        ),
        (
            byte(26, text.opacity as u8),
            text.opacity == defaults.opacity,
        ),
        (byte(27, text.flags), text.flags == 0),
    ]
}

fn interaction_items(data: &InteractionData) -> [(EntityData, bool); 3] {
    [
        (float(8, data.width), same(data.width, 1.0)),
        (float(9, data.height), same(data.height, 1.0)),
        (
            EntityData::IndexedBool {
                index: 10,
                value: data.response,
            },
            !data.response,
        ),
    ]
}

/// 装饰实体配对时的全部非缺省项，按 index 升序。标记从不发给客户端，是空表。
///
/// Every non-default item of a decor entity, in index order. A marker is never
/// sent, so it has none.
pub(super) fn decor_values(decor: &Decor) -> Vec<EntityData> {
    let mut out = Vec::new();
    if decor.is_marker() {
        return out;
    }
    base_values(&decor.base, &mut out);
    let mut push = |items: &mut dyn Iterator<Item = (EntityData, bool)>| {
        out.extend(items.filter(|(_, default)| !default).map(|(item, _)| item));
    };
    match &decor.kind {
        DecorKind::Block { display, state } => {
            push(&mut display_items(display).into_iter());
            push(
                &mut [(
                    EntityData::IndexedBlockState {
                        index: 23,
                        value: state.0 as i32,
                    },
                    state.0 == 0,
                )]
                .into_iter(),
            );
        }
        DecorKind::Item {
            display,
            stack,
            context,
        } => {
            push(&mut display_items(display).into_iter());
            push(
                &mut [
                    (
                        EntityData::IndexedItem {
                            index: 23,
                            value: stack.clone(),
                        },
                        stack.is_empty(),
                    ),
                    (byte(24, *context), *context == 0),
                ]
                .into_iter(),
            );
        }
        DecorKind::Text { display, text } => {
            push(&mut display_items(display).into_iter());
            push(&mut text_items(text).into_iter());
        }
        DecorKind::Interaction(data) => push(&mut interaction_items(data).into_iter()),
        DecorKind::Marker => {}
    }
    out
}

/// 某一项从非缺省变回缺省时要发的缺省值。
///
/// The default to send when an item returns to it.
pub(super) fn decor_default(decor: &Decor, index: u8) -> Option<EntityData> {
    if index < 8 {
        return base_default(index);
    }
    let display = match &decor.kind {
        DecorKind::Block { .. } | DecorKind::Item { .. } | DecorKind::Text { .. } => {
            Some(DisplayCommon::default())
        }
        _ => None,
    };
    if let Some(display) = display
        && index <= 22
    {
        return display_items(&display)
            .into_iter()
            .map(|(item, _)| item)
            .find(|item| item.index() == index);
    }
    match (&decor.kind, index) {
        (DecorKind::Block { .. }, 23) => Some(EntityData::IndexedBlockState {
            index: 23,
            value: 0,
        }),
        (DecorKind::Item { .. }, 23) => Some(EntityData::IndexedItem {
            index: 23,
            value: ItemStack::empty(),
        }),
        (DecorKind::Item { .. }, 24) => Some(byte(24, 0)),
        (DecorKind::Text { .. }, 23..=27) => text_items(&TextData::default())
            .into_iter()
            .map(|(item, _)| item)
            .find(|item| item.index() == index),
        (DecorKind::Interaction(_), 8..=10) => interaction_items(&InteractionData::default())
            .into_iter()
            .map(|(item, _)| item)
            .find(|item| item.index() == index),
        _ => None,
    }
}

/// 坐垫配对时的非缺省项：公共字段加 `DATA_COLOR`（index 8，缺省白色）。
///
/// A cushion's non-default items: the common ones plus `DATA_COLOR` (index 8,
/// white by default).
pub(super) fn cushion_values(cushion: &CushionPublic) -> Vec<EntityData> {
    let mut out = Vec::new();
    base_values(&cushion.base, &mut out);
    if cushion.color != 0 {
        out.push(EntityData::IndexedDyeColor {
            index: 8,
            value: i32::from(cushion.color),
        });
    }
    out
}

/// 坐垫某一项变回缺省时要发的值。
///
/// The default a cushion item returns to.
pub(super) fn cushion_default(index: u8) -> Option<EntityData> {
    if index == 8 {
        return Some(EntityData::IndexedDyeColor { index: 8, value: 0 });
    }
    base_default(index)
}

/// 展示实体每次读档都强制置脏的插值开始（index 8，`setTransformationInterpolationDelay`
/// 用 `set(…, true)`）；不是展示实体时是 `None`。
///
/// The interpolation start every display load forces dirty (index 8,
/// `set(…, true)`); `None` for non-displays.
pub(super) fn forced_interpolation_start(decor: &Decor) -> Option<EntityData> {
    decor
        .display()
        .map(|display| int(8, display.interpolation_start))
}

/// `/data` 重新读档后官方必定置脏的项：展示实体的插值开始（index 8）；物品展示实体的物品
/// 非空时还有 index 23——`ItemStack.parse` 每次新建一个物品堆，`SynchedEntityData.set`
/// 按引用比，总算变了（空物品是同一个 `ItemStack.EMPTY`，不算）。
///
/// The items a reload through `/data` always dirties: a display's interpolation
/// start (index 8), and for an item display with an item also index 23, since
/// `ItemStack.parse` builds a new stack and `SynchedEntityData.set` compares by
/// identity (the empty stack is the shared `ItemStack.EMPTY`).
pub(super) fn forced_on_reload(decor: &Decor) -> Vec<EntityData> {
    let mut out: Vec<EntityData> = forced_interpolation_start(decor).into_iter().collect();
    if let DecorKind::Item { stack, .. } = &decor.kind
        && !stack.is_empty()
    {
        out.push(EntityData::IndexedItem {
            index: 23,
            value: stack.clone(),
        });
    }
    out
}
