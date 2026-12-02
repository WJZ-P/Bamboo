//! 折跃门的出口、逐格写入和存档往返对拍。
//!
//! Compare gateway exits, ordered block writes and save round trips.

use std::process::Command;

use mc_bamboo_game::{GatewayBreak, replay_end_gateway};
use serde_json::Value;

const OBSERVATIONS: [&str; 8] = [
    "loadedTag",
    "landing",
    "writes",
    "entryTag",
    "returning",
    "roundTrip",
    "roundTripWrites",
    "roundTripTag",
];

/// 运行官方样例并逐项比较。 / Run the official fixtures and compare each observation.
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let broken = match args {
        [] => false,
        ["--break-self-test"] => true,
        _ => return Err("usage: end-gateway-oracle <java> [--break-self-test]".to_owned()),
    };
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "end gateway fixture failed: {}",
            String::from_utf8_lossy(&output.stderr),
        ));
    }
    let output = String::from_utf8(output.stdout).map_err(|error| error.to_string())?;
    let cases: Vec<Value> = output
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())?;
    if cases.is_empty() {
        return Err("no end gateway fixtures received".to_owned());
    }
    let differences = |which| -> Result<usize, String> {
        let mut mismatches = 0;
        for case in &cases {
            let actual = replay_end_gateway(case, which)?;
            for key in OBSERVATIONS {
                if case[key] != actual[key] {
                    mismatches += 1;
                    if which.is_none() && mismatches <= 8 {
                        if let (Some(expected), Some(actual)) =
                            (case[key].as_array(), actual[key].as_array())
                            && key.ends_with("rites")
                        {
                            let index = expected
                                .iter()
                                .zip(actual)
                                .position(|(a, b)| a != b)
                                .unwrap_or(expected.len().min(actual.len()));
                            eprintln!(
                                "case {} {key}[{index}]: official {:?} ({} total), bamboo {:?} ({} total)",
                                case["case"],
                                expected.get(index),
                                expected.len(),
                                actual.get(index),
                                actual.len(),
                            );
                        } else {
                            eprintln!(
                                "case {} {key}: official {}, bamboo {}",
                                case["case"], case[key], actual[key],
                            );
                        }
                    }
                }
            }
        }
        Ok(mismatches)
    };
    if broken {
        for which in [GatewayBreak::SkipIsland, GatewayBreak::AllowBedrock] {
            let mismatches = differences(Some(which))?;
            println!("end-gateway-oracle break {which:?}: {mismatches} mismatches");
            if mismatches == 0 {
                return Err(format!("end-gateway-oracle break {which:?} was not caught"));
            }
        }
    } else {
        let mismatches = differences(None)?;
        let writes: usize = cases
            .iter()
            .filter_map(|case| case["writes"].as_array())
            .map(Vec::len)
            .sum();
        println!(
            "end-gateway-oracle: {} cases, {} checks, {writes} block writes, {mismatches} mismatches",
            cases.len(),
            cases.len() * OBSERVATIONS.len(),
        );
        if mismatches != 0 {
            return Err(format!("end-gateway-oracle: {mismatches} mismatches"));
        }
    }
    Ok(())
}
