//! 战斗与物品覆盖表的注册名和场景名校验。
//! Registry and scene name checks for the combat and item matrix.

use std::collections::BTreeSet;

use mc_bamboo_data::{component_registries::registry_names, registries::mob_effect};

const MATRIX: &str = include_str!("../../../../docs/combat-items-coverage.md");
const MOB: &str = include_str!("../../java/MobOracle.java");

fn rows(section: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let table = MATRIX
        .split("\n## ")
        .find(|part| part.lines().next() == Some(section))
        .unwrap();
    table
        .lines()
        .filter(|row| row.starts_with("| `"))
        .map(|row| {
            let fields = row
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect::<Vec<_>>();
            assert_eq!(fields.len(), 3, "{row}");
            assert!(!fields[2].is_empty(), "{row}");
            (fields[0].trim_matches('`'), fields[1])
        })
}

#[test]
fn combat_items_matrix_matches_registries() {
    for (section, registry) in [
        ("附魔", registry_names::ENCHANTMENT),
        ("状态效果", mob_effect::NAMES),
    ] {
        let mut missing = registry
            .iter()
            .map(|key| key.strip_prefix("minecraft:").unwrap())
            .collect::<BTreeSet<_>>();
        for (key, _) in rows(section) {
            assert!(missing.remove(key), "unknown or duplicate {key}");
        }
        assert!(missing.is_empty(), "{section} missing {missing:?}");
    }
    let mut uses = BTreeSet::new();
    for (key, _) in rows("物品用法") {
        assert!(uses.insert(key), "duplicate {key}");
    }
    assert!(!uses.is_empty());
    let mut blocks = BTreeSet::new();
    for (key, scenes) in rows("物品对方块使用") {
        assert!(scenes.starts_with("`player_event_"), "no scene for {key}");
        assert!(blocks.insert(key), "duplicate {key}");
    }
    assert_eq!(
        blocks.iter().filter(|key| key.ends_with("Item")).count(),
        22
    );
}

/// 未提取官方依赖时，至少核对动态模板的前缀和每一段取值。
/// Check the prefix and each part of a generated name even without the official dependencies.
fn generated_name_in_source(base: &str) -> bool {
    if let Some(effect) = base.strip_prefix("effect_catalog_") {
        return MOB.contains(&format!("MobEffects.{}", effect.to_ascii_uppercase()))
            && mob_effect::NAMES
                .iter()
                .any(|key| key.strip_prefix("minecraft:") == Some(effect));
    }
    let literal = |part: &str| !part.is_empty() && MOB.contains(&format!("\"{part}\""));
    let pair = |parts: &str| {
        parts.rsplit_once('_').is_some_and(|(left, right)| {
            literal(left) && (literal(right) || matches!(right, "2" | "3"))
        })
    };
    base.match_indices('_').any(|(i, _)| {
        let (prefix, suffix) = base.split_at(i + 1);
        if !MOB.contains(&format!("\"{prefix}\" +")) {
            return false;
        }
        if literal(suffix) {
            return true;
        }
        match prefix {
            "pve_attack_" | "pve_defend_" => {
                pair(suffix)
                    || suffix.match_indices('_').any(|(j, _)| {
                        let (kind, args) = suffix.split_at(j + 1);
                        MOB.contains(&format!("\"{kind}\" +")) && (literal(args) || pair(args))
                    })
            }
            "pearl_order_" => suffix
                .split_once('_')
                .is_some_and(|(path, order)| literal(&format!("{path}_")) && literal(order)),
            _ => false,
        }
    })
}

#[test]
fn combat_items_matrix_rejects_unknown_variants() {
    assert!(generated_name_in_source("archery_piercing_bounce"));
    assert!(!generated_name_in_source("archery_piercing_missing"));
    assert!(!generated_name_in_source(
        "effect_catalog_health_boost_missing"
    ));
}

#[test]
fn combat_items_matrix_names_exist() {
    // 只有两个场景表动态拼名。备好官方依赖时直接展开它们，无需运行场景。
    // Expand both dynamic catalogs when the official dependencies are available, without playing any ticks.
    let mut names = BTreeSet::new();
    if crate::workspace_root()
        .join(crate::WORK_DIR)
        .join("versions")
        .is_dir()
    {
        let output = crate::official_program("java", crate::MOB_ORACLE_SOURCE)
            .unwrap()
            .arg("--list-scenes")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        names.extend(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .map(str::to_owned),
        );
        assert!(names.contains("player_event_shield"));
        let overrides = names
            .iter()
            .filter_map(|s| s.strip_prefix("useOn "))
            .collect::<BTreeSet<_>>();
        let listed = rows("物品对方块使用")
            .map(|(key, _)| key)
            .filter(|key| key.ends_with("Item"))
            .collect::<BTreeSet<_>>();
        assert_eq!(overrides, listed);
        let documented = rows("物品对方块使用")
            .flat_map(|(_, scenes)| scenes.split('、'))
            .map(|s| s.trim_matches('`'))
            .collect::<BTreeSet<_>>();
        for scene in names
            .iter()
            .filter(|s| s.starts_with("player_event_use_on_"))
        {
            assert!(documented.contains(scene.as_str()), "unlisted {scene}");
        }
    }
    let movement = include_str!("../../java/MovementOracle.java");
    let entity = include_str!("../../java/EntityOracle.java");
    for (key, cell) in ["附魔", "状态效果", "物品用法", "物品对方块使用"]
        .into_iter()
        .flat_map(rows)
        .flat_map(|(key, scenes)| scenes.split('、').map(move |scene| (key, scene)))
    {
        if matches!(cell, "单" | "缺" | "—") {
            continue;
        }
        let sample = cell
            .strip_prefix('`')
            .and_then(|s| s.strip_suffix('`'))
            .expect(cell);
        assert!(
            sample.len() > 1
                && sample
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
            "{cell}"
        );
        let quoted = format!("\"{sample}\"");
        let known = if let Some(number) = sample.strip_prefix("orb_pickup_") {
            let specs = entity
                .split("private static int orbPickup(")
                .nth(1)
                .unwrap()
                .split("for (int index")
                .next()
                .unwrap();
            number.parse::<usize>().is_ok_and(|index| {
                number == index.to_string()
                    && index
                        < specs
                            .lines()
                            .filter(|line| line.trim_start().starts_with('{'))
                            .count()
            })
        } else if movement.contains(&format!("play(official, out, {quoted},")) {
            true
        } else {
            let base = sample.strip_prefix("player_event_").unwrap_or(sample);
            let fixed = MOB.contains(&format!("\"{base}\""));
            assert!(
                fixed || generated_name_in_source(base),
                "no source for {sample}"
            );
            names.is_empty() || names.contains(sample) || (sample == base && fixed)
        };
        assert!(known, "{key} references missing scene {sample}");
    }
}
