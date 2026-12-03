//! 展示实体读档时的组件解析。来源行还没发布，只有 @s 能直接引用它。
//!
//! Component resolution during display loading. Only @s directly sees the unpublished source row.

use mc_bamboo_blocks::{
    archive,
    entity::{EntityRow, KindPublic, KindState, decor::DecorKind},
};
use mc_bamboo_command::{
    EntityAnchor, EntitySelector, StringReader, Value, argument::entity::parse_entity, permission,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::text::checked_component,
    text::{Color, Component},
};
use std::sync::Arc;

use super::{data_source, field, nbt_parts, resolve_block_pos, select, source, string_field};
use crate::command::command_world::Dims;

/// 只走组件子树。物品数据或悬停实体名中同名的 NBT 键不是动态文字。
///
/// Inspect component children only, leaving item data and hover entity names opaque.
pub(crate) fn dynamic(tag: &Tag) -> bool {
    fn contains(tag: &Tag, depth: u32) -> bool {
        if depth > 100 {
            return false;
        }
        match tag {
            Tag::List(items) => items.iter().any(|item| contains(item, depth + 1)),
            Tag::Compound(fields) => fields.iter().any(|(key, value)| match key.as_str() {
                "selector" | "score" | "nbt" => true,
                "with" | "extra" => matches!(value, Tag::List(items) if items.iter().any(|item| contains(item, depth + 1))),
                "fallback" => contains(value, depth + 1),
                "hover_event" => hover_text(value).is_some_and(|value| contains(value, depth + 1)),
                _ => false,
            }),
            _ => false,
        }
    }
    contains(tag, 0)
}

fn hover_text(tag: &Tag) -> Option<&Tag> {
    let Tag::Compound(fields) = tag else {
        return None;
    };
    matches!(field(fields, "action"), Some(Tag::String(s)) if s == "show_text")
        .then(|| field(fields, "value"))
        .flatten()
}

/// 当前展示实体用于同步和存盘的组件。
/// The component used for synchronization and saving.
pub(crate) fn text(row: &EntityRow) -> Option<&Tag> {
    let KindPublic::Decor(data) = &row.public.kind else {
        return None;
    };
    let DecorKind::Text { text, .. } = &data.kind else {
        return None;
    };
    Some(&text.text)
}

/// 同步更新实体行的两份视图，交回旧组件。
/// Replace the shared component in both row views and return its old value.
pub(crate) fn swap_text(row: &mut EntityRow, value: Tag) -> Option<Tag> {
    let (KindState::Decor(state), KindPublic::Decor(public)) =
        (&mut row.state.kind, &mut row.public.kind)
    else {
        return None;
    };
    let DecorKind::Text { text, .. } = &mut Arc::make_mut(state).kind else {
        return None;
    };
    let old = std::mem::replace(&mut text.text, value);
    *public = Arc::clone(state);
    Some(old)
}

/// 解析成功才替换原文字，@s 的实体 NBT 也能读到替换前的文字。
///
/// Replace the text on success. The source's own NBT sees the previous text during resolution.
pub(crate) fn resolve(
    world: &impl Dims,
    row: &mut EntityRow,
    previous: Tag,
    dim: mc_bamboo_core::DimId,
    read_block: impl Fn(BlockPos) -> Option<Tag>,
) {
    let Some(raw) = swap_text(row, previous) else {
        return;
    };
    let KindPublic::Decor(data) = &row.public.kind else {
        return;
    };
    let source = source::Source {
        entity: Some(select::Target::World(row.public.uid)),
        position: row.public.position,
        yaw: row.public.yaw,
        pitch: data.x_rot,
        anchor: EntityAnchor::Feet,
        eye_height: 0.0,
        island_bound: true,
        dim: Some(dim),
    };
    let mut context = Context {
        world,
        row,
        source,
        read_block: &read_block,
        nbt_count: 0,
    };
    if let Some(resolved) = context
        .component(&raw, 0)
        .and_then(|part| checked_component(part.tag()))
    {
        swap_text(row, resolved.tag().clone());
    }
}

struct Context<'a, D> {
    world: &'a D,
    row: &'a EntityRow,
    source: source::Source,
    read_block: &'a dyn Fn(BlockPos) -> Option<Tag>,
    nbt_count: usize,
}

#[derive(Clone, Copy)]
enum Selected {
    Source,
    Live(select::Target),
}

impl<D: Dims> Context<'_, D> {
    fn select(&self, pattern: &str) -> Option<Vec<Selected>> {
        let mut reader = StringReader::new(pattern);
        let Value::Entity(selector) = parse_entity(&mut reader, false, false).ok()? else {
            return None;
        };
        if reader.can_read() {
            return None;
        }
        self.selected(&selector)
    }

    fn selected(&self, selector: &EntitySelector) -> Option<Vec<Selected>> {
        if selector.current_entity {
            let found =
                select::matches_self(self.row, selector, &self.world.here().global.scoreboard);
            return Some(found.then_some(Selected::Source).into_iter().collect());
        }
        select::targets_with(self.world, self.source, permission::GAMEMASTERS, selector)
            .ok()
            .map(|targets| targets.into_iter().map(Selected::Live).collect())
    }

    fn holder(&self, target: Selected) -> Option<String> {
        match target {
            Selected::Source => Some(crate::scoreboard::entity_holder(&self.row.public)),
            Selected::Live(target) => {
                crate::scoreboard::holder_names(self.world.holder(target), &[target]).pop()
            }
        }
    }

    fn name(&self, target: Selected) -> Option<Component> {
        let board = &self.world.here().global.scoreboard;
        let public = match target {
            Selected::Source => &self.row.public,
            Selected::Live(target @ select::Target::World(id)) => {
                self.world.holder(target).entities.public_at(id)?
            }
            Selected::Live(target @ select::Target::Player(id)) => {
                let player = self.world.holder(target).players.get(&id)?;
                return Some(crate::player_death::player_display_name(
                    board,
                    &player.name,
                    *player.uuid.as_bytes(),
                ));
            }
        };
        crate::vehicle_display_name::of(board, public).or_else(|| {
            let kind = mc_bamboo_data::registries::entity_type::name_of(public.kind.entity_type())?;
            let name = source::display_name(self.world, select::Target::World(public.uid))?;
            Some(crate::vehicle_display_name::styled_with_uuid(
                board,
                uuid::Uuid::from_bytes(archive::entity::public_uuid(public)),
                kind,
                name,
            ))
        })
    }

    fn component(&mut self, tag: &Tag, depth: u32) -> Option<Component> {
        let Tag::Compound(fields) = tag else {
            return Some(Component::trusted(tag.clone()));
        };
        if depth > 100 {
            return Some(Component::trusted(tag.clone()));
        }
        let child = depth + 1;
        let mut out = if let Some(Tag::String(pattern)) = field(fields, "selector") {
            let sep = self.separator(fields, child, Component::text(", ").color(Color::Gray))?;
            let names: Vec<_> = self
                .select(pattern)?
                .into_iter()
                .filter_map(|target| self.name(target))
                .collect();
            let mut names = names.into_iter();
            match (names.next(), names.len()) {
                (None, _) => Component::text(""),
                (Some(one), 0) => one,
                (Some(first), _) => names.fold(Component::text("").extra(first), |out, name| {
                    out.extra(sep.clone()).extra(name)
                }),
            }
        } else if let Some(Tag::Compound(score)) = field(fields, "score") {
            let name = string_field(score, "name")?;
            let holder = if name == "*" {
                self.holder(Selected::Source)?
            } else {
                match self.select(&name).unwrap_or_default().as_slice() {
                    [] => name,
                    [one] => self.holder(*one)?,
                    _ => return None,
                }
            };
            self.world
                .here()
                .global
                .scoreboard
                .formatted_score(&holder, &string_field(score, "objective")?)
                .unwrap_or_else(|| Component::text(""))
        } else if field(fields, "nbt").is_some() {
            self.nbt(fields, child)?
        } else {
            let mut content = Vec::new();
            for (key, value) in fields {
                if is_style(key) || key == "extra" {
                    continue;
                }
                let value = match (key.as_str(), value) {
                    ("with", Tag::List(args)) => Tag::List(
                        args.iter()
                            .map(|arg| Some(self.component(arg, child)?.tag().clone()))
                            .collect::<Option<_>>()?,
                    ),
                    ("fallback", value) if field(fields, "translate").is_none() => {
                        self.component(value, child)?.tag().clone()
                    }
                    _ => value.clone(),
                };
                content.push((key.clone(), value));
            }
            Component::trusted(Tag::Compound(content))
        };
        if let Some(Tag::List(children)) = field(fields, "extra") {
            for item in children {
                out = out.extra(self.component(item, child)?);
            }
        }
        for (key, value) in fields.iter().filter(|(key, _)| is_style(key)) {
            let mut value = value.clone();
            if key == "hover_event"
                && let Some(hover) = hover_text(&value)
            {
                let resolved = self.component(hover, child)?;
                if let Tag::Compound(fields) = &mut value
                    && let Some((_, slot)) = fields.iter_mut().find(|(key, _)| key == "value")
                {
                    *slot = resolved.tag().clone();
                }
            }
            out = out.with_entry(key, value);
        }
        Some(out)
    }

    fn separator(
        &mut self,
        fields: &[(String, Tag)],
        depth: u32,
        default: Component,
    ) -> Option<Component> {
        match field(fields, "separator") {
            Some(value) => self.component(value, depth),
            None => Some(default),
        }
    }

    fn nbt(&mut self, fields: &[(String, Tag)], depth: u32) -> Option<Component> {
        if self.nbt_count > 65536 {
            return Some(Component::text(""));
        }
        self.nbt_count += 1;
        let roots = if let Some(Tag::String(id)) = field(fields, "storage") {
            vec![self.world.here().global.command_storage.get(id)]
        } else if let Some(Tag::String(coords)) = field(fields, "block") {
            resolve_block_pos(coords, self.source)
                .and_then(self.read_block)
                .into_iter()
                .collect()
        } else if let Some(Tag::String(pattern)) = field(fields, "entity") {
            self.select(pattern)?
                .into_iter()
                .filter_map(|target| match target {
                    Selected::Source => archive::write_entity(self.row).ok(),
                    Selected::Live(entity) => data_source::read_view_in(
                        self.world,
                        &data_source::Source {
                            kind: data_source::Kind::Entity,
                            entity: Some(entity),
                            block: None,
                            storage: None,
                        },
                    )
                    .ok(),
                })
                .map(|mut root| {
                    // NbtPredicate.getEntityTagToCompare 只去根实体的 id，乘客保留类型。
                    // saveWithoutId omits only the root type and keeps passenger types.
                    if let Tag::Compound(fields) = &mut root {
                        fields.retain(|(key, _)| key != "id");
                    }
                    root
                })
                .collect()
        } else {
            Vec::new()
        };
        let sep = self.separator(fields, depth, Component::text(", "))?;
        let parts = nbt_parts(fields, &roots, |item| self.component(item, depth));
        Some(
            parts
                .into_iter()
                .reduce(|a, b| a.extra(sep.clone()).extra(b))
                .unwrap_or_else(|| Component::text("")),
        )
    }
}

fn is_style(key: &str) -> bool {
    matches!(
        key,
        "color"
            | "shadow_color"
            | "bold"
            | "italic"
            | "underlined"
            | "strikethrough"
            | "obfuscated"
            | "click_event"
            | "hover_event"
            | "insertion"
            | "font"
    )
}
