//! `/data`：官方 `DataCommands` 的执行入口。
//!
//! 本期执行 `get` / `merge` / `remove` 和 `modify set|merge|append|prepend|insert`
//! 配 `value` / `from` / `string` / `compute`。
//! 三种数据源共用 `data_source`，实体走存档 codec，方块实体走游戏层那四张表。
//!
//! `/data`: official `DataCommands` execution. This round runs `get`, `merge`,
//! `remove` and `modify ... value|from|string|compute`. All three sources share `data_source`.

use mc_bamboo_command::{NodeKind, ParsedCommand, Value};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::{NbtPath, Tag};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::{
        commands,
        data_source::{self, Kind, Source},
        feedback::{self, CommandFail, fail, fail_with},
        select, source,
    },
    global::Global,
    inbound::PlayerId,
};

/// 所有 `/data` 可执行节点的动作。
pub(crate) fn data(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let words = literal_words(parsed);
    let has = |name: &str| words.iter().any(|word| word == name);
    let operation = ["get", "merge", "remove", "modify"]
        .into_iter()
        .find(|name| has(name))
        .ok_or_else(|| fail("command.failed"))?;
    let Some(kind) = target_kind(&words) else {
        return Err(fail("command.failed"));
    };
    let command_source = source::of(region, id);
    let target = target(global, region, id, parsed, kind, &command_source)?;
    match operation {
        "get" => get(global, region, id, parsed, &target),
        "merge" => merge(global, region, id, parsed, &target),
        "remove" => remove(global, region, id, parsed, &target),
        "modify" => modify(global, region, id, parsed, &target, &words),
        _ => Err(fail("command.failed")),
    }
}

/// 官方 `DataCommands`：目标种类是 `get|merge|remove|modify` 后面第一个 `block` / `entity` /
/// `storage` 字面量；`from` 后面再出现的是来源的种类。
///
/// Official `DataCommands`: the target kind is the first `block` / `entity` / `storage`
/// literal after `get|merge|remove|modify`; one appearing again after `from` is the
/// source's kind.
fn target_kind(words: &[String]) -> Option<Kind> {
    words.iter().find_map(|word| match word.as_str() {
        "block" => Some(Kind::Block),
        "entity" => Some(Kind::Entity),
        "storage" => Some(Kind::Storage),
        _ => None,
    })
}

/// 这条 `/data` 的目标是不是命令存储（和 [`data`] 定目标种类的规则相同）。
///
/// Whether this `/data` targets a command storage (the rule [`data`] uses to pick the
/// target kind).
pub(crate) fn targets_storage(parsed: &ParsedCommand) -> bool {
    matches!(target_kind(&literal_words(parsed)), Some(Kind::Storage))
}

pub(super) fn literal_words(parsed: &ParsedCommand) -> Vec<String> {
    let graph = &commands().graph;
    parsed
        .nodes
        .iter()
        .filter_map(|&node| match &graph.node(node).kind {
            NodeKind::Literal(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// 官方三种 `ArgProvider` 的目标解析。
fn target(
    _global: &Global,
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
    kind: Kind,
    command_source: &source::Source,
) -> Result<Source, CommandFail> {
    let mut out = Source {
        kind,
        block: None,
        entity: None,
        storage: None,
    };
    match kind {
        Kind::Block => {
            let coords = parsed
                .get("target")
                .and_then(Value::as_block_pos)
                .ok_or_else(|| fail("command.failed"))?;
            out.block = Some(BlockPos::containing(source::position(
                coords,
                *command_source,
            )));
        }
        Kind::Storage => {
            out.storage = Some(
                parsed
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail("command.failed"))?
                    .to_owned(),
            );
        }
        Kind::Entity => {
            // `modify ... from entity` 等还有第二个实体参数；`target` 只属于主目标。
            let selector = parsed
                .get("target")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let found = select::one_target(region, id, source::level(region, id), selector)?;
            out.entity = Some(found);
        }
    }
    Ok(out)
}

fn get(
    global: &Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
) -> Result<(), CommandFail> {
    let whole = data_source::read_in(global, region, target).map_err(fail)?;
    let message = if let Some(path_text) = parsed.get("path").and_then(Value::as_str) {
        let path = NbtPath::parse(path_text).map_err(|_| fail("command.failed"))?;
        let found = path.get(&whole);
        let [only] = found.as_slice() else {
            return Err(if found.len() > 1 {
                fail("commands.data.get.multiple")
            } else {
                fail_with(
                    "arguments.nbtpath.nothing_found",
                    [path
                        .not_found_prefix(&whole)
                        .unwrap_or(path_text)
                        .to_owned()
                        .into()],
                )
            });
        };
        let scale = parsed.get("scale").and_then(Value::as_double);
        let number = match only {
            Tag::Byte(v) => Some(f64::from(*v)),
            Tag::Short(v) => Some(f64::from(*v)),
            Tag::Int(v) => Some(f64::from(*v)),
            Tag::Long(v) => Some(*v as f64),
            Tag::Float(v) => Some(f64::from(*v)),
            Tag::Double(v) => Some(*v),
            _ => None,
        };
        // 官方写了 `scale` 就走 `getNumeric`（哪怕是 1），返回 `floor(数值 * scale)`。
        // Vanilla takes `getNumeric` whenever `scale` is given (even 1) and returns
        // `floor(value * scale)`.
        if let Some(scale) = scale {
            let number = number.ok_or_else(|| {
                fail_with("commands.data.get.invalid", [path_text.to_owned().into()])
            })?;
            let value = mc_bamboo_core::mth::floor(number * scale);
            feedback::set_result(value);
            return numeric_feedback(region, id, target, path_text, scale, value);
        }
        feedback::set_result(tag_result(only, number));
        query_component(region, target, pretty_value(only))
    } else {
        feedback::set_result(1);
        query_component(region, target, pretty_value(&whole))
    };
    feedback::success(region, id, message, false);
    Ok(())
}

/// 官方 `DataCommands.getData(source, accessor, path)` 的返回值：数值取 `Mth.floor`，
/// 列表和数组取长度，复合标签取键数，字符串取 `String.length()`（UTF-16 码元数）。
///
/// The return value of official `DataCommands.getData(source, accessor, path)`: numbers
/// are `Mth.floor`ed, lists and arrays give their size, compounds their key count and
/// strings `String.length()` (UTF-16 code units).
fn tag_result(tag: &Tag, number: Option<f64>) -> i32 {
    let size = |len: usize| i32::try_from(len).unwrap_or(i32::MAX);
    match tag {
        Tag::List(items) => size(items.len()),
        Tag::ByteArray(items) => size(items.len()),
        Tag::IntArray(items) => size(items.len()),
        Tag::LongArray(items) => size(items.len()),
        Tag::Compound(entries) => size(entries.len()),
        Tag::String(text) => size(text.encode_utf16().count()),
        _ => number.map_or(0, mc_bamboo_core::mth::floor),
    }
}

fn numeric_feedback(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Source,
    path: &str,
    scale: f64,
    value: i32,
) -> Result<(), CommandFail> {
    let key = match target.kind {
        Kind::Block => "commands.data.block.get",
        Kind::Entity => "commands.data.entity.get",
        Kind::Storage => "commands.data.storage.get",
    };
    let message = match target.kind {
        Kind::Block => {
            let pos = target.block.unwrap_or(BlockPos::new(0, 0, 0));
            Component::translate(
                key,
                [
                    path.to_owned().into(),
                    pos.x.into(),
                    pos.y.into(),
                    pos.z.into(),
                    java_two_places(scale).into(),
                    value.into(),
                ],
            )
        }
        Kind::Storage => Component::translate(
            key,
            [
                path.to_owned().into(),
                Component::text(target.storage.clone().unwrap_or_default()).into(),
                java_two_places(scale).into(),
                value.into(),
            ],
        ),
        Kind::Entity => Component::translate(
            key,
            [
                path.to_owned().into(),
                entity_name(region, target).into(),
                java_two_places(scale).into(),
                value.into(),
            ],
        ),
    };
    feedback::success(region, id, message, false);
    Ok(())
}

/// 官方 `NbtUtils.toPrettyComponent`：`TextComponentTagVisitor("")`，带 `RichStyling` 颜色。
///
/// Official `NbtUtils.toPrettyComponent`: `TextComponentTagVisitor("")` with the
/// `RichStyling` colours.
fn pretty_value(tag: &Tag) -> TranslateArg {
    super::nbt_visitor::visit(tag, true).into()
}

/// 官方 `String.format(Locale.ROOT, "%.2f", scale)`：在最短十进制表示上按 `HALF_UP` 保留两位。
///
/// Official `String.format(Locale.ROOT, "%.2f", scale)`: `HALF_UP` to two places on the
/// shortest decimal representation.
fn java_two_places(scale: f64) -> String {
    if scale.is_nan() {
        return "NaN".to_owned();
    }
    if scale.is_infinite() {
        return if scale > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let shortest = format!("{}", scale.abs());
    let (whole, fraction) = shortest.split_once('.').unwrap_or((&shortest, ""));
    let mut digits: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes().chain(std::iter::repeat(b'0')).take(2))
        .map(|digit| digit - b'0')
        .collect();
    if fraction
        .as_bytes()
        .get(2)
        .is_some_and(|digit| *digit >= b'5')
    {
        let mut index = digits.len();
        loop {
            if index == 0 {
                digits.insert(0, 1);
                break;
            }
            index -= 1;
            if digits[index] == 9 {
                digits[index] = 0;
            } else {
                digits[index] += 1;
                break;
            }
        }
    }
    let split = digits.len() - 2;
    let text: String = digits
        .iter()
        .map(|digit| char::from(b'0' + digit))
        .collect();
    // Java 对负数（含 -0.0）总是带负号："-0.00"。
    // Java always keeps the sign of a negative value, -0.0 included: "-0.00".
    let sign = if scale.is_sign_negative() { "-" } else { "" };
    format!("{sign}{}.{}", &text[..split], &text[split..])
}

fn query_component(
    region: &impl crate::command::command_world::Dims,
    target: &Source,
    value: TranslateArg,
) -> Component {
    match target.kind {
        Kind::Block => {
            let pos = target.block.unwrap_or(BlockPos::new(0, 0, 0));
            Component::translate(
                "commands.data.block.query",
                [pos.x.into(), pos.y.into(), pos.z.into(), value],
            )
        }
        Kind::Entity => Component::translate(
            "commands.data.entity.query",
            [entity_name(region, target).into(), value],
        ),
        Kind::Storage => Component::translate(
            "commands.data.storage.query",
            [
                Component::text(target.storage.clone().unwrap_or_default()).into(),
                value,
            ],
        ),
    }
}

fn merge(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
) -> Result<(), CommandFail> {
    let old = data_source::read_in(global, region, target).map_err(fail)?;
    let patch = parsed
        .get("nbt")
        .and_then(Value::as_nbt)
        .ok_or_else(|| fail("command.failed"))?;
    let mut merged = old.clone();
    merged.merge_from(patch);
    if merged == old {
        return Err(fail("commands.data.merge.failed"));
    }
    data_source::write_in(global, region, target, &merged).map_err(fail)?;
    modified(region, id, target)
}

fn remove(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
) -> Result<(), CommandFail> {
    let mut root = data_source::read_in(global, region, target).map_err(fail)?;
    let text = parsed
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let path = NbtPath::parse(text).map_err(|_| fail("command.failed"))?;
    let count = path.remove(&mut root);
    if count == 0 {
        return Err(fail("commands.data.merge.failed"));
    }
    data_source::write_in(global, region, target, &root).map_err(fail)?;
    // 官方 `removeData` 返回删掉的条数。
    // Official `removeData` returns the number of removed tags.
    feedback::set_result(i32::try_from(count).unwrap_or(i32::MAX));
    modified(region, id, target)
}

fn modify(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
    words: &[String],
) -> Result<(), CommandFail> {
    let operation = modify_operation(words).ok_or_else(|| fail("command.failed"))?;
    let has = |name: &str| words.iter().any(|word| word == name);
    // 官方先求来源的标签列表（`value` 一个，`from` / `string` 按路径可能多个），再动目标。
    // Vanilla computes the source tag list first (one for `value`, possibly several for
    // `from` / `string` through the path), then touches the target.
    let values = if has("compute") {
        vec![compute(
            region,
            id,
            parsed,
            has("float"),
            &words_kind(words),
            false,
        )?]
    } else if has("from") || has("string") {
        let from = from_source(global, region, id, parsed, command_source(region, id))?;
        let whole = data_source::read_in(global, region, &from).map_err(fail)?;
        let tags = source_tags(parsed, whole)?;
        if has("string") {
            stringify(parsed, &tags)?
        } else {
            tags
        }
    } else {
        vec![
            parsed
                .get("value")
                .and_then(Value::as_nbt)
                .cloned()
                .ok_or_else(|| fail("command.failed"))?,
        ]
    };
    let mut root = data_source::read_in(global, region, target).map_err(fail)?;
    let text = parsed
        .get("targetPath")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let path = NbtPath::parse(text).map_err(|_| fail("command.failed"))?;
    let changed = modify_path(&mut root, &path, operation, &values)?;
    if changed == 0 {
        return Err(fail("commands.data.merge.failed"));
    }
    data_source::write_in(global, region, target, &root).map_err(fail)?;
    // 官方 `manipulateData` 返回改到的条数。
    // Official `manipulateData` returns the number of changed tags.
    feedback::set_result(changed);
    modified(region, id, target)
}

fn modify_operation(words: &[String]) -> Option<&'static str> {
    ["set", "merge", "append", "prepend", "insert"]
        .into_iter()
        .find(|name| words.iter().any(|word| word == name))
}

fn modify_path(
    root: &mut Tag,
    path: &NbtPath,
    operation: &str,
    values: &[Tag],
) -> Result<i32, CommandFail> {
    let merged = if operation == "merge" {
        Some(merge_sources(values)?)
    } else {
        None
    };
    let mut changed = 0;
    for leaf in path.get_mut(root) {
        changed += i32::from(apply(operation, leaf, values, merged.as_ref()));
    }
    Ok(changed)
}

/// 规划时已有全部输入的实体数据写入。
/// An entity data edit whose inputs are available to the planner.
pub(super) enum LiteralEntityEdit<'a> {
    Merge(&'a Tag),
    Remove(NbtPath),
    Modify(NbtPath, &'static str, &'a Tag),
}

impl<'a> LiteralEntityEdit<'a> {
    /// 从已解析的数据命令取字面量写入。 / Extract a literal edit from a parsed data command.
    pub(super) fn from_command(parsed: &'a ParsedCommand, words: &[String]) -> Option<Self> {
        if words.iter().any(|word| word == "modify") {
            let value = parsed.get("value")?.as_nbt()?;
            let path = NbtPath::parse(parsed.get("targetPath")?.as_str()?).ok()?;
            Some(Self::Modify(path, modify_operation(words)?, value))
        } else if words.iter().any(|word| word == "remove") {
            let path = NbtPath::parse(parsed.get("path")?.as_str()?).ok()?;
            Some(Self::Remove(path))
        } else {
            Some(Self::Merge(parsed.get("nbt")?.as_nbt()?))
        }
    }

    /// 判断写入是否可能改变这个种类的位置。 / Whether this edit may move the entity type.
    pub(super) fn may_move(&self, entity_type: i32) -> bool {
        use mc_bamboo_data::registries::entity_type as types;
        let position_key = |key: &str| match entity_type {
            types::PAINTING => matches!(key, "Pos" | "block_pos" | "facing" | "variant"),
            types::ITEM_FRAME | types::GLOW_ITEM_FRAME => {
                matches!(key, "Pos" | "block_pos" | "Facing")
            }
            _ => key == "Pos",
        };
        match self {
            Self::Merge(Tag::Compound(fields)) => fields.iter().any(|(key, _)| position_key(key)),
            Self::Merge(_) => true,
            Self::Remove(path) | Self::Modify(path, ..) => path.root_key().is_none_or(position_key),
        }
    }

    /// 在规划用的标签副本上应用写入。 / Apply the edit to the planner’s copy of the tag.
    pub(super) fn apply(&self, root: &mut Tag) -> bool {
        match self {
            Self::Merge(patch) => {
                let old = root.clone();
                root.merge_from(patch);
                *root != old
            }
            Self::Remove(path) => path.remove(root) > 0,
            Self::Modify(path, operation, value) => {
                modify_path(root, path, operation, std::slice::from_ref(*value))
                    .is_ok_and(|changed| changed > 0)
            }
        }
    }
}

/// `compute` 的上下文来源：`default`、`block <computePos>` 或 `entity <computeTarget>`。
///
/// The context source of `compute`: `default`, `block <computePos>` or
/// `entity <computeTarget>`.
enum ComputeContext {
    Default,
    Block,
    Entity,
}

fn words_kind(words: &[String]) -> ComputeContext {
    let after = words
        .iter()
        .skip_while(|word| *word != "compute")
        .nth(1)
        .map(String::as_str);
    match after {
        Some("block") => ComputeContext::Block,
        Some("entity") => ComputeContext::Entity,
        _ => ComputeContext::Default,
    }
}

/// `modify ... compute`：`LootContextSources` 建上下文（来源实体、来源位置；`block` 加方块状态
/// 和方块实体，`entity` 加 `TARGET_ENTITY`），世界的随机源，求一次整数 / 小数提供器，结果是
/// 一个 `IntTag` / `FloatTag`。
///
/// `modify ... compute`: `LootContextSources` builds the context (source entity and
/// position; `block` adds the block state and block entity, `entity` adds
/// `TARGET_ENTITY`), the level's random, one evaluation of the int / float provider, and
/// the result is one `IntTag` / `FloatTag`.
fn compute(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    float: bool,
    kind: &ComputeContext,
    standalone: bool,
) -> Result<Tag, CommandFail> {
    use crate::command::command_world::Dims;
    use crate::command::predicate_view::{CommandLevel, entity_view, tag_to_json};
    use mc_bamboo_loot::{LootContext, LootParams, Position};
    let command_source = source::of(region, id);
    let mut block = None;
    let mut target = None;
    match kind {
        ComputeContext::Block => {
            let coords = parsed
                .get("computePos")
                .and_then(Value::as_block_pos)
                .ok_or_else(|| fail("command.failed"))?;
            let pos = BlockPos::containing(source::position(coords, command_source));
            block = Some(crate::command::blocks::loaded_block(region, pos)?);
        }
        ComputeContext::Entity => {
            let selector = parsed
                .get("computeTarget")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            target = Some(select::one_target(
                region,
                id,
                source::level(region, id),
                selector,
            )?);
        }
        ComputeContext::Default => {}
    }
    let json = match parsed.get("provider") {
        Some(Value::String(name)) => serde_json::Value::String(name.clone()),
        Some(Value::Nbt(tag)) => tag_to_json(tag, None),
        _ => return Err(fail("command.failed")),
    };
    let here = region.here();
    let this_entity = command_source
        .entity
        .and_then(|entity| entity_view(region.holder(entity), entity, 0));
    let target_entity = target.and_then(|entity| entity_view(region.holder(entity), entity, 0));
    let level = CommandLevel::new(here);
    let origin = command_source.position;
    let mut params = LootParams::new(0.0).with_origin(Position::new(origin.x, origin.y, origin.z));
    params.level = Some(&level);
    params.this_entity = this_entity;
    params.target_entity = target_entity;
    if let Some(pos) = block {
        params.block_state = here.chunks.block(pos).map(mc_bamboo_blocks::BlockState);
        params.block_entity = crate::block_drops::collect_from_region(here, pos);
    }
    let random = here.random.source();
    let context = LootContext::new(&params, random);
    let failed = |_| fail("argument.resource_or_id.failed_to_parse");
    // 按名字的提供器和内联值里的引用都看世界当前那一代。
    // A provider by name and the references inside an inline value both resolve in the
    // world's current generation.
    let data = &here.global.data.loot;
    if float {
        let provider = data
            .scope(|| mc_bamboo_loot::parse_float_provider(&json, "provider"))
            .map_err(failed)?;
        let value = if standalone {
            provider
                .get_float_unsafe(&context)
                .map_err(|error| compute_error(parsed, error))?
        } else {
            provider.get(&context).map_err(|_| fail("command.failed"))?
        };
        Ok(Tag::Float(value))
    } else {
        let provider = data
            .scope(|| mc_bamboo_loot::parse_int_provider(&json, "provider"))
            .map_err(failed)?;
        let value = if standalone {
            provider
                .get_unsafe(&context)
                .map_err(|error| compute_error(parsed, error))?
        } else {
            provider.get(&context).map_err(|_| fail("command.failed"))?
        };
        Ok(Tag::Int(value))
    }
}

fn compute_error(parsed: &ParsedCommand, error: mc_bamboo_loot::NumberError) -> CommandFail {
    match error {
        mc_bamboo_loot::NumberError::Arithmetic(reason) => invalid_value(parsed, reason),
        mc_bamboo_loot::NumberError::Loot(_) => fail("command.failed"),
    }
}

fn invalid_value(parsed: &ParsedCommand, reason: String) -> CommandFail {
    if let Some(name) = parsed.get("provider").and_then(Value::as_str) {
        fail_with(
            "command.compute.result.named.invalid",
            [Component::text(name).into(), reason.into()],
        )
    } else {
        fail_with("command.compute.result.unnamed.invalid", [reason.into()])
    }
}

pub(super) fn compute_command(
    _global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let words = literal_words(parsed);
    let value = compute(
        region,
        id,
        parsed,
        words.iter().any(|word| word == "float"),
        &words_kind(&words),
        true,
    )?;
    let (result, rounded) = match value {
        Tag::Int(n) => (n, None),
        Tag::Float(n) if n.is_finite() => {
            let scale = parsed.get("scale").and_then(Value::as_float).unwrap_or(1.0);
            let result = mc_bamboo_core::mth::floor_f32(n * scale);
            (result, (result as f32 != n).then_some(n))
        }
        Tag::Float(n) => {
            return Err(invalid_value(
                parsed,
                mc_bamboo_nbt::snbt::java_float_to_string(n),
            ));
        }
        _ => return Err(fail("command.failed")),
    };
    let mut args = Vec::<TranslateArg>::new();
    let naming = if let Some(name) = parsed.get("provider").and_then(Value::as_str) {
        args.push(Component::text(name).into());
        "named"
    } else {
        "unnamed"
    };
    let precision = if let Some(n) = rounded {
        args.push(n.into());
        "rounded"
    } else {
        "exact"
    };
    args.push(result.into());
    feedback::success(
        region,
        id,
        Component::translate_typed(format!("command.compute.result.{naming}.{precision}"), args),
        false,
    );
    feedback::set_result(result);
    Ok(())
}

/// `from` / `string` 的来源标签：有 `sourcePath` 时是路径找到的全部标签（一个都没有报
/// `arguments.nbtpath.nothing_found`），没有时是整个复合标签（`getSingletonSource`）。
///
/// The source tags of `from` / `string`: every tag `sourcePath` finds (none fails with
/// `arguments.nbtpath.nothing_found`), or the whole compound without a path
/// (`getSingletonSource`).
fn source_tags(parsed: &ParsedCommand, whole: Tag) -> Result<Vec<Tag>, CommandFail> {
    let Some(text) = parsed.get("sourcePath").and_then(Value::as_str) else {
        return Ok(vec![whole]);
    };
    let path = NbtPath::parse(text).map_err(|_| fail("command.failed"))?;
    let found: Vec<Tag> = path.get(&whole).into_iter().cloned().collect();
    if found.is_empty() {
        return Err(fail_with(
            "arguments.nbtpath.nothing_found",
            [path
                .not_found_prefix(&whole)
                .unwrap_or(text)
                .to_owned()
                .into()],
        ));
    }
    Ok(found)
}

/// `DataCommands.stringifyTagList`：每个来源标签取文本（字符串原样，数值按 SNBT，别的报
/// `commands.data.modify.expected_value`），再按 `start` / `end` 截取，变成字符串标签。
///
/// `DataCommands.stringifyTagList`: each source tag as text (strings as they are, numbers as
/// SNBT, anything else fails with `commands.data.modify.expected_value`), cut by `start` /
/// `end`, as string tags.
fn stringify(parsed: &ParsedCommand, tags: &[Tag]) -> Result<Vec<Tag>, CommandFail> {
    let start = parsed.get("start").and_then(Value::as_integer);
    let end = parsed.get("end").and_then(Value::as_integer);
    tags.iter()
        .map(|tag| {
            let text = match tag {
                Tag::String(text) => text.clone(),
                Tag::Byte(_)
                | Tag::Short(_)
                | Tag::Int(_)
                | Tag::Long(_)
                | Tag::Float(_)
                | Tag::Double(_) => tag.to_snbt(),
                other => {
                    return Err(fail_with(
                        "commands.data.modify.expected_value",
                        [Component::text(other.to_snbt()).into()],
                    ));
                }
            };
            Ok(Tag::String(match start {
                Some(start) => substring(&text, start, end)?,
                None => text,
            }))
        })
        .collect()
}

/// `DataCommands.substring`：按 Java 的 UTF-16 下标，负数从末尾数（`getOffset`）；
/// 越界或起点在终点之后报 `commands.data.modify.invalid_substring`（换算后的两个下标）。
///
/// `DataCommands.substring`: Java UTF-16 indices, negative ones counted from the end
/// (`getOffset`); out of range or start after end fails with
/// `commands.data.modify.invalid_substring` (the two resolved indices).
fn substring(text: &str, start: i32, end: Option<i32>) -> Result<String, CommandFail> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let length = i32::try_from(units.len()).unwrap_or(i32::MAX);
    let offset = |index: i32| {
        if index >= 0 {
            index
        } else {
            length.wrapping_add(index)
        }
    };
    let from = offset(start);
    let to = end.map_or(length, offset);
    if from < 0 || to > length || from > to {
        return Err(fail_with(
            "commands.data.modify.invalid_substring",
            [TranslateArg::from(from), TranslateArg::from(to)],
        ));
    }
    Ok(String::from_utf16_lossy(&units[from as usize..to as usize]))
}

/// `merge` 的来源：全部复合标签合成一个（`CompoundTag.merge`），有不是复合标签的报
/// `commands.data.modify.expected_object`。
///
/// The `merge` source: every compound merged into one (`CompoundTag.merge`); a
/// non-compound fails with `commands.data.modify.expected_object`.
fn merge_sources(values: &[Tag]) -> Result<Tag, CommandFail> {
    let mut combined = Tag::Compound(Vec::new());
    for value in values {
        if !matches!(value, Tag::Compound(_)) {
            return Err(fail_with(
                "commands.data.modify.expected_object",
                [Component::text(value.to_snbt()).into()],
            ));
        }
        combined.merge_from(value);
    }
    Ok(combined)
}

fn apply(operation: &str, leaf: &mut Tag, values: &[Tag], merged: Option<&Tag>) -> bool {
    match operation {
        "set" => {
            // `Iterables.getLast`。
            let Some(value) = values.last() else {
                return false;
            };
            *leaf = value.clone();
            true
        }
        "merge" => {
            let (Tag::Compound(_), Some(value)) = (&*leaf, merged) else {
                return false;
            };
            let before = leaf.clone();
            leaf.merge_from(value);
            *leaf != before
        }
        "append" | "prepend" | "insert" => {
            let Tag::List(items) = leaf else {
                return false;
            };
            let values = match values {
                [Tag::List(values)] => values.clone(),
                values => values.to_vec(),
            };
            if values.is_empty() {
                return false;
            }
            if operation == "append" {
                items.extend(values);
            } else {
                items.splice(0..0, values);
            }
            true
        }
        _ => false,
    }
}

fn from_source(
    _global: &Global,
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
    command_source: source::Source,
) -> Result<Source, CommandFail> {
    // `from` 的第二个目标可能是 block / entity / storage；名字和目标主分支同名时
    // 按参数里出现的 `source` 类型判断。
    let kind = if parsed
        .get("source")
        .is_some_and(|value| Value::as_block_pos(value).is_some())
    {
        Kind::Block
    } else if parsed
        .get("source")
        .is_some_and(|value| Value::as_entity(value).is_some())
    {
        Kind::Entity
    } else {
        Kind::Storage
    };
    let mut out = Source {
        kind,
        block: None,
        entity: None,
        storage: None,
    };
    let value = parsed.get("source").ok_or_else(|| fail("command.failed"))?;
    match kind {
        Kind::Block => {
            let coords = Value::as_block_pos(value).ok_or_else(|| fail("command.failed"))?;
            out.block = Some(BlockPos::containing(source::position(
                coords,
                command_source,
            )));
        }
        Kind::Entity => {
            let selector = Value::as_entity(value).ok_or_else(|| fail("command.failed"))?;
            out.entity = Some(select::one_target(
                region,
                id,
                source::level(region, id),
                selector,
            )?);
        }
        Kind::Storage => {
            out.storage = Some(
                Value::as_str(value)
                    .ok_or_else(|| fail("command.failed"))?
                    .to_owned(),
            );
        }
    }
    Ok(out)
}

fn command_source(
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
) -> source::Source {
    source::of(region, id)
}

fn modified(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Source,
) -> Result<(), CommandFail> {
    let key = match target.kind {
        Kind::Block => "commands.data.block.modified",
        Kind::Entity => "commands.data.entity.modified",
        Kind::Storage => "commands.data.storage.modified",
    };
    let message = match target.kind {
        Kind::Block => {
            let pos = target.block.unwrap_or(BlockPos::new(0, 0, 0));
            Component::translate(key, [pos.x.into(), pos.y.into(), pos.z.into()])
        }
        Kind::Storage => Component::translate(
            key,
            [Component::text(target.storage.clone().unwrap_or_default()).into()],
        ),
        Kind::Entity => Component::translate(key, [entity_name(region, target).into()]),
    };
    feedback::success(region, id, message, true);
    Ok(())
}

fn entity_name(region: &impl crate::command::command_world::Dims, target: &Source) -> Component {
    target
        .entity
        .and_then(|entity| source::display_name(region, entity))
        .unwrap_or_else(|| Component::text(""))
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_nbt::Tag;

    use crate::{
        command::{data_source, on_command, tests::world_with},
        global::Global,
        inbound::PlayerId,
        region::Region,
    };

    fn world() -> (Global, Region, PlayerId) {
        world_with("Kitten", 2)
    }

    fn storage_tag(global: &Global, id: &str) -> Tag {
        global.command_storage.get(id)
    }

    #[test]
    fn scale_is_printed_like_java_two_places() {
        for (scale, text) in [
            (1.0, "1.00"),
            (10.0, "10.00"),
            (0.125, "0.13"),
            (0.005, "0.01"),
            (2.675, "2.68"),
            (99.995, "100.00"),
            (-0.001, "-0.00"),
            (1e-7, "0.00"),
        ] {
            assert_eq!(super::java_two_places(scale), text, "{scale}");
        }
    }

    #[test]
    fn storage_merge_get_and_remove() {
        let (mut global, mut region, id) = world();
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge storage minecraft:test {Value:7}",
            None,
        );
        assert_eq!(
            storage_tag(&global, "minecraft:test"),
            Tag::Compound(vec![("Value".to_owned(), Tag::Int(7))])
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge storage minecraft:test {Other:1b}",
            None,
        );
        assert!(
            storage_tag(&global, "minecraft:test")
                .to_pretty_snbt()
                .contains("Other")
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data remove storage minecraft:test Value",
            None,
        );
        assert!(
            !storage_tag(&global, "minecraft:test")
                .to_pretty_snbt()
                .contains("Value")
        );
    }

    #[test]
    fn slime_resize_underwater_uses_live_state() {
        use mc_bamboo_blocks::entity::{
            JavaRandom,
            mob::{MobEvent, MobType},
        };
        for (water, seed, expected) in [(true, 0, true), (true, 1, false), (false, 0, false)] {
            let (mut global, mut region, id) = world();
            let at = Vec3::new(2.5, -60.0, 2.5);
            let uid = region
                .entities
                .spawn(Entity::by_mob_type(MobType::Slime, at));
            region.entities.with_mut_dyn(uid, &mut |e| {
                e.random = JavaRandom::new(seed);
                e.first_tick = false;
                e.in_water = water;
            });
            #[cfg(feature = "oracle-samples")]
            {
                region.game_event_listeners.observed = Some(Vec::new());
            }
            on_command(
                &mut global,
                &mut region,
                id,
                "data merge entity @e[type=slime,limit=1] {Size:3}",
                None,
            );
            let entity = region.entities.get(uid).unwrap();
            assert_eq!(entity.in_water, water);
            let mob = entity.kind.mob().unwrap();
            assert_eq!(mob.cube.size, 4);
            assert_eq!(
                mob.events.iter().any(
                    |event| matches!(event, MobEvent::Sound{sound,..} if sound.ends_with("splash"))
                ),
                expected
            );
            #[cfg(feature = "oracle-samples")]
            {
                use mc_bamboo_blocks::game_event::GameEvent;
                let events = region.game_event_listeners.observed.as_ref().unwrap();
                assert_eq!(
                    events
                        .iter()
                        .filter(|(event, pos, ctx)| *event == GameEvent::Splash
                            && *pos == at
                            && ctx.source_entity == Some(uid))
                        .count(),
                    usize::from(expected)
                );
            }
        }
    }

    #[test]
    fn entity_merge_uses_the_archive_codec() {
        let (mut global, mut region, id) = world();
        let uid = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge entity @e[type=cow,limit=1] {Health:3.0f}",
            None,
        );
        let cow = region.entities.get(uid).expect("牛还在");
        assert_eq!(cow.kind.mob().expect("牛").health, 3.0);
    }

    #[test]
    fn entity_merge_rebuilds_cached_attributes_after_an_effect() {
        use mc_bamboo_blocks::entity::KindPublic;
        use mc_bamboo_data::registries::attribute;

        let (mut global, mut region, id) = world();
        let uid = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        for command in [
            "effect give @e[type=cow,limit=1] minecraft:slowness 5",
            "data merge entity @e[type=cow,limit=1] {Health:3.0f}",
            "data modify entity @e[type=cow,limit=1] active_effects[0].amplifier set value 1b",
        ] {
            on_command(&mut global, &mut region, id, command, None);
        }
        let entity = region.entities.get(uid).unwrap();
        let mob = entity.kind.mob().unwrap();
        let KindPublic::Mob(snapshot) = &region.entities.public_at(uid).unwrap().kind else {
            panic!("cow");
        };
        assert_eq!(snapshot.health, 3.0);
        assert_eq!(
            mob.attributes
                .get(attribute::MOVEMENT_SPEED)
                .unwrap()
                .modifiers
                .len(),
            1
        );
        assert_eq!(mob.effects.entries()[0].amplifier, 1);
        assert_eq!(snapshot.status_effects.entries(), mob.effects.entries());
        assert_eq!(snapshot.attributes.entries, mob.attributes.entries);
    }

    /// 官方 `EntityDataAccessor.setData` 只 `load` 再换回 UUID：骑乘关系两头都不动，
    /// 合并进去的 `id` 和 `UUID` 不生效。
    #[test]
    fn entity_merge_keeps_riding_type_and_uuid() {
        use mc_bamboo_blocks::entity::mob::MobType;

        let (mut global, mut region, id) = world();
        let at = Vec3::new(2.5, -60.0, 2.5);
        let cow = region.entities.spawn(Entity::cow(at));
        let rider = region.entities.spawn(Entity::by_mob_type(MobType::Pig, at));
        region.entities.with_mut_dyn(rider, &mut |entity| {
            entity.vehicle = Some(cow);
            entity.boarding_cooldown = 7;
        });
        region.entities.with_mut_dyn(cow, &mut |entity| {
            entity.passengers.push(rider);
        });
        let uuid_before = mc_bamboo_blocks::archive::entity::entity_uuid_of(
            region
                .entities
                .row_at(region.entities.row_of(rider).unwrap())
                .unwrap(),
        );
        for command in [
            "data merge entity @e[type=pig,limit=1] {CustomName:\"Rider\",id:\"minecraft:cow\",UUID:[I;1,2,3,4]}",
            "data merge entity @e[type=cow,limit=1] {CustomName:\"Mount\"}",
        ] {
            on_command(&mut global, &mut region, id, command, None);
        }
        let pig = region.entities.get(rider).expect("猪还在");
        assert_eq!(pig.vehicle, Some(cow), "乘客的载具留着");
        assert_eq!(pig.boarding_cooldown, 7, "上下车冷却不是存档字段");
        assert_eq!(
            pig.kind.mob().expect("还是生物").mob_type,
            MobType::Pig,
            "合并的 id 不改种类"
        );
        assert_eq!(
            mc_bamboo_blocks::archive::entity::entity_uuid_of(
                region
                    .entities
                    .row_at(region.entities.row_of(rider).unwrap())
                    .unwrap(),
            ),
            uuid_before,
            "合并的 UUID 被换回去"
        );
        let mount = region.entities.get(cow).expect("牛还在");
        assert_eq!(mount.passengers.to_vec(), vec![rider]);
        assert!(
            mount.kind.mob().unwrap().custom_name.is_some(),
            "合并本身生效"
        );
    }

    #[test]
    fn data_get_entity_on_a_vehicle_includes_nested_passengers() {
        let (global, mut region, _id) = world();
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        let rider = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        region.entities.with_mut_dyn(rider, &mut |entity| {
            entity.vehicle = Some(cow);
        });
        region.entities.with_mut_dyn(cow, &mut |entity| {
            entity.passengers.push(rider);
        });
        let source = data_source::Source {
            kind: data_source::Kind::Entity,
            block: None,
            entity: Some(crate::command::select::Target::World(cow)),
            storage: None,
        };
        let tag = data_source::read(&global, &region, &source).expect("vehicle NBT");
        let text = tag.to_pretty_snbt();
        assert!(text.contains("Passengers"), "{text}");
        assert!(
            text.contains("\"minecraft:cow\""),
            "passenger id must be nested: {text}"
        );
    }

    #[test]
    fn entity_merge_on_a_player_reports_the_official_error() {
        let (mut global, mut region, id) = world();
        let before = region.players[&id].inventory.slots.clone();
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge entity @s {Health:1.0f}",
            None,
        );
        assert_eq!(region.players[&id].inventory.slots, before);
    }

    #[test]
    fn block_data_uses_the_game_container_table() {
        let (mut global, mut region, id) = world();
        let pos = mc_bamboo_core::BlockPos::new(4, -60, 6);
        data_source::put_test_chest(&mut region, pos);
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify block 4 -60 6 Items set value [{Slot:0b,id:\"minecraft:stone\",count:2}]",
            None,
        );
        let entry = region.containers.get(&pos).expect("箱子还在");
        assert_eq!(entry.slots[0].item, mc_bamboo_data::items::STONE);
        assert_eq!(entry.slots[0].count, 2);
    }

    #[test]
    fn modify_set_value_and_from_are_supported() {
        let (mut global, mut region, id) = world();
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify storage minecraft:a Target set value 5",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify storage minecraft:b Copy set from storage minecraft:a Target",
            None,
        );
        assert!(
            storage_tag(&global, "minecraft:b")
                .to_pretty_snbt()
                .contains("5")
        );
    }

    /// `string` 来源：截取按 Java 下标，负数从末尾数；数值按 SNBT 变文本；复合标签和越界
    /// 截取报错，目标不变。
    ///
    /// The `string` source: Java indices, negative ones from the end; numbers become SNBT
    /// text; a compound or an out-of-range cut fails and leaves the target unchanged.
    #[test]
    fn string_source_cuts_text_like_vanilla() {
        let (mut global, mut region, id) = world();
        let run = |global: &mut Global, region: &mut Region, text: &str| {
            on_command(global, region, id, text, None);
        };
        run(
            &mut global,
            &mut region,
            "data merge storage minecraft:a {Text:\"hello\",n:3b,l:[\"ab\",\"cd\"]}",
        );
        run(
            &mut global,
            &mut region,
            "data modify storage minecraft:a Cut set string storage minecraft:a Text 0 2",
        );
        run(
            &mut global,
            &mut region,
            "data modify storage minecraft:a Tail set string storage minecraft:a Text -3",
        );
        run(
            &mut global,
            &mut region,
            "data modify storage minecraft:a Num set string storage minecraft:a n",
        );
        run(
            &mut global,
            &mut region,
            "data modify storage minecraft:a Many set value []",
        );
        run(
            &mut global,
            &mut region,
            "data modify storage minecraft:a Many append string storage minecraft:a l[] 1",
        );
        let tag = storage_tag(&global, "minecraft:a");
        let field = |name: &str| match &tag {
            Tag::Compound(entries) => entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone()),
            _ => None,
        };
        assert_eq!(field("Cut"), Some(Tag::String("he".to_owned())));
        assert_eq!(field("Tail"), Some(Tag::String("llo".to_owned())));
        assert_eq!(field("Num"), Some(Tag::String("3b".to_owned())));
        assert_eq!(
            field("Many"),
            Some(Tag::List(vec![
                Tag::String("b".to_owned()),
                Tag::String("d".to_owned())
            ]))
        );
        let before = storage_tag(&global, "minecraft:a");
        for bad in [
            "data modify storage minecraft:a Cut set string storage minecraft:a Text 4 2",
            "data modify storage minecraft:a Cut set string storage minecraft:a Text 0 9",
            "data modify storage minecraft:a Cut set string storage minecraft:a",
            "data modify storage minecraft:a Cut set string storage minecraft:a Missing",
        ] {
            run(&mut global, &mut region, bad);
            assert_eq!(storage_tag(&global, "minecraft:a"), before, "{bad}");
        }
    }

    /// `compute`：命名提供器和内联提供器求值写成 `IntTag` / `FloatTag`；`block` 来源读方块
    /// （`fast_cooking` 谓词看方块是不是高炉 / 烟熏炉）。
    ///
    /// `compute`: named and inline providers become an `IntTag` / `FloatTag`; the `block`
    /// source reads the block (the `fast_cooking` predicate checks for a blast furnace or
    /// smoker).
    #[test]
    fn compute_evaluates_context_providers() {
        let (mut global, mut region, id) = world();
        let y = mc_bamboo_world::flat::surface_y() + 1;
        for text in [
            "data modify storage minecraft:c a set compute default integer minecraft:brewing/uses_default".to_owned(),
            "data modify storage minecraft:c b set compute default float minecraft:cooking/fast_speed_multiplier".to_owned(),
            "data modify storage minecraft:c c set compute default integer {type:\"constant\",value:7}".to_owned(),
            format!("setblock 2 {y} 2 smoker"),
            format!("data modify storage minecraft:c d set compute block 2 {y} 2 integer minecraft:cooking/time_coal"),
            format!("data modify storage minecraft:c e set compute block 3 {y} 3 integer minecraft:cooking/time_coal"),
        ] {
            on_command(&mut global, &mut region, id, &text, None);
        }
        let tag = storage_tag(&global, "minecraft:c");
        let field = |name: &str| match &tag {
            Tag::Compound(entries) => entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone()),
            _ => None,
        };
        assert_eq!(field("a"), Some(Tag::Int(20)));
        assert_eq!(field("b"), Some(Tag::Float(2.0)));
        assert_eq!(field("c"), Some(Tag::Int(7)));
        assert_eq!(field("d"), Some(Tag::Int(800)));
        assert_eq!(field("e"), Some(Tag::Int(1600)));
        // 注册表里没有的名字在解析期报错。
        // A name missing from the registry fails at parse time.
        let parsed = crate::command::commands().graph.parse(
            "data modify storage minecraft:c f set compute default integer minecraft:nope",
            2,
        );
        assert!(parsed.is_err());
    }

    /// `Entity.saveWithoutId` 的 `Passengers` 从唯一一份名单递归写生物乘客；
    /// 玩家不在实体表里，不能变成一条没有实体的嵌套标签。
    #[test]
    fn data_get_entity_keeps_mob_passengers_but_skips_player_ids() {
        use mc_bamboo_blocks::entity::{Entity, FIRST_ENTITY_ID};

        let (global, mut region, _id) = world();
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        let rider = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        region.entities.with_mut_dyn(rider, &mut |entity| {
            entity.vehicle = Some(cow);
        });
        region.entities.with_mut_dyn(cow, &mut |entity| {
            entity.passengers.push(7); // 玩家 ID
            entity.passengers.push(rider);
        });
        const { assert!(7 < FIRST_ENTITY_ID) };
        let source = data_source::Source {
            kind: data_source::Kind::Entity,
            block: None,
            entity: Some(crate::command::select::Target::World(cow)),
            storage: None,
        };
        let tag = data_source::read(&global, &region, &source).expect("vehicle NBT");
        let text = tag.to_pretty_snbt();
        assert!(text.contains("Passengers"), "{text}");
        assert!(text.contains("\"minecraft:cow\""), "{text}");
        // 玩家 ID 既不在实体表里也没有存档行，官方 `saveAsPassenger` 不会写出它：
        // `Passengers` 列表里只剩那一条生物乘客。
        let count = match &tag {
            Tag::Compound(entries) => entries
                .iter()
                .rev()
                .find(|(key, _)| key == "Passengers")
                .and_then(|(_, value)| match value {
                    Tag::List(items) => Some(items.len()),
                    _ => None,
                })
                .unwrap_or(0),
            _ => 0,
        };
        assert_eq!(count, 1, "exactly one nested mob passenger: {text}");
    }
}

#[cfg(test)]
mod block_entity_tests {
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::item::ItemStack;

    use crate::{
        command::{data_source, on_command, tests::world_with},
        global::Global,
        inbound::PlayerId,
        region::Region,
    };

    fn world() -> (Global, Region, PlayerId) {
        world_with("Kitten", 2)
    }

    fn pos() -> BlockPos {
        BlockPos::new(4, -60, 6)
    }

    #[test]
    fn chest_barrel_hopper_dispenser_dropper_items_are_writable() {
        for (name, state) in [
            ("chest", blocks::CHEST),
            ("barrel", blocks::BARREL),
            ("hopper", blocks::HOPPER),
            ("dispenser", blocks::DISPENSER),
            ("dropper", blocks::DROPPER),
        ] {
            let (mut global, mut region, id) = world();
            let at = pos();
            region.chunks.set_block(at, state);
            region.containers.insert(
                at,
                crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest),
            );
            on_command(
                &mut global,
                &mut region,
                id,
                "data modify block 4 -60 6 Items set value [{Slot:0b,id:\"minecraft:stone\",count:2}]",
                None,
            );
            assert_eq!(
                region.containers[&at].slots[0].item,
                mc_bamboo_data::items::STONE,
                "{name} 的 Items 没写进去"
            );
        }
    }

    #[test]
    fn sign_text_is_writable() {
        let (mut global, mut region, id) = world();
        let at = pos();
        region.chunks.set_block(at, blocks::OAK_SIGN);
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge block 4 -60 6 {front_text:{messages:[\"hello\",\"\",\"\",\"\"],color:\"black\",has_glowing_text:0b},is_waxed:1b}",
            None,
        );
        let sign = region.chunks.sign(at).expect("告示牌文字存在");
        assert_eq!(
            sign.front.messages[0],
            mc_bamboo_nbt::Tag::String("hello".to_owned())
        );
        assert!(sign.waxed);
    }

    #[test]
    fn lectern_book_is_writable() {
        let (mut global, mut region, id) = world();
        let at = pos();
        region.chunks.set_block(at, blocks::LECTERN);
        region.lecterns.books.insert(
            at,
            crate::lectern::Book::from_archive(ItemStack::empty(), 0, Direction::North),
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge block 4 -60 6 {Book:{id:\"minecraft:writable_book\",count:1,components:{writable_book_content:{pages:[\"hello\"]}}},Page:0}",
            None,
        );
        assert_eq!(
            region.lecterns.books[&at].archive().0.item,
            mc_bamboo_data::items::WRITABLE_BOOK
        );
    }

    #[test]
    fn furnace_class_fields_use_the_archive_factory() {
        for state in [blocks::FURNACE, blocks::BLAST_FURNACE, blocks::SMOKER] {
            let (mut global, mut region, id) = world();
            let at = pos();
            region.chunks.set_block(at, state);
            on_command(
                &mut global,
                &mut region,
                id,
                "data merge block 4 -60 6 {cooking_time_spent:3,cooking_total_time:10,lit_time_remaining:4,lit_total_time:8,speed_multiplier:1.0f,RecipesUsed:{},Items:[]}",
                None,
            );
            assert!(
                region.block_entities.find_dyn(at).is_some(),
                "熔炉类走存档工厂回写"
            );
            let rebuilt = data_source::block_entity_tag(&region, at).expect("furnace data");
            assert!(
                rebuilt.to_pretty_snbt().contains("cooking_time_spent"),
                "活方块实体的 saveAdditional 键应该能读出来"
            );
        }
    }
}

#[cfg(test)]
mod block_codec_tests;
