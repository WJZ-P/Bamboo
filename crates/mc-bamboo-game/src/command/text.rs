//! `/tellraw` 和文本组件参数的公共处理。
//!
//! 官方 `TellRawCommand` 对每个目标重新解析一遍组件：`ComponentArgument.getResolvedComponent`
//! 用 `ComponentUtils.resolve`，`selector` 换成实体的显示名列表，`score` 查计分板，`nbt`
//! 查 `block` / `entity` / `storage` 数据源再按 `NbtPath` 渲染。Bamboo 没有玩家的存档 NBT，
//! 所以 `nbt` 的 `entity` 来源指向玩家时按「查不到东西」处理，结果为空文本。
//!
//! `/tellraw` and shared handling for component arguments. Official
//! `ComponentArgument.getResolvedComponent` resolves the component once per target:
//! `selector` becomes a list of entity names, `score` queries the scoreboard, and `nbt`
//! reads a `block` / `entity` / `storage` source and renders it through an `NbtPath`.
//! Bamboo has no player save NBT, so an `nbt` `entity` source pointing at a player
//! resolves to empty text, the official result when no value is found.

pub(crate) mod display;

use mc_bamboo_command::{ParsedCommand, Value, argument::entity::parse_entity, permission};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::{NbtPath, Tag};
use mc_bamboo_protocol::{components::text::checked_component, text::Component};

use crate::command::CommandWorld;
use crate::{
    command::{
        data_source,
        feedback::{self, CommandFail, fail},
        nbt_visitor, select, source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    scoreboard::Scoreboard,
};

/// 官方 `ComponentUtils.DEFAULT_SEPARATOR`：灰色、文本是 `DEFAULT_SEPARATOR_TEXT`（`", "`，逗号后有空格）。
///
/// Official `ComponentUtils.DEFAULT_SEPARATOR`: `DEFAULT_SEPARATOR_TEXT` (`", "`, a comma and a
/// space), styled gray.
const DEFAULT_SEPARATOR: &str = ", ";

/// 按官方组件 `Codec` 校验命令里的 SNBT 标签。失败时 `argument.component.invalid`。
///
/// Validates a parsed SNBT tag with the official component codec. Invalid input
/// produces `argument.component.invalid`.
pub(crate) fn component(parsed: &ParsedCommand, name: &str) -> Result<Component, CommandFail> {
    let tag = parsed
        .get(name)
        .and_then(Value::as_component)
        .ok_or_else(|| fail("command.failed"))?;
    checked_component(tag).ok_or_else(|| feedback::CommandFail {
        message: Component::translate("argument.component.invalid", ["invalid component".into()]),
        cursor: None,
    })
}

/// 官方 `ComponentArgument.getResolvedComponent(context, name)`：按命令来源解析一次。
///
/// `ResolutionContext.create(source)` 没有 entity override，所以 `score` 里的 `*`
/// 指命令来源自己；`/tellraw` 和 `/title` 才用带接收者覆盖的 [`resolve`]。
///
/// Official `ComponentArgument.getResolvedComponent(context, name)`: resolve once
/// against the command source. `ResolutionContext.create(source)` has no entity
/// override, so `*` in a score component means the source itself.
pub(crate) fn resolved_component(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    parsed: &ParsedCommand,
    name: &str,
) -> Result<Component, CommandFail> {
    let tag = parsed
        .get(name)
        .and_then(Value::as_component)
        .ok_or_else(|| fail("command.failed"))?;
    let uuid = region
        .holder(select::Target::Player(source))
        .players
        .get(&source)
        .map(|player| player.uuid)
        .unwrap_or_default();
    Ok(resolve(scoreboard, region, source, source, uuid, tag, 0))
}

/// 官方 `ComponentUtils.resolve`：发给每个目标前把动态内容展开。
///
/// `ResolutionContext.withEntityOverride(target)` 只影响 `@s` 和 `score` 的 `*` 名字，
/// 选择器本身仍以命令来源为基准查实体。
///
/// Official `ComponentUtils.resolve`. `withEntityOverride` only changes what `@s`
/// inside a `score`/`selector` component resolves to; the source still owns the
/// selector's position and permission checks.
pub(crate) fn resolve(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    target: PlayerId,
    target_uuid: uuid::Uuid,
    component: &Tag,
    depth: u32,
) -> Component {
    if depth > 64 {
        return Component::text("");
    }
    match component {
        Tag::List(items) => {
            let mut first = Component::text("");
            for (index, item) in items.iter().enumerate() {
                let part = resolve(
                    scoreboard,
                    region,
                    source,
                    target,
                    target_uuid,
                    item,
                    depth + 1,
                );
                if index == 0 {
                    first = part;
                } else {
                    first = first.extra(part);
                }
            }
            first
        }
        Tag::Compound(entries) => {
            let mut out = resolve_content(
                scoreboard,
                region,
                source,
                target,
                target_uuid,
                entries,
                depth,
            );
            if let Some(Tag::List(children)) = field(entries, "extra") {
                for child in children {
                    out = out.extra(resolve(
                        scoreboard,
                        region,
                        source,
                        target,
                        target_uuid,
                        child,
                        depth + 1,
                    ));
                }
            }
            resolved_style(out, entries, |hover| {
                Some(resolve(
                    scoreboard,
                    region,
                    source,
                    target,
                    target_uuid,
                    hover,
                    depth + 1,
                ))
            })
            .unwrap_or_else(|| Component::text(""))
        }
        Tag::String(text) => Component::text(text.clone()),
        // 校验过的组件树不会走到这里。
        _ => Component::text(""),
    }
}

/// 官方 `ComponentUtils.resolve` 会抛 `CommandSyntaxException` 的时候：选择器（`selector`
/// 内容、`nbt` 的 `entity` 来源、`score` 的名字）因为权限不够被拒（`checkPermissions`），或者
/// `score` 的名字选中了不止一个实体（`ERROR_NOT_SINGLE_ENTITY`）。选择器写错的也算，Bamboo
/// 的 [`resolve`] 会把这些地方换成空文本，需要「失败就保留原文」的调用方先用这个判断。
///
/// When vanilla `ComponentUtils.resolve` throws `CommandSyntaxException`: a selector (the
/// `selector` content, the `entity` source of `nbt`, the `score` name) refused for lack of
/// permission (`checkPermissions`), or a `score` name selecting more than one entity
/// (`ERROR_NOT_SINGLE_ENTITY`). A malformed selector counts too. [`resolve`] turns these into
/// empty text, so callers that keep the original on failure check this first.
pub(crate) fn resolve_throws(
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    component: &Tag,
) -> bool {
    throws(region, source, level_of(region, source), component, 0)
}

fn throws(
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    level: u8,
    component: &Tag,
    depth: u32,
) -> bool {
    if depth > 64 {
        return false;
    }
    let select = |pattern: &str| {
        let mut reader = mc_bamboo_command::StringReader::new(pattern);
        match parse_entity(&mut reader, false, false) {
            Ok(Value::Entity(selector)) if !reader.can_read() => {
                select::targets_with(region, source::of(region.here(), source), level, &selector)
                    .ok()
            }
            _ => None,
        }
    };
    let entries = match component {
        Tag::List(items) => {
            return items
                .iter()
                .any(|item| throws(region, source, level, item, depth + 1));
        }
        Tag::Compound(entries) => entries,
        _ => return false,
    };
    if let Some(Tag::String(pattern)) = field(entries, "selector")
        && select(pattern).is_none()
    {
        return true;
    }
    if let Some(Tag::Compound(score)) = field(entries, "score")
        && let Some(name) = string_field(score, "name")
        && name != "*"
    {
        let mut reader = mc_bamboo_command::StringReader::new(&name);
        // 名字解析不成选择器时按纯名字查分，不抛。
        // A name that does not parse as a selector is looked up as a plain name.
        if matches!(
            parse_entity(&mut reader, false, false),
            Ok(Value::Entity(_))
        ) && !reader.can_read()
            && select(&name).is_none_or(|found| found.len() > 1)
        {
            return true;
        }
    }
    if field(entries, "nbt").is_some()
        && let Some(Tag::String(pattern)) = field(entries, "entity")
        && select(pattern).is_none()
    {
        return true;
    }
    let nested = ["extra", "with", "separator", "fallback"]
        .into_iter()
        .filter_map(|key| field(entries, key))
        .chain(field(entries, "hover_event").and_then(hover_text));
    for child in nested {
        if throws(region, source, level, child, depth + 1) {
            return true;
        }
    }
    false
}

fn hover_text(tag: &Tag) -> Option<&Tag> {
    let Tag::Compound(fields) = tag else {
        return None;
    };
    matches!(field(fields, "action"), Some(Tag::String(s)) if s == "show_text")
        .then(|| field(fields, "value"))
        .flatten()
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

fn resolved_style(
    mut out: Component,
    fields: &[(String, Tag)],
    mut resolve: impl FnMut(&Tag) -> Option<Component>,
) -> Option<Component> {
    for (key, value) in fields.iter().filter(|(key, _)| is_style(key)) {
        let mut value = value.clone();
        if key == "hover_event"
            && let Some(hover) = hover_text(&value)
        {
            let resolved = resolve(hover)?;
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

fn resolve_content(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    target: PlayerId,
    target_uuid: uuid::Uuid,
    entries: &[(String, Tag)],
    depth: u32,
) -> Component {
    let kind = match field(entries, "type") {
        Some(Tag::String(kind)) => kind.as_str(),
        Some(_) => return Component::text(""),
        None => match () {
            () if field(entries, "selector").is_some() => "selector",
            () if field(entries, "score").is_some() => "score",
            () if field(entries, "nbt").is_some() => "nbt",
            () if field(entries, "translate").is_some() => "translatable",
            () if field(entries, "keybind").is_some() => "keybind",
            () if field(entries, "sprite").is_some() || field(entries, "player").is_some() => {
                "object"
            }
            () => "text",
        },
    };
    match kind {
        "text" => Component::text(string_field(entries, "text").unwrap_or_default()),
        "translatable" => {
            let key = string_field(entries, "translate").unwrap_or_default();
            let mut args = Vec::new();
            if let Some(Tag::List(with)) = field(entries, "with") {
                for value in with {
                    let arg = match value {
                        Tag::Compound(_) | Tag::List(_) => resolve(
                            scoreboard,
                            region,
                            source,
                            target,
                            target_uuid,
                            value,
                            depth + 1,
                        )
                        .into(),
                        Tag::String(text) => text.clone().into(),
                        Tag::Byte(value) => i32::from(*value).into(),
                        Tag::Short(value) => i32::from(*value).into(),
                        Tag::Int(value) => (*value).into(),
                        Tag::Long(value) => (*value).into(),
                        Tag::Float(value) => (*value).into(),
                        Tag::Double(value) => (*value).into(),
                        _ => "".into(),
                    };
                    args.push(arg);
                }
            }
            Component::translate(key, args)
        }
        "keybind" => Component::text("").with_entry(
            "keybind",
            Tag::String(string_field(entries, "keybind").unwrap_or_default()),
        ),
        "selector" => selector_text(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            entries,
            depth,
        ),
        "score" => score_text(scoreboard, region, source, target, target_uuid, entries),
        "object" => object_text(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            entries,
            depth,
        ),
        "nbt" => nbt_text(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            entries,
            depth,
        ),
        _ => Component::text(""),
    }
}

/// 官方 `NbtContents.resolve`：按数据源取出根复合标签，用 `NbtPath` 收集所有匹配的标签，
/// 再按 `interpret` 决定把标签当文本组件展开（`ComponentSerialization.CODEC`）还是按
/// `TextComponentTagVisitor` 渲染，最后用 `separator` 连起来。取不到数据或路径解不开时
/// 是空文本。
///
/// Official `NbtContents.resolve`: read the root tags from the data source, collect
/// every tag matched by the `NbtPath`, then either interpret each tag as a component
/// (`ComponentSerialization.CODEC`) or render it with `TextComponentTagVisitor`, joined
/// by `separator`. No data or an invalid path yields empty text.
fn nbt_text(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    target: PlayerId,
    target_uuid: uuid::Uuid,
    entries: &[(String, Tag)],
    depth: u32,
) -> Component {
    let separator = match field(entries, "separator") {
        Some(tag) => resolve(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            tag,
            depth + 1,
        ),
        // 官方 `ComponentUtils.DEFAULT_NO_STYLE_SEPARATOR`，没有灰色样式。
        // Official `ComponentUtils.DEFAULT_NO_STYLE_SEPARATOR`, without the gray style.
        None => Component::text(", "),
    };

    let roots = nbt_source_tags(region, source, entries);
    let parts = nbt_parts(entries, &roots, |component| {
        Some(resolve(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            component,
            depth + 1,
        ))
    });

    // 官方 `reduce((left, right) -> left.append(sep).append(right))`，空流是空文本。
    // Official `reduce((left, right) -> left.append(sep).append(right))`; an empty
    // stream is empty text.
    let mut out = Component::text("");
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            out = out.extra(separator.clone());
        }
        out = out.extra(part);
    }
    out
}

/// 按路径展开根标签，interpret 解码或解析失败时只跳过该匹配项。
///
/// Expand the path over the roots, skipping individual invalid interpreted components.
pub(crate) fn nbt_parts(
    entries: &[(String, Tag)],
    roots: &[Tag],
    mut resolve: impl FnMut(&Tag) -> Option<Component>,
) -> Vec<Component> {
    let Some(Tag::String(path)) = field(entries, "nbt") else {
        return Vec::new();
    };
    let Ok(path) = NbtPath::parse(path) else {
        return Vec::new();
    };
    let interpret = byte_flag(entries, "interpret");
    let rich = !byte_flag(entries, "plain");
    roots
        .iter()
        .flat_map(|root| path.get(root))
        .filter_map(|matched| {
            if interpret {
                resolve(checked_component(matched)?.tag())
            } else {
                Some(nbt_visitor::visit(matched, rich))
            }
        })
        .collect()
}

/// 官方 `DataSource.getData(source)` 的三种来源，返回每条根复合标签。
///
/// The three official `DataSource.getData(source)` variants, as root tags.
fn nbt_source_tags(
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    entries: &[(String, Tag)],
) -> Vec<Tag> {
    let command_source = source::of(region, source);
    let read =
        |source_value: data_source::Source| data_source::read_view_in(region, &source_value).ok();
    let blank = || data_source::Source {
        kind: data_source::Kind::Storage,
        block: None,
        entity: None,
        storage: None,
    };

    if let Some(Tag::String(id)) = field(entries, "storage") {
        let mut value = blank();
        value.kind = data_source::Kind::Storage;
        value.storage = Some(id.clone());
        return read(value).into_iter().collect();
    }
    if let Some(Tag::String(coordinates)) = field(entries, "block") {
        let Some(pos) = resolve_block_pos(coordinates, command_source) else {
            return Vec::new();
        };
        let mut value = blank();
        value.kind = data_source::Kind::Block;
        value.block = Some(pos);
        return read(value).into_iter().collect();
    }
    if let Some(Tag::String(pattern)) = field(entries, "entity") {
        let mut reader = mc_bamboo_command::StringReader::new(pattern);
        let Ok(Value::Entity(selector)) = parse_entity(&mut reader, false, false) else {
            return Vec::new();
        };
        if reader.can_read() {
            return Vec::new();
        }
        let Ok(targets) =
            select::targets_with(region, command_source, level_of(region, source), &selector)
        else {
            return Vec::new();
        };
        return targets
            .into_iter()
            .filter_map(|target| {
                let mut value = blank();
                value.kind = data_source::Kind::Entity;
                value.entity = Some(target);
                read(value)
            })
            .collect();
    }
    Vec::new()
}

/// 官方 `Coordinates.getBlockPos(sender)`：把 `block` 字符串按命令来源解成方块坐标。
///
/// Official `Coordinates.getBlockPos(sender)`: resolve the `block` string against the
/// command source into a block position.
fn resolve_block_pos(text: &str, command_source: source::Source) -> Option<BlockPos> {
    let mut reader = mc_bamboo_command::StringReader::new(text);
    let value = mc_bamboo_command::argument::coordinates::parse_block_pos(&mut reader).ok()?;
    if reader.can_read() {
        return None;
    }
    let coordinates = value.as_block_pos()?;
    Some(BlockPos::containing(source::position(
        coordinates,
        command_source,
    )))
}

/// 官方 `lenient_bool` 写出来的字节标志。
///
/// The byte flag official `lenient_bool` writes out.
fn byte_flag(entries: &[(String, Tag)], name: &str) -> bool {
    matches!(field(entries, name), Some(Tag::Byte(value)) if *value != 0)
}

/// 官方 `ScoreContents.resolve`：`*` 换成接收者，选择器要求正好一个实体，
/// 然后按 `ScoreContents.getScore` 到计分板取分数并套用数字格式。
fn score_text(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    target: PlayerId,
    target_uuid: uuid::Uuid,
    entries: &[(String, Tag)],
) -> Component {
    let Some(Tag::Compound(score)) = field(entries, "score") else {
        return Component::text("");
    };
    let objective = string_field(score, "objective").unwrap_or_default();
    let name = string_field(score, "name").unwrap_or_default();
    let holder = if name == "*" {
        scoreboard_name(region, target)
    } else {
        let mut reader = mc_bamboo_command::StringReader::new(&name);
        let found = match parse_entity(&mut reader, false, false) {
            Ok(Value::Entity(selector)) if !reader.can_read() => {
                select::mention(region, source, level_of(region, source), &selector)
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        match found.as_slice() {
            [] => name,
            [only] => scoreboard_name(region, *only),
            _ => return Component::text(""),
        }
    };
    let _ = target_uuid;
    scoreboard
        .formatted_score(&holder, &objective)
        .unwrap_or_else(|| Component::text(""))
}

fn scoreboard_name(region: &impl crate::command::command_world::Dims, id: PlayerId) -> String {
    region
        .holder(crate::command::select::Target::Player(id))
        .players
        .get(&id)
        .map(|player| player.name.clone())
        .unwrap_or_default()
}

/// 官方 `ObjectContents.resolve`：默认的对象校验器恒为真，所以图集精灵和玩家头像
/// 都原样保留；`fallback` 先按 `ComponentUtils.resolve` 展开，再一起写回去。
fn object_text(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    target: PlayerId,
    target_uuid: uuid::Uuid,
    entries: &[(String, Tag)],
    depth: u32,
) -> Component {
    let mut out = Component::text("");
    for (key, value) in entries {
        if matches!(
            key.as_str(),
            "object" | "sprite" | "atlas" | "player" | "hat"
        ) {
            out = out.with_entry(key, value.clone());
        }
    }
    if let Some(fallback) = field(entries, "fallback") {
        let resolved = resolve(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            fallback,
            depth + 1,
        );
        out = out.with_entry("fallback", resolved.tag().clone());
    }
    out
}

fn selector_text(
    scoreboard: &Scoreboard,
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    target: PlayerId,
    target_uuid: uuid::Uuid,
    entries: &[(String, Tag)],
    depth: u32,
) -> Component {
    let Some(pattern) = string_field(entries, "selector") else {
        return Component::text("");
    };
    let level = level_of(region, source);
    let mut reader = mc_bamboo_command::StringReader::new(&pattern);
    let Ok(Value::Entity(selector)) = parse_entity(&mut reader, false, false) else {
        return Component::text("");
    };
    if reader.can_read() {
        return Component::text("");
    }
    let mut overridden = selector;
    if overridden.is_self_selector() {
        overridden.uuid = Some(target_uuid);
        overridden.player_name = None;
        overridden.current_entity = false;
    }
    let names = select::mention(region, source, level, &overridden)
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            region
                .holder(crate::command::select::Target::Player(id))
                .players
                .get(&id)
                .map(|player| player.name.clone())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    let separator = match field(entries, "separator") {
        Some(tag) => resolve(
            scoreboard,
            region,
            source,
            target,
            target_uuid,
            tag,
            depth + 1,
        ),
        None => Component::text(DEFAULT_SEPARATOR).color(mc_bamboo_protocol::text::Color::Gray),
    };
    let mut list = Component::text("");
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            list = list.extra(separator.clone());
        }
        list = list.extra(Component::text(name.clone()));
    }
    list
}

fn field<'a>(entries: &'a [(String, Tag)], name: &str) -> Option<&'a Tag> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn string_field(entries: &[(String, Tag)], name: &str) -> Option<String> {
    match field(entries, name) {
        Some(Tag::String(text)) => Some(text.clone()),
        _ => None,
    }
}

pub(crate) fn tellraw(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get("targets")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let targets = select::players(region, id, level_of(region, id), selector)?;
    let raw = component(parsed, "message")?;
    // 官方 `TellRawCommand` 每发给一名玩家计一次，返回玩家数。
    // Official `TellRawCommand` counts each player it sends to and returns the count.
    feedback::set_count(targets.len());
    for target in targets {
        let target_uuid = region
            .players
            .get(&target)
            .map(|player| player.uuid)
            .unwrap_or_default();
        // 计分板读岛上的全局快照。
        // The scoreboard comes from the island's global snapshot.
        let resolved = resolve(
            &region.global.scoreboard,
            region,
            id,
            target,
            target_uuid,
            raw.tag(),
            0,
        );
        // 官方 `TellRawCommand` 对每个目标调 `player.sendSystemMessage`，隐藏聊天的不发。
        //
        // Official `TellRawCommand` calls `player.sendSystemMessage` for each target;
        // hidden chat is skipped.
        crate::chat::send_system_message(region, target, &resolved, false);
    }
    Ok(())
}

/// 供其他命令读取目标的权限等级。
pub(crate) fn level_of(region: &impl crate::command::command_world::Dims, id: PlayerId) -> u8 {
    if let Some(level) = crate::command::source::bound_permission(id) {
        return level;
    }
    region
        .holder(crate::command::select::Target::Player(id))
        .players
        .get(&id)
        .map(|player| player.permission_level)
        .unwrap_or(permission::ALL)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    /// 把组件里所有 `text` 段拼起来，只比字面文本（样式不影响显示出来的字）。
    ///
    /// Concatenate every `text` run of a component; only the literal text matters,
    /// since styles do not change the displayed characters.
    fn plain_text(component: &Component) -> String {
        fn collect(tag: &Tag, out: &mut String) {
            match tag {
                Tag::String(text) => out.push_str(text),
                Tag::Compound(entries) => {
                    if let Some((_, Tag::String(text))) =
                        entries.iter().find(|(key, _)| key == "text")
                    {
                        out.push_str(text);
                    }
                    for (key, value) in entries {
                        if key == "extra" {
                            collect(value, out);
                        }
                    }
                }
                Tag::List(items) => {
                    for item in items {
                        collect(item, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = String::new();
        collect(component.tag(), &mut out);
        out
    }

    #[test]
    fn nbt_component_reads_command_storage_and_interprets_a_tag() {
        let (global, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        region.global.command_storage.set(
            "minecraft:demo",
            Tag::Compound(vec![
                ("value".into(), Tag::Int(7)),
                (
                    "component".into(),
                    Tag::Compound(vec![("text".into(), Tag::String("hello".into()))]),
                ),
            ]),
        );
        let direct = Tag::Compound(vec![
            ("nbt".into(), Tag::String("value".into())),
            ("storage".into(), Tag::String("minecraft:demo".into())),
            ("plain".into(), Tag::Byte(1)),
        ]);
        assert_eq!(
            plain_text(&resolve(
                global.scoreboard(),
                &region,
                id,
                id,
                Uuid::nil(),
                &direct,
                0,
            )),
            "7"
        );
        // `interpret` 把整条标签当文本组件展开。
        // `interpret` expands the whole tag as a text component.
        let interpreted = Tag::Compound(vec![
            ("nbt".into(), Tag::String("component".into())),
            ("storage".into(), Tag::String("minecraft:demo".into())),
            ("interpret".into(), Tag::Byte(1)),
        ]);
        assert_eq!(
            plain_text(&resolve(
                global.scoreboard(),
                &region,
                id,
                id,
                Uuid::nil(),
                &interpreted,
                0,
            )),
            "hello"
        );
    }

    #[test]
    fn nbt_component_joins_matches_with_the_separator() {
        let (global, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        region.global.command_storage.set(
            "minecraft:demo",
            Tag::Compound(vec![(
                "a".into(),
                Tag::List(vec![Tag::Int(1), Tag::Int(2), Tag::Int(3)]),
            )]),
        );
        let default_separator = Tag::Compound(vec![
            ("nbt".into(), Tag::String("a[]".into())),
            ("storage".into(), Tag::String("minecraft:demo".into())),
            ("plain".into(), Tag::Byte(1)),
        ]);
        assert_eq!(
            plain_text(&resolve(
                global.scoreboard(),
                &region,
                id,
                id,
                Uuid::nil(),
                &default_separator,
                0,
            )),
            "1, 2, 3"
        );
        let custom_separator = Tag::Compound(vec![
            ("nbt".into(), Tag::String("a[]".into())),
            ("storage".into(), Tag::String("minecraft:demo".into())),
            ("plain".into(), Tag::Byte(1)),
            ("separator".into(), Tag::String(" | ".into())),
        ]);
        assert_eq!(
            plain_text(&resolve(
                global.scoreboard(),
                &region,
                id,
                id,
                Uuid::nil(),
                &custom_separator,
                0,
            )),
            "1 | 2 | 3"
        );
    }

    #[test]
    fn nbt_component_reads_a_block_entity() {
        let (global, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        let y = mc_bamboo_world::flat::surface_y() + 1;
        let pos = mc_bamboo_core::BlockPos::new(8, y, 8);
        assert!(region.chunks.set_block(pos, mc_bamboo_data::blocks::CHEST));
        let component = Tag::Compound(vec![
            ("nbt".into(), Tag::String("id".into())),
            ("block".into(), Tag::String(format!("8 {y} 8"))),
            ("plain".into(), Tag::Byte(1)),
        ]);
        assert_eq!(
            plain_text(&resolve(
                global.scoreboard(),
                &region,
                id,
                id,
                Uuid::nil(),
                &component,
                0,
            )),
            "\"minecraft:chest\""
        );
    }

    #[test]
    fn nbt_component_with_no_matching_data_is_empty() {
        let (global, region, id) = crate::command::tests::world_with("Kitten", 2);
        let component = Tag::Compound(vec![
            ("nbt".into(), Tag::String("value".into())),
            ("storage".into(), Tag::String("minecraft:missing".into())),
        ]);
        assert_eq!(
            plain_text(&resolve(
                global.scoreboard(),
                &region,
                id,
                id,
                Uuid::nil(),
                &component,
                0,
            )),
            ""
        );
    }

    #[test]
    fn score_components_read_the_scoreboard_and_nbt_reads_the_player() {
        let (mut global, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        global.scoreboard_mut().add_objective(
            "kills",
            "dummy",
            false,
            false,
            Component::text("kills"),
        );
        global.scoreboard_mut().set_score(
            &crate::scoreboard::Holder {
                name: "Kitten".into(),
                display: None,
            },
            "kills",
            7,
            &mut region,
        );
        let score = Tag::Compound(vec![(
            "score".into(),
            Tag::Compound(vec![
                ("name".into(), Tag::String("*".into())),
                ("objective".into(), Tag::String("kills".into())),
            ]),
        )]);
        assert_eq!(
            resolve(global.scoreboard(), &region, id, id, Uuid::nil(), &score, 0),
            Component::text("7")
        );
        let nbt = Tag::Compound(vec![
            ("nbt".into(), Tag::String("Inventory".into())),
            ("entity".into(), Tag::String("@s".into())),
        ]);
        // 玩家也有 `getEntityTagToCompare` 的标签：空物品栏渲染成 `[]`。
        // A player has a `getEntityTagToCompare` tag too: the empty inventory renders as `[]`.
        let rendered = resolve(global.scoreboard(), &region, id, id, Uuid::nil(), &nbt, 0);
        assert_ne!(rendered, Component::text(""));
        assert!(
            rendered.tag().to_snbt().contains("["),
            "{}",
            rendered.tag().to_snbt()
        );
    }

    /// 官方 `ComponentUtils.DEFAULT_SEPARATOR` 是灰色的 `", "`（`DEFAULT_SEPARATOR_TEXT`）。
    ///
    /// Vanilla `ComponentUtils.DEFAULT_SEPARATOR` is a gray `", "` (`DEFAULT_SEPARATOR_TEXT`).
    #[test]
    fn selectors_are_joined_with_the_official_separator() {
        let scene = crate::command::test_support::Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
        let id = scene.id(0);
        let selector = Tag::Compound(vec![("selector".into(), Tag::String("@a".into()))]);
        let resolved = resolve(
            &scene.region.global.scoreboard,
            &scene.region,
            id,
            id,
            Uuid::nil(),
            &selector,
            0,
        );
        assert_eq!(plain_text(&resolved), "Kitten, Mochi");
        let Tag::Compound(entries) = resolved.tag() else {
            panic!("选择器展开成复合标签");
        };
        let Some((_, Tag::List(extra))) = entries.iter().find(|(key, _)| key == "extra") else {
            panic!("名字在 extra 里");
        };
        assert_eq!(
            extra[1],
            Tag::Compound(vec![
                ("text".into(), Tag::String(", ".into())),
                ("color".into(), Tag::String("gray".into())),
            ])
        );
    }

    #[test]
    fn object_components_keep_their_sprite_and_resolve_their_fallback() {
        let (global, region, id) = crate::command::tests::world_with("Kitten", 2);
        let component = Tag::Compound(vec![
            ("sprite".into(), Tag::String("minecraft:block/stone".into())),
            ("fallback".into(), Tag::String("stone".into())),
        ]);
        let resolved = resolve(
            global.scoreboard(),
            &region,
            id,
            id,
            Uuid::nil(),
            &component,
            0,
        );
        let Tag::Compound(entries) = resolved.tag() else {
            panic!("object 应该还是复合标签");
        };
        assert!(
            entries.iter().any(|(key, value)| key == "sprite"
                && *value == Tag::String("minecraft:block/stone".into()))
        );
        assert!(entries.iter().any(|(key, _)| key == "fallback"));
    }
}
