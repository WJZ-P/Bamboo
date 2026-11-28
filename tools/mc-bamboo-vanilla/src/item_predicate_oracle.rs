//! 用官方的 `ItemPredicate` 检查物品谓词：`mc-bamboo-loot` 的求值器和容器锁。
//!
//! `ItemPredicateOracle.java` 把一批物品堆和一批谓词做全组合，每题给出物品堆的存档 SNBT、
//! 谓词的 JSON 原文、官方按 `NbtOps` 重新编出的谓词 SNBT 和 `ItemPredicate.test` 的答案。
//! 这边每题重放三次，都要和官方一致：
//!
//! - JSON 谓词交给 `mc_bamboo_loot::ItemPredicate`（战利品表、进度用的那条路）；
//! - NBT 谓词按 `NbtOps.convertTo(JsonOps)` 转成 JSON 再交给同一个求值器；
//! - NBT 谓词原样交给 `mc_bamboo_game::replay_lock`（容器锁 `LockCode` 用的那条路）。
//!
//! Checks item predicates against the official `ItemPredicate`: the evaluator in
//! `mc-bamboo-loot` and the container lock. `ItemPredicateOracle.java` emits the full
//! product of stacks and predicates with the stack as archive SNBT, the predicate JSON,
//! the predicate re-encoded through `NbtOps` and the answer of `ItemPredicate.test`. Each
//! case is replayed three ways, all of which must agree with vanilla: the JSON predicate
//! through `mc_bamboo_loot::ItemPredicate`, the NBT predicate converted like
//! `NbtOps.convertTo(JsonOps)` through the same evaluator, and the NBT predicate as-is
//! through `mc_bamboo_game::replay_lock`, the path `LockCode` uses.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use mc_bamboo_loot::{ItemPredicate, PatchSource, tag_to_json};
use mc_bamboo_nbt::{Tag, parse_snbt};
use mc_bamboo_protocol::{components::archive::slots, item::ItemStack};
use serde::Deserialize;

use crate::oracle::collect_log;

/// 官方那一行 JSON。
///
/// One JSON line from the official side.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Line {
    Case {
        index: usize,
        stack: String,
        json: String,
        nbt: String,
        matches: bool,
    },
    End {
        cases: usize,
        matches: usize,
    },
}

#[derive(Debug, Default)]
struct Report {
    cases: usize,
    expected_matches: usize,
    mismatches: Vec<String>,
    ended: bool,
}

/// 启动官方进程，逐题比较。`show` 是最多打印几条不一致。
///
/// Runs the official program and compares case by case. `show` caps the printed
/// mismatches.
pub fn run(mut command: Command, show: usize) -> Result<(), String> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut report = Report::default();
    let read = report.read_lines(BufReader::new(stdout));
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("ItemPredicateOracle.java failed: {status}\n{log}"));
    }
    report.finish(show)
}

impl Report {
    fn read_lines(&mut self, source: impl BufRead) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            if !line.starts_with('{') {
                continue;
            }
            match serde_json::from_str(&line)
                .map_err(|error| format!("bad item predicate oracle line: {error}"))?
            {
                Line::Case {
                    index,
                    stack,
                    json,
                    nbt,
                    matches,
                } => self.check_case(index, &stack, &json, &nbt, matches)?,
                Line::End { cases, matches } => self.check_end(cases, matches)?,
            }
        }
        Ok(())
    }

    fn check_case(
        &mut self,
        index: usize,
        stack_text: &str,
        json: &str,
        nbt: &str,
        expected: bool,
    ) -> Result<(), String> {
        if index != self.cases {
            return Err(format!("case {index} arrived after {} cases", self.cases));
        }
        self.cases += 1;
        if expected {
            self.expected_matches += 1;
        }
        let stack = decode_stack(stack_text)
            .map_err(|error| format!("case {index}: cannot decode stack {stack_text}: {error}"))?;
        let lock = parse_snbt(nbt).map_err(|error| {
            format!("case {index}: bad predicate SNBT {nbt}: {}", error.message)
        })?;
        let answers = [
            ("json", loot_answer(json, &stack)),
            ("nbt", loot_answer(&tag_to_json(&lock).to_string(), &stack)),
            ("lock", Ok(mc_bamboo_game::replay_lock(&lock, &stack))),
        ];
        for (path, answer) in answers {
            if answer != Ok(expected) {
                self.mismatches.push(format!(
                    "case {index} [{path}] stack {stack_text} predicate {json}: official {expected}, bamboo {answer:?}"
                ));
            }
        }
        Ok(())
    }

    fn check_end(&mut self, cases: usize, matches: usize) -> Result<(), String> {
        self.ended = true;
        if cases != self.cases || matches != self.expected_matches {
            return Err(format!(
                "java counted {cases} cases and {matches} matches, {} and {} arrived",
                self.cases, self.expected_matches
            ));
        }
        Ok(())
    }

    fn finish(self, show: usize) -> Result<(), String> {
        if !self.ended {
            return Err("ItemPredicateOracle.java wrote no end line".to_owned());
        }
        println!(
            "item predicate oracle: {} cases ({} official matches), 3 replays each, {} differences",
            self.cases,
            self.expected_matches,
            self.mismatches.len(),
        );
        for message in self.mismatches.iter().take(show) {
            println!("  {message}");
        }
        if self.mismatches.len() > show {
            println!("  ... {} more differences", self.mismatches.len() - show);
        }
        if self.mismatches.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "{} item predicate replays differ",
                self.mismatches.len()
            ))
        }
    }
}

fn decode_stack(text: &str) -> Result<ItemStack, String> {
    let tag: Tag = parse_snbt(text).map_err(|error| error.message)?;
    slots::decode_item(&tag).map_err(|error| error.to_string())
}

/// `mc-bamboo-loot` 的 `ItemPredicate` 对一个真实物品堆的答案，错误原样带回。
///
/// The answer of `mc-bamboo-loot`'s `ItemPredicate` for a real stack, errors included.
fn loot_answer(json: &str, stack: &ItemStack) -> Result<bool, String> {
    let value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let predicate =
        ItemPredicate::parse(&value, "item predicate").map_err(|error| error.to_string())?;
    let patch = stack.patch();
    let source = PatchSource {
        item: stack.item,
        patch: &patch,
    };
    predicate
        .matches_source(stack.item, stack.count, &source)
        .map_err(|error| error.to_string())
}
