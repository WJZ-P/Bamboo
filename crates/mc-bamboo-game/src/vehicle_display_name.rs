use mc_bamboo_blocks::{
    archive,
    entity::{EntityPublic, KindPublic},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

use crate::scoreboard::Scoreboard;

pub(crate) fn of(scoreboard: &Scoreboard, public: &EntityPublic) -> Option<Component> {
    // `FallingBlockEntity.getTypeName`：`entity.minecraft.falling_block_type`，参数是方块名
    // （`Block.getName`，即 `block.minecraft.<名字>`）。
    // `FallingBlockEntity.getTypeName`: `entity.minecraft.falling_block_type` with the block
    // name (`Block.getName`, i.e. `block.minecraft.<name>`) as its argument.
    if let KindPublic::FallingBlock { state, .. } = &public.kind
        && public.base_name.is_none()
    {
        let block = Component::translate(
            state.block().name.replace("minecraft:", "block.minecraft."),
            [],
        );
        let name = Component::translate(
            "entity.minecraft.falling_block_type",
            [mc_bamboo_protocol::text::TranslateArg::from(block)],
        );
        return Some(styled_with_uuid(
            scoreboard,
            uuid::Uuid::from_bytes(public.uuid),
            "minecraft:falling_block",
            name,
        ));
    }
    if let KindPublic::Item { stack, .. } = &public.kind {
        // `ItemEntity.getName`：`getItem().getItemName()`，药水这类按组件取名。
        // 有自定义名时原样用它，点击动作也留着。
        // `ItemEntity.getName`: `getItem().getItemName()`, so potions and the like are
        // named by their components. A custom name is used as it is, click actions included.
        let name = if let Some(custom) = public.base_name.as_deref() {
            Component::trusted(custom.clone())
        } else if stack.is_empty() {
            Component::text("")
        } else {
            crate::item_names::item_name(stack)
        };
        return Some(styled_with_uuid(
            scoreboard,
            uuid::Uuid::from_bytes(public.uuid),
            "minecraft:item",
            name,
        ));
    }
    let name = match &public.kind {
        KindPublic::Boat(boat) => boat.custom_name.as_ref(),
        KindPublic::Minecart(cart) => cart.custom_name.as_ref(),
        KindPublic::Decor(data) => data.base.custom_name.as_ref(),
        KindPublic::Cushion(cushion) => cushion.base.custom_name.as_ref(),
        _ => return None,
    };
    let entity_type = mc_bamboo_data::registries::entity_type::name_of(public.kind.entity_type())?;
    let name = name.map_or_else(
        || Component::translate(format!("entity.{}", entity_type.replace(':', ".")), []),
        |tag| Component::trusted(without_click_actions(tag.clone())),
    );
    let uuid = uuid::Uuid::from_bytes(archive::entity::public_uuid(public));
    Some(styled_with_uuid(scoreboard, uuid, entity_type, name))
}

/// 官方 `Entity.getDisplayName()`，任何非玩家实体都行：自定义名或者种类名，套上队伍样式、悬停
/// 信息和插入文本。
///
/// Official `Entity.getDisplayName()` for any non-player entity: its custom name or type name
/// with the team style, hover data and insertion text.
pub(crate) fn entity(scoreboard: &Scoreboard, public: &EntityPublic) -> Component {
    if let Some(display) = of(scoreboard, public) {
        return display;
    }
    let name = mc_bamboo_data::registries::entity_type::NAMES[public.kind.entity_type() as usize];
    let custom = match &public.kind {
        KindPublic::Mob(mob) => mob.custom_name.as_ref(),
        KindPublic::Painting(painting) => painting.custom_name.as_ref(),
        KindPublic::ItemFrame(frame) => frame.custom_name.as_ref(),
        _ => public.base_name.as_deref(),
    };
    let display = custom.map_or_else(
        || type_name(public, name),
        |tag| Component::trusted(without_click_actions(tag.clone())),
    );
    let uuid = uuid::Uuid::from_bytes(archive::entity::public_uuid(public));
    styled_with_uuid(scoreboard, uuid, name, display)
}

/// 官方 `Entity.getTypeName()`：村民是职业名，别的是种类名。
///
/// Official `Entity.getTypeName()`: a villager's profession, otherwise the type's name.
fn type_name(public: &EntityPublic, kind: &str) -> Component {
    let profession = match &public.kind {
        KindPublic::Mob(mob) => mob.villager.as_ref().map(|villager| {
            mc_bamboo_data::villager::profession(villager.profession)
                .map_or("minecraft:none", |profession| profession.name)
        }),
        _ => None,
    };
    let key = match profession.map(|name| name.split_once(':').unwrap_or(("minecraft", name))) {
        Some((namespace, path)) => format!("entity.{namespace}.villager.{path}"),
        None => format!("entity.{}", kind.replace(':', ".")),
    };
    Component::translate(key, [])
}

/// 用生物自己的 UUID、种类和自定义名字构造悬停信息。
/// Build the hover tooltip from the mob's own UUID, type and custom name.
pub(crate) fn mob(
    board: &Scoreboard,
    uuid: [u8; 16],
    kind: &str,
    custom: Option<&Tag>,
) -> Component {
    let name = custom.map_or_else(
        || Component::translate(format!("entity.{}", kind.replace(':', ".")), []),
        |tag| Component::trusted(without_click_actions(tag.clone())),
    );
    styled_with_uuid(board, uuid::Uuid::from_bytes(uuid), kind, name)
}

fn without_click_actions(mut component: Tag) -> Tag {
    if let Tag::Compound(fields) = &mut component {
        fields.retain(|(key, _)| key != "click_event");
        if let Some((_, Tag::List(children))) = fields.iter_mut().find(|(name, _)| name == "extra")
        {
            for child in children {
                *child =
                    without_click_actions(std::mem::replace(child, Tag::String(String::new())));
            }
        }
        if let [(key, Tag::String(text))] = fields.as_mut_slice()
            && key == "text"
        {
            component = Tag::String(std::mem::take(text));
        }
    }
    component
}

/// `Entity.getDisplayName` 的队伍样式、悬停信息和 UUID 插入文本。
///
/// Team formatting, hover tooltip and UUID insertion from `Entity.getDisplayName`.
pub(crate) fn styled_with_uuid(
    scoreboard: &Scoreboard,
    uuid: uuid::Uuid,
    entity_type: &str,
    name: Component,
) -> Component {
    let (most, least) = uuid.as_u64_pair();
    let tooltip = Tag::Compound(vec![
        ("action".to_owned(), Tag::String("show_entity".to_owned())),
        ("id".to_owned(), Tag::String(entity_type.to_owned())),
        ("name".to_owned(), name.tag().clone()),
        (
            "uuid".to_owned(),
            Tag::IntArray(vec![
                (most >> 32) as i32,
                most as i32,
                (least >> 32) as i32,
                least as i32,
            ]),
        ),
    ]);
    let holder = uuid.to_string();
    scoreboard
        .format_holder_name(&holder, name)
        .with_entry("hover_event", tooltip)
        .insertion(holder)
}
