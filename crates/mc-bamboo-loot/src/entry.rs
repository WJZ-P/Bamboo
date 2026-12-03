//! 战利品池的条目，对应官方的 `LootPoolEntryContainer` 体系。
//!
//! 官方用「展开」收集可选条目：条件成立时把叶子条目交给调用方，组合条目按
//! `alternatives` / `sequence` / `group` 的短路规则继续展开。条目的 `modifier`
//! 在产出时包在输出消费者外面，所以这里把沿路的 modifier 记在候选上，等选中
//! 真正产出物品时按从内到外的顺序应用，随机数的取数时机和官方一致。

use serde_json::{Map, Value};

use crate::condition::LootCondition;
use crate::context::LootContext;
use crate::function::{LootFunction, parse_modifier};
use crate::json::{object, opt_bool, opt_i32, required, string, type_name};
use crate::names::{self, Registry};
use crate::stack::LootStack;
use crate::table::LootTable;
use crate::{LootError, Result};

/// 嵌套表的递归上限。环由表指针组成的访问栈拦住，和官方
/// `pushVisitedElement` 一样直接跳过；这个深度只挡住坏掉的数据包。
///
/// Recursion cap for nested tables. Cycles are skipped by the visited-table
/// stack, matching `pushVisitedElement`. This depth only stops corrupt data.
pub(crate) const MAX_DEPTH: u32 = 32;

/// 一个战利品条目，对应官方的一个 `LootPoolEntryContainer` 子类。
#[derive(Debug)]
pub struct LootEntry {
    /// 只对叶子条目有意义，组合条目的权重由子条目决定。
    weight: i32,
    quality: i32,
    condition: Option<LootCondition>,
    modifier: Option<LootFunction>,
    body: EntryBody,
}

#[derive(Debug)]
enum EntryBody {
    Empty,
    Item(i32),
    Dynamic(String),
    Tag {
        items: Vec<i32>,
        expand: bool,
    },
    Nested {
        tables: Vec<TableValue>,
        expand: bool,
    },
    Alternatives(Vec<LootEntry>),
    Sequence(Vec<LootEntry>),
    Group(Vec<LootEntry>),
    /// `slots`：条目里 `slot_source` 的 JSON 文本，交给世界侧解析。
    ///
    /// `slots`: the JSON text of the entry's `slot_source`, resolved by the level view.
    Slots(String),
}

/// `loot_table` 条目引用的表：注册表里的名字，或者内联在 JSON 里的表。
#[derive(Debug)]
pub(crate) enum TableValue {
    Named(String),
    Tagged(String),
    Inline(Box<LootTable>),
}

/// 物品一产出就交给它，对应官方包在 `Consumer<ItemStack>` 上的 modifier。
///
/// Accepts an item as soon as it is produced. Official modifiers wrap this consumer,
/// so later rolls see the random numbers those modifiers already drew.
pub(crate) trait ItemSink {
    fn accept(&mut self, stack: LootStack) -> Result<()>;
}

impl<F> ItemSink for F
where
    F: FnMut(LootStack) -> Result<()>,
{
    fn accept(&mut self, stack: LootStack) -> Result<()> {
        self(stack)
    }
}

/// 展开出来的一个候选条目。`modifiers` 是从内到外的应用顺序。
pub(crate) struct Candidate<'a> {
    pub(crate) weight: i32,
    pub(crate) body: CandidateBody<'a>,
    pub(crate) modifiers: Vec<&'a LootFunction>,
}

pub(crate) enum CandidateBody<'a> {
    Empty,
    Item(i32),
    Dynamic(&'a str),
    /// 没有展开的标签：选中后一次产出标签里的所有物品。
    Items(&'a [i32]),
    /// 没有展开的嵌套表：选中后依次求值这些表。
    Tables(&'a [TableValue]),
    TaggedTable(std::sync::Arc<LootTable>),
    /// `slots`：`slot_source` 的 JSON 文本。
    ///
    /// `slots`: the JSON text of `slot_source`.
    Slots(&'a str),
}

impl LootEntry {
    /// 解析一个条目。条目必须是带 `type` 的对象。
    pub(crate) fn parse(value: &Value, has_table: &dyn Fn(&str) -> bool) -> Result<Self> {
        let map = object(value, "loot entry")?;
        let kind = type_name(map, "loot entry")?;
        let condition = match crate::json::field(map, "condition") {
            Some(value) => Some(LootCondition::parse(value)?),
            None => None,
        };
        let modifier = parse_modifier(crate::json::field(map, "modifier"), has_table)?;
        // 组合条目没有 weight / quality 字段，官方 codec 也不读。
        let (weight, quality) = if is_composite(kind) {
            (1, 0)
        } else {
            (
                opt_i32(map, "weight", kind, 1)?,
                opt_i32(map, "quality", kind, 0)?,
            )
        };
        let body = parse_body(map, kind, has_table)?;
        Ok(Self {
            weight,
            quality,
            condition,
            modifier,
            body,
        })
    }

    /// `LootPoolEntryContainer.expand`。
    pub(crate) fn expand<'a>(
        &'a self,
        context: &LootContext<'_, '_, '_>,
        depth: u32,
        modifiers: &mut Vec<&'a LootFunction>,
        output: &mut Vec<Candidate<'a>>,
    ) -> Result<bool> {
        if let Some(condition) = &self.condition
            && !condition.test(context)?
        {
            return Ok(false);
        }
        if let Some(modifier) = &self.modifier {
            modifiers.push(modifier);
        }
        let expanded = self.expand_raw(context, depth, modifiers, output)?;
        if self.modifier.is_some() {
            modifiers.pop();
        }
        Ok(expanded)
    }

    fn expand_raw<'a>(
        &'a self,
        context: &LootContext<'_, '_, '_>,
        depth: u32,
        modifiers: &mut Vec<&'a LootFunction>,
        output: &mut Vec<Candidate<'a>>,
    ) -> Result<bool> {
        match &self.body {
            EntryBody::Alternatives(children) => {
                expand_alternatives(children, context, depth, modifiers, output)
            }
            EntryBody::Sequence(children) => {
                expand_sequence(children, context, depth, modifiers, output)
            }
            EntryBody::Group(children) => expand_group(children, context, depth, modifiers, output),
            _ => {
                self.expand_leaf(context, modifiers, output)?;
                Ok(true)
            }
        }
    }

    fn expand_leaf<'a>(
        &'a self,
        context: &LootContext<'_, '_, '_>,
        modifiers: &mut Vec<&'a LootFunction>,
        output: &mut Vec<Candidate<'a>>,
    ) -> Result<()> {
        let weight = self.get_weight(context.luck());
        let outer: Vec<&'a LootFunction> = modifiers.iter().rev().copied().collect();
        match &self.body {
            EntryBody::Empty => output.push(Candidate {
                weight,
                body: CandidateBody::Empty,
                modifiers: outer,
            }),
            EntryBody::Item(item) => output.push(Candidate {
                weight,
                body: CandidateBody::Item(*item),
                modifiers: outer,
            }),
            EntryBody::Dynamic(name) => output.push(Candidate {
                weight,
                body: CandidateBody::Dynamic(name),
                modifiers: outer,
            }),
            EntryBody::Tag { items, expand } => {
                if *expand {
                    for item in items {
                        output.push(Candidate {
                            weight,
                            body: CandidateBody::Item(*item),
                            modifiers: outer.clone(),
                        });
                    }
                } else {
                    output.push(Candidate {
                        weight,
                        body: CandidateBody::Items(items),
                        modifiers: outer,
                    });
                }
            }
            EntryBody::Nested { tables, expand } => {
                if *expand {
                    for table in tables {
                        if let TableValue::Tagged(name) = table {
                            for name in tag_members(context, name)? {
                                output.push(Candidate {
                                    weight,
                                    body: CandidateBody::TaggedTable(context.loot_table(&name)?),
                                    modifiers: outer.clone(),
                                });
                            }
                            continue;
                        }
                        output.push(Candidate {
                            weight,
                            body: CandidateBody::Tables(std::slice::from_ref(table)),
                            modifiers: outer.clone(),
                        });
                    }
                } else {
                    output.push(Candidate {
                        weight,
                        body: CandidateBody::Tables(tables),
                        modifiers: outer,
                    });
                }
            }
            EntryBody::Slots(source) => output.push(Candidate {
                weight,
                body: CandidateBody::Slots(source),
                modifiers: outer,
            }),
            // 组合条目在上面处理。
            EntryBody::Alternatives(_) | EntryBody::Sequence(_) | EntryBody::Group(_) => {}
        }
        Ok(())
    }

    /// `UniformContainerBase.EntryBase.getWeight`。
    fn get_weight(&self, luck: f32) -> i32 {
        let weight = self.weight as f32 + self.quality as f32 * luck;
        (weight.floor() as i32).max(0)
    }
}

impl Candidate<'_> {
    /// 产出这个候选条目的物品。条目自己的 modifier 在交给 `output` 之前应用，
    /// 嵌套表每产出一件就立刻走这条链，和官方 `createItemStack` 的消费者一样。
    ///
    /// Emits this candidate. Entry modifiers run before `output`. A nested table
    /// forwards each stack immediately, matching `createItemStack`'s consumer.
    pub(crate) fn create(
        &self,
        context: &LootContext<'_, '_, '_>,
        depth: u32,
        output: &mut dyn ItemSink,
    ) -> Result<()> {
        let mut emit = |stack: LootStack| {
            let mut stack = stack;
            for modifier in &self.modifiers {
                stack = modifier.apply(stack, context)?;
            }
            output.accept(stack)
        };
        match &self.body {
            CandidateBody::Empty => Ok(()),
            CandidateBody::Item(item) => emit(LootStack::new(*item, 1)),
            CandidateBody::Dynamic(name) => {
                let mut stacks = Vec::new();
                context.add_dynamic_drops(name, &mut stacks);
                for stack in stacks {
                    emit(stack)?;
                }
                Ok(())
            }
            CandidateBody::Items(items) => {
                for item in *items {
                    emit(LootStack::new(*item, 1))?;
                }
                Ok(())
            }
            CandidateBody::Tables(tables) => {
                for table in *tables {
                    match table {
                        TableValue::Named(name) => {
                            let table = context.loot_table(name)?;
                            table.get_random_items_raw(context, depth + 1, &mut emit)?;
                        }
                        TableValue::Tagged(name) => {
                            for member in tag_members(context, name)? {
                                context.loot_table(&member)?.get_random_items_raw(
                                    context,
                                    depth + 1,
                                    &mut emit,
                                )?;
                            }
                        }
                        TableValue::Inline(table) => {
                            table.get_random_items_raw(context, depth + 1, &mut emit)?;
                        }
                    }
                }
                Ok(())
            }
            CandidateBody::TaggedTable(table) => {
                table.get_random_items_raw(context, depth + 1, &mut emit)
            }
            CandidateBody::Slots(source) => {
                // `SlotLoot.createItemStack`：按槽位来源取物品，跳过空堆。
                // `SlotLoot.createItemStack`: read the slot source, skipping empty stacks.
                let items = crate::slot_source::items(source, context)?;
                for item in items {
                    if !item.is_empty() {
                        emit(item)?;
                    }
                }
                Ok(())
            }
        }
    }
}

fn is_composite(kind: &str) -> bool {
    matches!(
        kind,
        "minecraft:alternatives" | "minecraft:sequence" | "minecraft:group"
    )
}

fn parse_body(
    map: &Map<String, Value>,
    kind: &str,
    has_table: &dyn Fn(&str) -> bool,
) -> Result<EntryBody> {
    match kind {
        "minecraft:empty" => Ok(EntryBody::Empty),
        "minecraft:item" => Ok(EntryBody::Item(names::single_registry_id(
            required(map, "name", kind)?,
            Registry::Item,
            "name",
        )?)),
        "minecraft:dynamic" => Ok(EntryBody::Dynamic(
            string(required(map, "name", kind)?, "name")?.to_owned(),
        )),
        "minecraft:tag" => Ok(EntryBody::Tag {
            items: names::holder_set(required(map, "items", kind)?, Registry::Item, "items")?,
            expand: opt_bool(map, "expand", kind, false)?,
        }),
        "minecraft:loot_table" => Ok(EntryBody::Nested {
            tables: parse_tables(required(map, "value", kind)?, has_table)?,
            expand: opt_bool(map, "expand", kind, false)?,
        }),
        "minecraft:alternatives" => Ok(EntryBody::Alternatives(parse_children(
            map, kind, has_table,
        )?)),
        "minecraft:sequence" => Ok(EntryBody::Sequence(parse_children(map, kind, has_table)?)),
        "minecraft:group" => Ok(EntryBody::Group(parse_children(map, kind, has_table)?)),
        "minecraft:slots" => Ok(EntryBody::Slots(
            required(map, "slot_source", kind)?.to_string(),
        )),
        other => Err(LootError::Invalid(format!(
            "unknown loot entry type `{other}`"
        ))),
    }
}

fn parse_children(
    map: &Map<String, Value>,
    kind: &str,
    has_table: &dyn Fn(&str) -> bool,
) -> Result<Vec<LootEntry>> {
    let children = crate::json::opt_array(map, "children", "children")?.unwrap_or_default();
    children
        .iter()
        .map(|child| LootEntry::parse(child, has_table))
        .collect::<Result<Vec<_>>>()
        .map_err(|error| match error {
            LootError::Invalid(message) => {
                LootError::Invalid(format!("{kind} children: {message}"))
            }
            error => error,
        })
}

fn tag_members(context: &LootContext<'_, '_, '_>, name: &str) -> Result<Vec<String>> {
    context
        .params
        .level
        .and_then(|level| level.loot_table_tag(name))
        .ok_or_else(|| LootError::Unsupported(format!("unresolved loot table tag #{name}")))
}

fn parse_tables(value: &Value, has_table: &dyn Fn(&str) -> bool) -> Result<Vec<TableValue>> {
    match value {
        Value::Array(tables) => {
            let mut result = Vec::new();
            for table in tables {
                result.extend(parse_table(table, has_table)?);
            }
            Ok(result)
        }
        other => parse_table(other, has_table),
    }
}

fn parse_table(value: &Value, has_table: &dyn Fn(&str) -> bool) -> Result<Vec<TableValue>> {
    match value {
        Value::String(raw) => {
            let tag = raw.strip_prefix('#');
            let name = mc_bamboo_protocol::components::cursor::parse_identifier(tag.unwrap_or(raw))
                .map_err(|_| LootError::Invalid(format!("invalid loot table identifier {raw}")))?;
            if tag.is_some() {
                return Ok(vec![TableValue::Tagged(name)]);
            }
            if !has_table(&name) {
                return Err(LootError::UnknownTable(name));
            }
            Ok(vec![TableValue::Named(name)])
        }
        Value::Object(_) => Ok(vec![TableValue::Inline(Box::new(LootTable::parse_with(
            value, has_table,
        )?))]),
        _ => Err(LootError::Invalid(
            "loot_table value must be a name, a table or a list".to_owned(),
        )),
    }
}

fn expand_alternatives<'a>(
    children: &'a [LootEntry],
    context: &LootContext<'_, '_, '_>,
    depth: u32,
    modifiers: &mut Vec<&'a LootFunction>,
    output: &mut Vec<Candidate<'a>>,
) -> Result<bool> {
    // 官方按子条目数量特化：0 个永远 false，2 个是短路 or，其余取第一个 true。
    match children {
        [] => Ok(false),
        [child] => child.expand(context, depth, modifiers, output),
        [first, second] => {
            if first.expand(context, depth, modifiers, output)? {
                Ok(true)
            } else {
                second.expand(context, depth, modifiers, output)
            }
        }
        _ => {
            for child in children {
                if child.expand(context, depth, modifiers, output)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

fn expand_sequence<'a>(
    children: &'a [LootEntry],
    context: &LootContext<'_, '_, '_>,
    depth: u32,
    modifiers: &mut Vec<&'a LootFunction>,
    output: &mut Vec<Candidate<'a>>,
) -> Result<bool> {
    match children {
        [] => Ok(true),
        [child] => child.expand(context, depth, modifiers, output),
        [first, second] => {
            if first.expand(context, depth, modifiers, output)? {
                second.expand(context, depth, modifiers, output)
            } else {
                Ok(false)
            }
        }
        _ => {
            for child in children {
                if !child.expand(context, depth, modifiers, output)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }
}

fn expand_group<'a>(
    children: &'a [LootEntry],
    context: &LootContext<'_, '_, '_>,
    depth: u32,
    modifiers: &mut Vec<&'a LootFunction>,
    output: &mut Vec<Candidate<'a>>,
) -> Result<bool> {
    match children {
        [] => Ok(true),
        [child] => child.expand(context, depth, modifiers, output),
        _ => {
            for child in children {
                child.expand(context, depth, modifiers, output)?;
            }
            Ok(true)
        }
    }
}
