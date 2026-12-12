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
    }
    let movement = include_str!("../../java/MovementOracle.java");
    let entity = include_str!("../../java/EntityOracle.java");
    for (key, cell) in ["附魔", "状态效果", "物品用法"]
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
        let known = if sample.starts_with("orb_pickup_") {
            let specs = entity
                .split("private static int orbPickup(")
                .nth(1)
                .unwrap()
                .split("for (int index")
                .next()
                .unwrap();
            sample[11..].parse::<usize>().is_ok_and(|index| {
                index
                    < specs
                        .lines()
                        .filter(|line| line.trim_start().starts_with('{'))
                        .count()
            })
        } else if movement.contains(&format!("play(official, out, {quoted},")) {
            true
        } else if sample.starts_with("player_event_") && !names.is_empty() {
            names.contains(sample)
        } else {
            let base = sample.strip_prefix("player_event_").unwrap_or(sample);
            names.contains(sample)
                || MOB.contains(&format!("\"{base}\""))
                || (names.is_empty()
                    && base
                        .match_indices('_')
                        .any(|(i, _)| MOB.contains(&format!("\"{}\" +", &base[..=i]))))
        };
        assert!(known, "{key} references missing scene {sample}");
    }
}
