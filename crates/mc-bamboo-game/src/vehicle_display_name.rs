use mc_bamboo_blocks::{
    archive,
    entity::{EntityPublic, EntityUid, KindPublic},
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

use crate::scoreboard::Scoreboard;

pub(crate) fn of(scoreboard: &Scoreboard, public: &EntityPublic) -> Option<Component> {
    // `FallingBlockEntity.getTypeName`：`entity.minecraft.falling_block_type`，参数是方块名
    // （`Block.getName`，即 `block.minecraft.<名字>`）。
    // `FallingBlockEntity.getTypeName`: `entity.minecraft.falling_block_type` with the block
    // name (`Block.getName`, i.e. `block.minecraft.<name>`) as its argument.
    if let KindPublic::FallingBlock { state, .. } = &public.kind {
        let block = Component::translate(
            state.block().name.replace("minecraft:", "block.minecraft."),
            [],
        );
        let name = Component::translate(
            "entity.minecraft.falling_block_type",
            [mc_bamboo_protocol::text::TranslateArg::from(block)],
        );
        return Some(styled(
            scoreboard,
            public.uid,
            "minecraft:falling_block",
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
    // 装饰实体和坐垫有自己的 UUID（构造时取或读档来的），别的按网络 ID 推。
    // Decor entities and cushions carry their own UUID; others derive it from the id.
    let own = match &public.kind {
        KindPublic::Decor(data) => Some(data.base.uuid),
        KindPublic::Cushion(cushion) => Some(cushion.base.uuid),
        _ => None,
    };
    let uuid = own.map_or_else(
        || uuid::Uuid::from_u128(archive::entity_uuid(public.uid)),
        uuid::Uuid::from_bytes,
    );
    Some(styled_with_uuid(scoreboard, uuid, entity_type, name))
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
pub(crate) fn styled(
    scoreboard: &Scoreboard,
    uid: EntityUid,
    entity_type: &str,
    name: Component,
) -> Component {
    styled_with_uuid(
        scoreboard,
        uuid::Uuid::from_u128(archive::entity_uuid(uid)),
        entity_type,
        name,
    )
}

/// [`styled`]，UUID 由调用方给。
///
/// [`styled`] with the UUID supplied by the caller.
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
