//! 槽位来源的内联编解码和命令使用的平铺视图。
//! Inline slot source decoding and the flat view used by commands.

use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{
    archive::read::name_id, contents::ContentsKind, cursor::Registry,
};

use super::{Identifier, ParseError, SlotNode, SlotSourceInput, codec_int};
use crate::value::{SlotHolder, SlotTransform, SlotTransformKind};

struct Failure {
    detail: String,
    partial: bool,
}

impl Failure {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            partial: false,
        }
    }

    fn partial(mut self) -> Self {
        self.partial = true;
        self
    }

    // 直接来源先试带类型的记录，再试单个引用或列表。部分结果已有自己的错误。
    // Direct sources try the typed record and then a holder set. Partial results keep their error.
    #[cold]
    fn argument(self, tag: &Tag) -> ParseError {
        let detail = self.detail;
        let message = if self.partial {
            detail
        } else {
            let value = tag.to_snbt();
            format!(
                "Failed to parse either. First: {detail}; Second: Failed to parse either. First: Not a string; Second: Failed to parse either. First: Not a list: {value}; Second: {detail}"
            )
        };
        ParseError::text("argument.resource_or_id.failed_to_parse", message)
    }
}

type Result<T> = std::result::Result<T, Failure>;

fn pair<A, B>(first: Result<A>, second: Result<B>) -> Result<(A, B)> {
    match (first, second) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(a), Err(b)) => Err(Failure::new(format!("{}; {}", a.detail, b.detail))),
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

fn string(tag: &Tag) -> Result<&str> {
    match tag {
        Tag::String(text) => Ok(text),
        _ => Err(Failure::new("Not a string")),
    }
}

fn registry_name(name: &str) -> Result<String> {
    Identifier::parse(name)
        .map(|id| id.to_registry_name())
        .ok_or_else(|| Failure::new(format!("Invalid identifier: {name}")))
}

fn unknown(registry: &str, name: &str) -> Failure {
    Failure::new(format!(
        "Unknown registry key in ResourceKey[minecraft:root / minecraft:{registry}]: {name}"
    ))
}

#[cold]
fn invalid_filter(tag: &Tag, detail: String) -> Failure {
    if let Tag::Compound(entries) = tag
        && let Some((_, item @ Tag::String(name))) =
            entries.iter().find(|(name, _)| name == "items")
        && let Ok(id) = registry_name(name)
        && mc_bamboo_data::item_by_name(&id).is_none()
    {
        return Failure::new(format!(
            "Failed to parse either. First: Not a tag id; Second: Failed to parse either. First: Not a list: {}; Second: Failed to get element {id} from registry minecraft:item",
            item.to_snbt()
        )).partial();
    }
    Failure::new(detail)
}

/// 名字引用的来源（`SlotSources.CODEC` 是持有者编解码，里层的 `slot_source` 也能写名字）
/// 最多套这么多层；数据包里互相引用成环的来源到这里就按解不出处理。
///
/// How deep sources referred to by name may nest (`SlotSources.CODEC` is a holder codec, so
/// an inner `slot_source` may be a name too); sources that refer to each other in a cycle
/// stop here and fail to decode.
const MAX_SLOT_SOURCE_DEPTH: u32 = 64;

/// 容器范围、空来源、分组、`filtered`、`limit_slots` 和 `contents` 解成来源树，同时把
/// 顶层槽位按顺序平铺进 `ids`（重复项按 `SlotCollection.concat` 保留）。`filtered` /
/// `limit_slots` 先展开里面的来源，再登记套在这一段编号上的变换；`contents` 不登记平铺的
/// 变换，用到它的来源走树。
///
/// Container ranges, empty sources, groups, `filtered`, `limit_slots` and `contents` parse
/// into a source tree while the top-level slots are flattened into `ids` in order
/// (duplicates kept like `SlotCollection.concat`). `filtered` / `limit_slots` expand their
/// inner source first, then record the transform over that span of ids; `contents` records
/// no flat transform, and a source using it goes through the tree.
fn collect_slot_ranges(
    tag: &Tag,
    ids: &mut Vec<i32>,
    transforms: &mut Vec<SlotTransform>,
    depth: u32,
) -> Result<SlotNode> {
    if depth > MAX_SLOT_SOURCE_DEPTH {
        return Err(Failure::new("Slot source nested too deep"));
    }
    let entries = match tag {
        Tag::List(terms) => {
            return terms
                .iter()
                .map(|term| collect_slot_ranges(term, ids, transforms, depth + 1))
                .collect::<Result<Vec<_>>>()
                .map(SlotNode::Group)
                .map_err(Failure::partial);
        }
        Tag::String(name) => {
            let id = registry_name(name)?;
            let source = mc_bamboo_loot::data::current_slot_source(&id).ok_or_else(|| {
                Failure::new(format!(
                    "Failed to get element {id} from registry minecraft:slot_source"
                ))
            })?;
            return collect_slot_ranges(
                &mc_bamboo_loot::json_to_tag(&source),
                ids,
                transforms,
                depth + 1,
            );
        }
        Tag::Compound(entries) => entries,
        _ => return Err(Failure::new(format!("Not a map: {}", tag.to_snbt()))),
    };
    let field = |name: &str| {
        entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, tag)| tag)
    };
    let required = |name: &str| {
        field(name)
            .ok_or_else(|| Failure::new(format!("No key {name} in MapLike[{}]", tag.to_snbt())))
    };
    let start = ids.len();
    let mut inner = || collect_slot_ranges(required("slot_source")?, ids, transforms, depth + 1);
    let kind = string(required("type")?)?;
    let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
    match kind {
        "empty" => Ok(SlotNode::Group(Vec::new())),
        "filtered" | "limit_slots" => {
            let kind = if kind == "filtered" {
                required("item_filter").and_then(|tag| {
                    let predicate = mc_bamboo_loot::ItemPredicate::parse_tag(tag)
                        .map_err(|error| invalid_filter(tag, error.to_string()))?;
                    Ok(SlotTransformKind::Filter {
                        tag: tag.clone(),
                        predicate: std::sync::Arc::new(predicate),
                    })
                })
            } else {
                required("limit").and_then(|tag| match codec_int(tag) {
                    Some(limit) if limit >= 1 => Ok(SlotTransformKind::Limit(limit)),
                    Some(limit) => Err(Failure::new(format!("Value must be positive: {limit}"))),
                    None => Err(Failure::new("Not a number")),
                })
            };
            let (kind, nested) = pair(kind, inner())?;
            transforms.push(SlotTransform {
                range: start..ids.len(),
                kind: kind.clone(),
            });
            Ok(SlotNode::Transform(Box::new(nested), kind))
        }
        "contents" => {
            let component = required("component")
                .and_then(string)
                .and_then(registry_name)
                .and_then(|id| {
                    ContentsKind::by_registry_name(&id).ok_or_else(|| {
                        if name_id(Registry::DATA_COMPONENT_TYPE, &id).is_some() {
                            Failure::new("No items in component")
                        } else {
                            unknown("data_component_type", &id)
                        }
                    })
                });
            let (kind, nested) = pair(component, inner())?;
            Ok(SlotNode::Contents(Box::new(nested), kind))
        }
        "group" => match required("terms")? {
            terms @ Tag::List(_) => collect_slot_ranges(terms, ids, transforms, depth + 1),
            other => Err(Failure::new(format!("Not a list: {}", other.to_snbt()))),
        },
        "slot_range" => {
            let holder = match field("source") {
                None => Ok(SlotHolder::Container),
                Some(name) => string(name).and_then(|name| {
                    SlotHolder::by_name(name)
                        .ok_or_else(|| Failure::new(format!("Unknown element id: {name}")))
                }),
            };
            let range = required("slots").and_then(string).and_then(|name| {
                mc_bamboo_data::slot_ranges::slots_of(name)
                    .ok_or_else(|| Failure::new(format!("Unknown element name:{name}")))
            });
            let (range, holder) = pair(range, holder)?;
            if holder == SlotHolder::Container {
                ids.extend_from_slice(range);
            }
            Ok(SlotNode::Slots(range.to_vec(), holder))
        }
        _ => Err(unknown("slot_source_type", &registry_name(kind)?)),
    }
}

/// 解一个槽位来源标签；用到 `contents` 时留下来源树。
///
/// Parse one slot source tag, keeping the tree when `contents` is used.
pub(super) fn from_tag(
    tag: &Tag,
    name: Option<String>,
) -> std::result::Result<SlotSourceInput, ParseError> {
    let mut ids = Vec::new();
    let mut transforms = Vec::new();
    let tree =
        collect_slot_ranges(tag, &mut ids, &mut transforms, 0).map_err(|e| e.argument(tag))?;
    Ok(SlotSourceInput {
        ids,
        name,
        transforms,
        tree: tree.needs_tree().then(|| std::sync::Arc::new(tree)),
    })
}
