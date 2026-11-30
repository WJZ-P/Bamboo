//! 对拍定位、放置及群系填充命令的结果与世界改动。
//!
//! Compare locate, place and fillbiome results and world changes.

use std::{collections::BTreeMap, process::Command};

use mc_bamboo_game::command::replay_worldgen_command;
use serde_json::Value;

pub(crate) fn run(mut java: Command, options: &[&str]) -> Result<(), String> {
    let input = match options {
        [] => {
            let output = java
                .arg("worldgen")
                .output()
                .map_err(|error| format!("failed to run reference fixtures: {error}"))?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).into_owned());
            }
            String::from_utf8(output.stdout).map_err(|error| error.to_string())?
        }
        ["--fixture", path] => std::fs::read_to_string(path).map_err(|error| error.to_string())?,
        _ => return Err("usage: worldgen-command-oracle <java> [--fixture <jsonl>]".to_owned()),
    };

    let mut cases = 0;
    let mut mismatches = 0;
    let mut header = false;
    let mut complete = false;
    for row in input.lines().filter(|row| row.starts_with('{')) {
        let mut expected: Value = serde_json::from_str(row).map_err(|error| error.to_string())?;
        match expected.get("type").and_then(Value::as_str) {
            Some("header") if !header => {
                header = true;
                continue;
            }
            Some("end") => {
                complete = true;
                break;
            }
            None if header => {}
            _ => return Err("invalid reference fixture record".to_owned()),
        }
        let record = expected.as_object_mut().ok_or("expected a JSON record")?;
        let line = record
            .remove("line")
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or("missing command")?;
        let seed = record
            .remove("seed")
            .and_then(|value| value.as_i64())
            .ok_or("missing seed")?;
        let flat = record
            .remove("flat")
            .and_then(|value| value.as_bool())
            .ok_or("missing world type")?;
        let origin = serde_json::from_value(record.remove("origin").ok_or("missing origin")?)
            .map_err(|error| format!("invalid origin: {error}"))?;
        if let Some(entities) = record
            .get_mut("block_entities")
            .and_then(Value::as_array_mut)
        {
            for entity in entities {
                let snbt = entity[1]
                    .as_str()
                    .ok_or("missing reference block entity tag")?;
                entity[1] = mc_bamboo_nbt::parse_snbt(snbt)
                    .map_err(|error| format!("invalid reference block entity tag: {error}"))?
                    .to_snbt()
                    .into();
            }
        }
        if record["feedback"].as_array().is_some_and(|messages| {
            messages
                .iter()
                .filter_map(Value::as_str)
                .any(|msg| msg.contains("T[command.failed]"))
        }) {
            return Err(format!(
                "reference fixture failed for [{seed}] {line}: {}",
                record["feedback"]
            ));
        }
        let actual = replay_worldgen_command(seed, flat, origin, &line);
        cases += 1;
        if expected != actual {
            mismatches += 1;
            if mismatches <= 24 {
                eprintln!("[{seed}] {line}");
                report_difference(&expected, &actual);
            }
        }
    }
    if !complete || cases == 0 {
        return Err("incomplete reference fixture".to_owned());
    }
    println!("{cases} world-generation command cases, {mismatches} mismatches");
    if mismatches != 0 {
        return Err(format!("{mismatches} command cases disagreed"));
    }
    Ok(())
}

fn report_difference(expected: &Value, actual: &Value) {
    for key in [
        "value",
        "success",
        "feedback",
        "coordinates_style",
        "blocks",
        "block_entities",
        "biomes",
    ] {
        let (expected, actual) = (&expected[key], &actual[key]);
        if expected == actual {
            continue;
        }
        if matches!(key, "blocks" | "block_entities" | "biomes")
            && let (Some(expected), Some(actual)) = (expected.as_array(), actual.as_array())
        {
            let index = expected
                .iter()
                .zip(actual)
                .position(|(a, b)| a != b)
                .unwrap_or(expected.len().min(actual.len()));
            eprintln!(
                "  {key}[{index}] expected {:?} ({} rows), got {:?} ({} rows)",
                expected.get(index),
                expected.len(),
                actual.get(index),
                actual.len()
            );
            if key == "blocks" {
                report_block_changes(expected, actual);
            }
        } else {
            eprintln!("  {key} expected {expected}, got {actual}");
        }
    }
}

fn report_block_changes(expected: &[Value], actual: &[Value]) {
    fn cells(entries: &[Value]) -> BTreeMap<i64, u64> {
        entries
            .iter()
            .filter_map(|entry| Some((entry[0].as_i64()?, entry[1].as_u64()?)))
            .collect()
    }

    let expected = cells(expected);
    let actual = cells(actual);
    let mut positions: Vec<_> = expected.keys().chain(actual.keys()).copied().collect();
    positions.sort_unstable();
    positions.dedup();
    for (pos, expected, actual) in positions
        .into_iter()
        .filter_map(|pos| {
            let expected = expected.get(&pos);
            let actual = actual.get(&pos);
            (expected != actual).then_some((pos, expected, actual))
        })
        .take(8)
    {
        let pos = mc_bamboo_core::BlockPos::unpack(pos);
        eprintln!("    {pos:?} expected {expected:?}, got {actual:?}");
    }
}
