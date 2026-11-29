//! 官方 `players/stats/<uuid>.json`：`ServerStatsCounter.toJson` / `parse`。
//!
//! Official `players/stats/<uuid>.json`: `ServerStatsCounter.toJson` / `parse`.

use std::fmt::Write as _;

use serde_json::Value;

use super::{Stat, StatKind, StatsCounter};

impl StatsCounter {
    /// 官方 `ServerStatsCounter.save` 写出的文本：`{"stats": {类型: {条目: 值}}, "DataVersion": N}`，
    /// Gson `setPrettyPrinting`（两格缩进，结尾没有换行）。只有映射里有条目的类型才出现。
    /// 官方按哈希序写，这里按类型再按条目的注册表 ID 写，读的一方都当映射处理。
    ///
    /// The text official `ServerStatsCounter.save` writes: `{"stats": {type: {entry:
    /// value}}, "DataVersion": N}` under Gson `setPrettyPrinting` (two-space indent, no
    /// trailing newline). Only types with an entry in the map appear. Official writes in
    /// hash order; this writes by type and then entry registry id, and every reader
    /// treats both as maps.
    pub(crate) fn to_json(&self) -> String {
        let mut out = String::from("{\n  \"stats\": {");
        let mut open: Option<StatKind> = None;
        for (stat, value) in self.entries() {
            let Some(name) = stat.kind.entry_name(stat.id) else {
                continue;
            };
            if open != Some(stat.kind) {
                if open.is_some() {
                    out.push_str("\n    },");
                }
                let _ = write!(out, "\n    \"{}\": {{", stat.kind.name());
                open = Some(stat.kind);
            } else {
                out.push(',');
            }
            let _ = write!(out, "\n      \"{name}\": {value}");
        }
        if open.is_some() {
            out.push_str("\n    }\n  ");
        }
        let _ = write!(
            out,
            "}},\n  \"DataVersion\": {}\n}}",
            mc_bamboo_data::version::DATA_VERSION
        );
        out
    }

    /// 官方 `ServerStatsCounter` 构造函数里的读盘：解析失败只记日志，统计从空开始；
    /// 认不出的类型、条目和不是数字的值照 `resultOrPartial` 跳过，其余照收。读进来的条目
    /// 不标脏，进服时的 `markAllDirty` 会统一标。旧 `DataVersion` 的文件不跑 DataFixer。
    ///
    /// The load in official `ServerStatsCounter`'s constructor: a parse failure is only
    /// logged and the stats start empty; unknown types, unknown entries and non-numeric
    /// values are skipped as `resultOrPartial` does and the rest is kept. Loaded entries
    /// are not dirty; the `markAllDirty` on join marks them all. Files with an older
    /// `DataVersion` are not run through a DataFixer.
    pub(crate) fn parse(text: &str) -> Self {
        let mut counter = Self::default();
        let root: Value = match serde_json::from_str(text) {
            Ok(root) => root,
            Err(error) => {
                tracing::error!(%error, "Couldn't parse statistics file");
                return counter;
            }
        };
        let Some(types) = root.get("stats").and_then(Value::as_object) else {
            return counter;
        };
        for (type_name, entries) in types {
            let (Some(kind), Some(entries)) = (
                StatKind::by_name(&with_namespace(type_name)),
                entries.as_object(),
            ) else {
                tracing::error!(stat_type = %type_name, "Failed to parse statistics");
                continue;
            };
            for (entry, value) in entries {
                match (kind.entry_by_name(&with_namespace(entry)), int_value(value)) {
                    (Some(id), Some(value)) => counter.set(Stat::new(kind, id), value),
                    _ => tracing::error!(stat = %entry, "Failed to parse statistics"),
                }
            }
        }
        for table in &mut counter.tables {
            table.dirty.fill(0);
        }
        counter
    }
}

/// 官方 `Identifier.parse`：没写命名空间就是 `minecraft`。
///
/// Official `Identifier.parse`: a missing namespace means `minecraft`.
fn with_namespace(name: &str) -> std::borrow::Cow<'_, str> {
    if name.contains(':') {
        name.into()
    } else {
        format!("minecraft:{name}").into()
    }
}

/// 官方 `Codec.INT` 读 `JsonOps`：数字取 `Number.intValue()`（小数截断、超范围取低 32 位），
/// 布尔当 1 / 0，其余失败。
///
/// Official `Codec.INT` over `JsonOps`: a number goes through `Number.intValue()`
/// (fractions truncate, out-of-range keeps the low 32 bits), a boolean is 1 / 0 and
/// anything else fails.
fn int_value(value: &Value) -> Option<i32> {
    match value {
        Value::Bool(flag) => Some(i32::from(*flag)),
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float as i64))
            .map(|long| long as i32),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::custom_stat;

    use super::*;

    #[test]
    fn an_empty_counter_writes_an_empty_stats_object() {
        assert_eq!(
            StatsCounter::default().to_json(),
            format!(
                "{{\n  \"stats\": {{}},\n  \"DataVersion\": {}\n}}",
                mc_bamboo_data::version::DATA_VERSION
            )
        );
    }

    #[test]
    fn entries_are_grouped_by_type_with_gson_pretty_printing() {
        let mut counter = StatsCounter::default();
        counter.increment(Stat::new(StatKind::Mined, 1), 4);
        counter.increment(Stat::custom(custom_stat::LEAVE_GAME), 1);
        counter.increment(Stat::custom(custom_stat::JUMP), 9);
        let expected = format!(
            concat!(
                "{{\n",
                "  \"stats\": {{\n",
                "    \"minecraft:mined\": {{\n",
                "      \"minecraft:stone\": 4\n",
                "    }},\n",
                "    \"minecraft:custom\": {{\n",
                "      \"minecraft:leave_game\": 1,\n",
                "      \"minecraft:jump\": 9\n",
                "    }}\n",
                "  }},\n",
                "  \"DataVersion\": {}\n",
                "}}"
            ),
            mc_bamboo_data::version::DATA_VERSION
        );
        assert_eq!(counter.to_json(), expected);
    }

    #[test]
    fn a_written_file_reads_back_equal_and_clean() {
        let mut counter = StatsCounter::default();
        counter.increment(Stat::new(StatKind::Used, 5), 2);
        counter.increment(Stat::new(StatKind::KilledBy, 3), 1);
        counter.set(Stat::custom(custom_stat::TIME_SINCE_DEATH), 0);
        let mut loaded = StatsCounter::parse(&counter.to_json());
        assert_eq!(
            loaded.entries().collect::<Vec<_>>(),
            counter.entries().collect::<Vec<_>>()
        );
        assert!(loaded.take_dirty().is_empty());
    }

    #[test]
    fn unknown_types_entries_and_bad_values_are_skipped() {
        let text = r#"{"stats": {
            "minecraft:custom": {"minecraft:jump": 3, "minecraft:nope": 1, "minecraft:drop": "x"},
            "minecraft:nope": {"minecraft:stone": 1},
            "mined": {"stone": 2.9}
        }, "DataVersion": 1}"#;
        let counter = StatsCounter::parse(text);
        assert_eq!(
            counter.entries().collect::<Vec<_>>(),
            vec![
                (Stat::new(StatKind::Mined, 1), 2),
                (Stat::custom(custom_stat::JUMP), 3),
            ]
        );
    }

    #[test]
    fn broken_json_starts_empty() {
        assert_eq!(StatsCounter::parse("{not json"), StatsCounter::default());
        assert_eq!(StatsCounter::parse("[]"), StatsCounter::default());
    }
}
