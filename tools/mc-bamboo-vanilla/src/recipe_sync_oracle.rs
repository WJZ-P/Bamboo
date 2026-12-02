//! 用官方代码检查配方同步的包：`update_recipes`、每个显示条目、初始配方书和增删配方书。
//!
//! `RecipeSyncOracle.java` 让官方 `RecipeManager` / `ServerRecipeBook` 产出包，逐字节和
//! `mc-bamboo-recipes` 的 [`RecipeDisplays`] 以及 `mc_bamboo_game::replay_recipe_book` 比。
//! 官方的属性集和初始配方书条目顺序每次启动都不一样，Java 那边先换成固定顺序再用官方编码，
//! 见那边的说明。
//!
//! `--break X` 故意改坏 Bamboo 这边的一处，确认差异能报出来：`update`、`display`、`book`。
//!
//! Recipe sync packets checked against the official code: `update_recipes`, every display
//! entry, the initial recipe book and recipe book additions and removals, byte for byte.
//! `--break X` corrupts one Bamboo output (`update`, `display`, `book`) to confirm the
//! difference is reported.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use mc_bamboo_data::{packets::play::clientbound, recipes::RECIPES};
use mc_bamboo_game::{RecipeBookScene, replay_recipe_book};
use mc_bamboo_recipes::RecipeDisplays;
use serde::Deserialize;

use crate::oracle::collect_log;

const USAGE: &str =
    "usage: recipe-sync <java> [--cases N] [--seed S] [--show N] [--break update|display|book]";
const DEFAULT_SHOW: usize = 5;

#[derive(Debug, Default)]
struct Options {
    forwarded: Vec<String>,
    show: usize,
    broken: Option<String>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            show: DEFAULT_SHOW,
            ..Self::default()
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            let mut value = || args.next().map(|value| (*value).to_owned()).ok_or(USAGE);
            match arg {
                "--cases" | "--seed" => {
                    let value = value()?;
                    options.forwarded.extend([arg.to_owned(), value]);
                }
                "--show" => options.show = value()?.parse().map_err(|_| USAGE)?,
                "--break" => {
                    let value = value()?;
                    if !matches!(value.as_str(), "update" | "display" | "book") {
                        return Err(USAGE.to_owned());
                    }
                    options.broken = Some(value);
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    kind: String,
    #[serde(default)]
    hex: String,
    #[serde(default)]
    raw_length: usize,
    #[serde(default)]
    stonecutter: usize,
    #[serde(default)]
    id: i32,
    #[serde(default)]
    recipe: String,
    #[serde(default)]
    index: usize,
    #[serde(default)]
    known: Vec<String>,
    #[serde(default)]
    highlight: Vec<String>,
    #[serde(default)]
    open: Vec<bool>,
    #[serde(default)]
    filtering: Vec<bool>,
    #[serde(default)]
    award: Vec<String>,
    #[serde(default)]
    take: Vec<String>,
    #[serde(default)]
    award_count: i32,
    #[serde(default)]
    take_count: i32,
    #[serde(default)]
    packets: Vec<PacketLine>,
    #[serde(default)]
    displays: usize,
    #[serde(default)]
    books: usize,
}

#[derive(Debug, Deserialize)]
struct PacketLine {
    #[serde(rename = "type")]
    kind: String,
    hex: String,
}

#[derive(Default)]
struct Report {
    update: bool,
    displays: usize,
    books: usize,
    entries: usize,
    mismatches: Vec<String>,
    end: Option<(usize, usize)>,
    broken: Option<String>,
}

/// 启动官方进程，一边读一边比较。
///
/// Start the official process and compare as lines arrive.
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let mut child = command
        .args(&options.forwarded)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut report = Report {
        broken: options.broken.clone(),
        ..Report::default()
    };
    let read = || -> Result<(), String> {
        for line in BufReader::new(stdout).lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            if !line.starts_with('{') {
                continue;
            }
            let line: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad recipe sync line: {error}"))?;
            report.check(&line)?;
        }
        Ok(())
    };
    let read = read();
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("RecipeSyncOracle.java failed: {status}\n{log}"));
    }
    report.finish(options.show)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 第一处不同的字节位置，报错时好找。
///
/// The first differing byte offset, to locate a mismatch.
fn first_difference(official: &str, ours: &str) -> usize {
    official
        .as_bytes()
        .chunks(2)
        .zip(ours.as_bytes().chunks(2))
        .position(|(a, b)| a != b)
        .unwrap_or(official.len().min(ours.len()) / 2)
}

/// 把最后一个字节翻一位。
///
/// Flip one bit of the last byte.
fn corrupt(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some(last) = bytes.last_mut() {
        *last ^= 1;
    }
    bytes
}

impl Report {
    fn broken(&self, kind: &str) -> bool {
        self.broken.as_deref() == Some(kind)
    }

    fn check(&mut self, line: &Line) -> Result<(), String> {
        match line.kind.as_str() {
            "update" => self.check_update(line),
            "display" => self.check_display(line),
            "book" => self.check_book(line),
            "end" => {
                self.end = Some((line.displays, line.books));
                Ok(())
            }
            other => Err(format!("unknown recipe sync line kind {other}")),
        }
    }

    fn check_update(&mut self, line: &Line) -> Result<(), String> {
        self.update = true;
        let mut ours = RecipeDisplays::global().update_recipes_body().to_vec();
        if self.broken("update") {
            ours = corrupt(ours);
        }
        if line.raw_length * 2 != line.hex.len() {
            return Err(format!(
                "reordering changed the official update_recipes length: {} vs {}",
                line.raw_length,
                line.hex.len() / 2
            ));
        }
        let ours = hex(&ours);
        if ours != line.hex {
            self.mismatches.push(format!(
                "update_recipes ({} stonecutter recipes) differs at byte {}: official {} bytes, bamboo {} bytes",
                line.stonecutter,
                first_difference(&line.hex, &ours),
                line.hex.len() / 2,
                ours.len() / 2
            ));
        }
        Ok(())
    }

    fn check_display(&mut self, line: &Line) -> Result<(), String> {
        self.displays += 1;
        let displays = RecipeDisplays::global();
        let Some(entry) = displays.entry(line.id) else {
            self.mismatches.push(format!(
                "display {} ({}) missing in bamboo",
                line.id, line.recipe
            ));
            return Ok(());
        };
        let recipe = RECIPES.get(entry.recipe).map_or("?", |recipe| recipe.id);
        if recipe != line.recipe {
            self.mismatches.push(format!(
                "display {} belongs to {} officially, {recipe} in bamboo",
                line.id, line.recipe
            ));
            return Ok(());
        }
        let mut ours = entry.entry_bytes().to_vec();
        if self.broken("display") && line.id == 0 {
            ours = corrupt(ours);
        }
        let ours = hex(&ours);
        if ours != line.hex {
            self.mismatches.push(format!(
                "display {} ({}) differs at byte {}: official {} bamboo {}",
                line.id,
                line.recipe,
                first_difference(&line.hex, &ours),
                line.hex,
                ours
            ));
        }
        Ok(())
    }

    fn check_book(&mut self, line: &Line) -> Result<(), String> {
        self.books += 1;
        let flags = |values: &[bool]| -> Result<[bool; 4], String> {
            values
                .try_into()
                .map_err(|_| format!("book {}: expected four flags", line.index))
        };
        let scene = RecipeBookScene {
            known: line.known.clone(),
            highlight: line.highlight.clone(),
            open: flags(&line.open)?,
            filtering: flags(&line.filtering)?,
            award: line.award.clone(),
            take: line.take.clone(),
        };
        let mut replay = replay_recipe_book(&scene);
        if self.broken("book")
            && line.index == 1
            && let Some((_, body)) = replay.packets.get_mut(0)
        {
            *body = corrupt(std::mem::take(body));
        }
        if replay.award_count != line.award_count || replay.take_count != line.take_count {
            self.mismatches.push(format!(
                "book {}: counts official add {} remove {}, bamboo add {} remove {}",
                line.index,
                line.award_count,
                line.take_count,
                replay.award_count,
                replay.take_count
            ));
        }
        if replay.packets.len() != line.packets.len() {
            self.mismatches.push(format!(
                "book {}: official sent {} packets, bamboo {}",
                line.index,
                line.packets.len(),
                replay.packets.len()
            ));
            return Ok(());
        }
        for (step, ((id, body), official)) in replay.packets.iter().zip(&line.packets).enumerate() {
            let expected = match official.kind.as_str() {
                "settings" => clientbound::RECIPE_BOOK_SETTINGS,
                "add" => clientbound::RECIPE_BOOK_ADD,
                "remove" => clientbound::RECIPE_BOOK_REMOVE,
                other => return Err(format!("unknown recipe book packet {other}")),
            };
            self.entries += 1;
            let ours = hex(body);
            if *id != expected || ours != official.hex {
                self.mismatches.push(format!(
                    "book {} packet {step} ({}): id official {expected} bamboo {id}, differs at byte {} \
                     (official {} bytes, bamboo {} bytes)",
                    line.index,
                    official.kind,
                    first_difference(&official.hex, &ours),
                    official.hex.len() / 2,
                    ours.len() / 2
                ));
            }
        }
        Ok(())
    }

    fn finish(self, show: usize) -> Result<(), String> {
        let Some((displays, books)) = self.end else {
            return Err("RecipeSyncOracle.java did not finish".to_owned());
        };
        if !self.update || displays != self.displays || books != self.books {
            return Err(format!(
                "java wrote {displays} displays and {books} books, {} and {} arrived",
                self.displays, self.books
            ));
        }
        if self.displays != RecipeDisplays::global().len() {
            return Err(format!(
                "official has {} display entries, bamboo {}",
                self.displays,
                RecipeDisplays::global().len()
            ));
        }
        println!(
            "recipe sync oracle: update_recipes 1, {} display entries, {} recipe book cases ({} packets), {} differences",
            self.displays,
            self.books,
            self.entries,
            self.mismatches.len()
        );
        for mismatch in self.mismatches.iter().take(show) {
            println!("  {mismatch}");
        }
        if self.mismatches.is_empty() {
            Ok(())
        } else {
            Err(format!("{} differences", self.mismatches.len()))
        }
    }
}
