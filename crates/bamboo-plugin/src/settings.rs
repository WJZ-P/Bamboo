//! 服主手里的配置文件。第一次写出默认的；升级时把这一版新加的选项连同注释补进去，服主写过的字、
//! 顺序、注释、空行一个不动；不认识的选项只提醒，所以装回旧版也读得了。
//!
//! The owner's settings file. The default is written the first time. On an upgrade the options this
//! version adds are put in with their comments, leaving every character, comment and blank line of
//! the owner alone. Unknown options only get a warning, so an older version can still read the file.
//!
//! ```no_run
//! use bamboo_plugin::settings;
//!
//! #[derive(serde::Deserialize)]
//! #[serde(deny_unknown_fields)]
//! struct Shop {
//!     tax: f64,
//!     // 以前的文件里没有它，缺了按这个来。 / Older files lack it and get this.
//!     #[serde(default)]
//!     broadcast: bool,
//! }
//!
//! # fn load(plugin_dir: &str, log: &bamboo_plugin::Logger) -> Result<Shop, settings::Mistake> {
//! let path = std::path::Path::new(plugin_dir).join("config.toml");
//! let loaded = settings::load::<Shop>(&path, "# 每笔交易抽多少\ntax = 0.05\nbroadcast = false\n")?;
//! for note in loaded.notes() {
//!     log.log(bamboo_plugin::abi::LOG_WARN, &note);
//! }
//! let shop = loaded.value;
//! # Ok(shop)
//! # }
//! ```
use serde::de::DeserializeOwned;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    io::{self, Write as _},
    ops::Range,
    path::{Path, PathBuf},
};
use toml::{
    Spanned,
    de::{DeTable, DeValue},
};

/// 读到的配置，和要告诉服主的事。 / The settings read, and what the owner should hear.
#[derive(Clone, Debug)]
pub struct Loaded<T> {
    pub value: T,
    /// 这次补进文件的选项，写成 `menus.main.rows`。 / Options added to the file just now.
    pub added: Vec<String>,
    /// 文件里有、这一版不认识的选项。 / Options in the file this version does not know.
    pub unknown: Vec<Unknown>,
    /// 有新选项，但文件写不进去。 / There were new options but the file could not be written.
    pub unwritten: Option<String>,
    pub(crate) file: String,
}

impl<T> Loaded<T> {
    /// 该写进日志的话，一条一行，中英都有；没事时是空的。
    /// Lines for the log in both languages, empty when there is nothing to say.
    pub fn notes(&self) -> Vec<String> {
        let file = &self.file;
        let mut notes = Vec::new();
        if !self.added.is_empty() {
            let added = self.added.join(", ");
            notes.push(format!(
                "{file} 补进了这一版的新选项：{added}。原来写的都没有动 / new options were added to {file}: {added}; nothing you wrote was changed"
            ));
        }
        notes.extend(self.unknown.iter().map(|unknown| unknown.note(file)));
        if let Some(why) = &self.unwritten {
            notes.push(format!(
                "{file} 写不进去，这一版的新选项没有补上：{why} / {file} cannot be written, so new options were not added: {why}"
            ));
        }
        notes
    }
}

/// 不认识的一项。 / An option this version does not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unknown {
    pub line: usize,
    pub key: String,
    /// 差几个字母的那个，多半是写错了。 / A near miss, most likely what was meant.
    pub meant: Option<String>,
}
impl Unknown {
    pub(crate) fn note(&self, file: &str) -> String {
        let Self { line, key, meant } = self;
        let (zh, en) = match meant {
            Some(meant) => (
                format!("是不是想写 {meant}"),
                format!("did you mean {meant}"),
            ),
            None => (
                "没有起作用，可能是别的版本的".to_owned(),
                "it has no effect and may belong to another version".to_owned(),
            ),
        };
        format!("{file}:{line} 不认识 {key}，{zh} / unknown option {key}, {en}")
    }
}

/// 配置读不了，写成 `config.toml:3: ……`。文件原样留着。
/// The settings cannot be read, shown as `config.toml:3: …`. The file is left as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mistake {
    pub file: String,
    /// 指不出是哪一行时是空的，例如缺一项。 / None when no line is to blame, as for a missing option.
    pub line: Option<usize>,
    pub why: String,
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { file, line, why } = self;
        match line {
            Some(line) => write!(f, "{file}:{line}: {why}"),
            None => write!(f, "{file}: {why}"),
        }
    }
}
impl std::error::Error for Mistake {}

impl From<Mistake> for io::Error {
    fn from(mistake: Mistake) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, mistake)
    }
}

/// 读 `path`。没有就写出 `default`；升级后先补新选项再读。`default` 是带注释的整份文件，通常用
/// `include_str!`。
///
/// 选项加在 `default` 里，代码里也要给缺省值（`#[serde(default)]`）：服主删掉的选项不会补回来。
/// 补进去的是 `default` 里写的值，要和代码里的缺省一样，不然升级会悄悄改掉服主那边的效果。
/// 成组的例子（`[[表]]`）不补。第一次用这个函数的那一版只记下有哪些选项，下一版起才补。
///
/// Reads `path`, writing `default` when there is none and adding new options after an upgrade.
/// `default` is the whole commented file, usually from `include_str!`.
///
/// Give an option you add to `default` a default in code too (`#[serde(default)]`), since one the
/// owner deleted is not put back. What gets added is the value written in `default`; keep it equal to
/// the one in code, or upgrading silently changes how the owner's server behaves. Lists of examples
/// (`[[table]]`) are not added. The first version to use this only records the options there are, so
/// additions start with the version after it.
pub fn load<T: DeserializeOwned>(path: &Path, default: &str) -> Result<Loaded<T>, Mistake> {
    let file = file_name(path);
    let failed = |error: io::Error| Mistake {
        file: file.clone(),
        line: None,
        why: error.to_string(),
    };
    let added = add_new_options(path, default).map_err(failed)?;
    let text = fs::read_to_string(path).map_err(failed)?;
    let (value, unknown) = parse(&text).map_err(|(line, why)| Mistake {
        file: file.clone(),
        line,
        why,
    })?;
    let (added, unwritten) = match added {
        Ok(added) => (added, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    Ok(Loaded {
        value,
        added,
        unknown,
        unwritten,
        file,
    })
}

pub(crate) fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// 只做写默认文件和补新选项这一步，自己解析的用这个。外层错误是读不了或者写不出默认文件；里层是
/// 补的时候写不进去，原来的文件还能用。
/// Only writes the default file and adds new options, for those who parse it themselves. The outer
/// error means it cannot be read or the default cannot be written; the inner one that additions could
/// not be written, while the file as it was still works.
pub fn add_new_options(path: &Path, default: &str) -> io::Result<io::Result<Vec<String>>> {
    // 配置是符号链接时改它指着的那份，不把链接换成普通文件。
    // Through a symbolic link the file behind it is changed; the link stays a link.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let offered = offered_path(path);
    let now = names(default);
    if !path.try_exists()? {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        write(path, default)?;
        return Ok(write(&offered, &record(&now)).map(|()| Vec::new()));
    }
    let mine = fs::read_to_string(path)?;
    // 被清空的记录和没有一样，不然服主删掉的会全补回来。
    // An emptied record counts as none, or everything the owner deleted would come back.
    let record_text = fs::read_to_string(&offered).ok();
    let known: Option<BTreeSet<String>> =
        record_text
            .filter(|text| !text.trim().is_empty())
            .map(|text| {
                let lines = text.lines().filter(|line| !line.starts_with('#'));
                lines.map(str::to_owned).collect()
            });
    Ok((|| {
        // 没有记录就分不清「新加的」和「服主删掉的」，这次只记下来。
        // Without a record new options cannot be told from deleted ones, so this time only record.
        let Some(known) = known else {
            return write(&offered, &record(&now)).map(|()| Vec::new());
        };
        if now.is_subset(&known) {
            return Ok(Vec::new());
        }
        // 语法不对就先不动，等服主改好了下次再补。 / With broken syntax wait until the owner fixes it.
        let Some(result) = add_missing(&mine, &known, default) else {
            return Ok(Vec::new());
        };
        if let Ok((text, added)) = &result
            && !added.is_empty()
        {
            // 改名能盖掉只读文件，但服主设成只读就是不让改。
            // Renaming can replace a read-only file, but the owner made it so to keep it as it is.
            if fs::metadata(path)?.permissions().readonly() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "文件是只读的 / the file is read-only",
                ));
            }
            write(path, text)?;
        }
        // 记的是历来给过的全部选项：装回旧版再升上来，服主删掉的也不会又冒出来。
        // Every option ever offered is recorded: after going back and upgrading again, those the
        // owner deleted still stay away.
        write(&offered, &record(&(&known | &now)))?;
        result.map(|(_, added)| added).map_err(|missed| {
            let missed = missed.join(", ");
            io::Error::other(format!(
                "看不准该放在哪，请手工加上 {missed} / no safe place was found, please add {missed} by hand"
            ))
        })
    })())
}

fn offered_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(".{}.options", file_name(path)))
}

fn record(names: &BTreeSet<String>) -> String {
    let mut text = String::from(
        "# 给过的选项，升级时靠它认出哪些是新的。删掉这个文件，下次升级就不补新选项。\n\
         # Options offered so far, so that an upgrade can tell which are new. Without this file the\n\
         # next upgrade adds none.\n",
    );
    for name in names {
        text.push_str(name);
        text.push('\n');
    }
    text
}

/// 先写临时文件再改名，权限照旧。 / Writes a temporary file, then renames it, keeping permissions.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let temporary = path.with_file_name(format!(".{}.{}.new", file_name(path), std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        if let Ok(old) = fs::metadata(path) {
            file.set_permissions(old.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// 文件里的一项：占哪几行，含紧挨在上面的注释。 / One entry: its lines, with the comments right above.
struct Item {
    lines: Range<usize>,
    kind: Kind,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `键 = 值` / `key = value`
    Option,
    /// `[表]` / `[table]`
    Table,
    /// 只在别的表头里路过，例如 `[a.b]` 里的 `a`。 / Only passed through in a header, like `a` in `[a.b]`.
    Implied,
    /// `[[表]]`
    List,
}
type Items = BTreeMap<Vec<String>, Item>;

fn line_of(text: &str, at: usize) -> usize {
    let before = &text.as_bytes()[..at.min(text.len())];
    before.iter().filter(|byte| **byte == b'\n').count()
}

/// 值到哪里为止。点分的键（`a.b = 1`）本身不带值的范围，要看里面的。
/// Where a value ends. Dotted keys such as `a.b = 1` do not span their values, so look inside.
fn end(value: &Spanned<DeValue<'_>>) -> usize {
    let inside = value.get_ref().as_table().into_iter().flatten();
    inside
        .map(|(_, value)| end(value))
        .fold(value.span().end, usize::max)
}

fn items(text: &str) -> Option<Items> {
    fn walk(
        table: &DeTable<'_>,
        path: &mut Vec<String>,
        text: &str,
        lines: &[&str],
        out: &mut Items,
    ) {
        for (key, value) in table {
            path.push(key.get_ref().to_string());
            let first = line_of(text, key.span().start);
            let start_of_line = lines.get(first).map_or("", |line| line.trim_start());
            let kind = match value.get_ref() {
                _ if !start_of_line.starts_with('[') => Kind::Option,
                DeValue::Table(_) => {
                    let rest = text.get(key.span().end..).unwrap_or_default();
                    if rest.trim_start().starts_with(']') {
                        Kind::Table
                    } else {
                        Kind::Implied
                    }
                }
                _ => Kind::List,
            };
            let last = match kind {
                Kind::Option => line_of(text, end(value)),
                _ => first,
            };
            let mut start = first;
            while start > 0 && lines[start - 1].trim_start().starts_with('#') {
                start -= 1;
            }
            let lines_taken = start..last + 1;
            out.insert(
                path.clone(),
                Item {
                    lines: lines_taken,
                    kind,
                },
            );
            if matches!(kind, Kind::Table | Kind::Implied)
                && let DeValue::Table(inner) = value.get_ref()
            {
                walk(inner, path, text, lines, out);
            }
            path.pop();
        }
    }
    let table = DeTable::parse(text).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Items::new();
    walk(table.get_ref(), &mut Vec::new(), text, &lines, &mut out);
    Some(out)
}

/// 写成 TOML 里的样子；键里有点或别的字符时带引号。 / As TOML writes it, quoted where needed.
fn name(path: &[String]) -> String {
    let bare = |key: &str| {
        !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let keys: Vec<_> = path
        .iter()
        .map(|key| {
            if bare(key) {
                key.clone()
            } else {
                format!("{key:?}")
            }
        })
        .collect();
    keys.join(".")
}

fn names(text: &str) -> BTreeSet<String> {
    let items = items(text).unwrap_or_default();
    let written = items.iter().filter(|(_, item)| item.kind != Kind::Implied);
    written.map(|(path, _)| name(path)).collect()
}

/// 补好的全文和补了哪些；拿不准时是没补的那些。
/// The completed text and what was added, or what was left out when in doubt.
type Completed = Result<(String, Vec<String>), Vec<String>>;

/// 把 `next` 里有、`known` 和 `mine` 都没有的选项放进 `mine`。拿不准就一个都不放，返回没放的那些；
/// 语法不对返回空。
/// Puts options of `next` that neither `known` nor `mine` has into `mine`. In doubt none is put in and
/// the error lists them; broken syntax gives none.
fn add_missing(mine: &str, known: &BTreeSet<String>, next: &str) -> Option<Completed> {
    // 记事本加的文件头要留在最前面。 / A byte order mark from Notepad has to stay in front.
    if let Some(rest) = mine.strip_prefix('\u{feff}') {
        let result = add_missing(rest, known, next)?;
        return Some(result.map(|(text, added)| (format!("\u{feff}{text}"), added)));
    }
    let (have, want) = (items(mine)?, items(next)?);
    let source: Vec<&str> = next.lines().collect();
    let ending = if mine.contains("\r\n") { "\r\n" } else { "\n" };
    let block = |item: &Item| -> String {
        let lines = &source[item.lines.clone()];
        lines.iter().flat_map(|line| [*line, ending]).collect()
    };
    let is_known = |path: &[String]| known.contains(&name(path));
    // 表里还有成组的例子，就是一份例子，不是选项。 / A table with lists in it is an example, not options.
    let is_example = |table: &[String]| {
        let inside = |(path, item): (&Vec<String>, &Item)| {
            item.kind == Kind::List && path.starts_with(table)
        };
        want.iter().any(inside)
    };
    let mut fresh: Vec<_> = want
        .iter()
        .filter(|(path, item)| {
            item.kind == Kind::Option && !have.contains_key(*path) && !is_known(path)
        })
        .collect();
    fresh.sort_by_key(|(_, item)| item.lines.start);

    let lines: Vec<&str> = mine.split_inclusive('\n').collect();
    let mut inserts: BTreeMap<usize, String> = BTreeMap::new();
    let mut tables: Vec<(&[String], String)> = Vec::new();
    let mut added: Vec<&[String]> = Vec::new();
    for (path, item) in fresh {
        let parent = &path[..path.len() - 1];
        // 上面哪一层服主写成了一行，都不替他改写。
        // Whichever level above is written inline by the owner is not ours to rewrite.
        let inline = |depth| {
            let above = have.get(&path[..depth]);
            above.is_some_and(|item| matches!(item.kind, Kind::Option | Kind::List))
        };
        if (1..path.len()).any(inline) {
            continue;
        }
        // 接在同一张表最后一个选项后面。 / After the last option of the same table.
        let siblings = have.iter().filter(|(other, item)| {
            item.kind == Kind::Option && other.len() == path.len() && other.starts_with(parent)
        });
        let after = siblings.map(|(_, item)| item.lines.end).max();
        if parent.is_empty() {
            // 顶层的必须在第一张表前面。 / Top-level options must come before the first table.
            let tables = have.values().filter(|item| item.kind != Kind::Option);
            let first = tables.map(|item| item.lines.start).min();
            let at = after.or(first).unwrap_or(lines.len());
            inserts.entry(at).or_default().push_str(&block(item));
        } else if let Some(at) = after.or_else(|| {
            let table = have.get(parent)?;
            (table.kind == Kind::Table).then_some(table.lines.end)
        }) {
            inserts.entry(at).or_default().push_str(&block(item));
        } else if is_known(parent) || is_example(parent) {
            continue; // 整张表是服主删掉的。 / The owner deleted the whole table.
        } else {
            let text = match tables.iter_mut().find(|(table, _)| *table == parent) {
                Some((_, text)) => text,
                None => {
                    let head = format!("{ending}{}", block(want.get(parent)?));
                    tables.push((parent, head));
                    &mut tables.last_mut()?.1
                }
            };
            text.push_str(&block(item));
        }
        added.push(path.as_slice());
    }

    let mut text = String::with_capacity(mine.len() + 256);
    let mut put = |piece: &str| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(ending);
        }
        text.push_str(piece);
    };
    for (index, line) in lines.iter().enumerate() {
        if let Some(insert) = inserts.get(&index) {
            put(insert);
        }
        put(line);
    }
    if let Some(insert) = inserts.get(&lines.len()) {
        put(insert);
    }
    tables.iter().for_each(|(_, table)| put(table));

    // 落盘前再读一遍：语法要对，服主原来的值一个没变，新的都落在该在的表里。
    // Read it once more before saving: the syntax must hold, every value of the owner be the same and
    // every new one be in the table it belongs to.
    let before: toml::Table = toml::from_str(mine).ok()?;
    let same_endings: String = source.iter().flat_map(|line| [*line, ending]).collect();
    let offered: toml::Table = toml::from_str(&same_endings).ok()?;
    let safe = toml::from_str(&text).is_ok_and(|after| {
        let landed = |path: &&[String]| at(&after, path) == at(&offered, path);
        keeps(&before, &after) && added.iter().all(landed)
    });
    let added = added.into_iter().map(name).collect();
    Some(if safe { Ok((text, added)) } else { Err(added) })
}

fn at<'a>(table: &'a toml::Table, path: &[String]) -> Option<&'a toml::Value> {
    let (last, tables) = path.split_last()?;
    let table = tables
        .iter()
        .try_fold(table, |table, key| table.get(key)?.as_table())?;
    table.get(last)
}

fn keeps(before: &toml::Table, after: &toml::Table) -> bool {
    before
        .iter()
        .all(|(key, value)| match (value, after.get(key)) {
            (toml::Value::Table(a), Some(toml::Value::Table(b))) => keeps(a, b),
            (a, b) => Some(a) == b,
        })
}

/// 解析。结构体写了 `deny_unknown_fields` 时，不认识的选项拿掉再读，列在第二项里；不然 serde 自己
/// 就略过了，这里也看不到。错误是行号和原因。
/// Parses. With `deny_unknown_fields` on the struct, unknown options are taken out and listed in the
/// second part; without it serde skips them and they go unseen here too. Errors carry line and reason.
pub fn parse<T: DeserializeOwned>(
    text: &str,
) -> Result<(T, Vec<Unknown>), (Option<usize>, String)> {
    let place = |error: &toml::de::Error| error.span().map(|span| line_of(text, span.start) + 1);
    let mut table = DeTable::parse(text).map_err(|e| (place(&e), e.message().to_owned()))?;
    let mut unknown = Vec::new();
    loop {
        let error = match T::deserialize(toml::de::Deserializer::from(table.clone())) {
            Ok(value) => return Ok((value, unknown)),
            Err(error) => error,
        };
        let taken = error
            .message()
            .strip_prefix("unknown field `")
            .zip(error.span())
            .and_then(|(rest, span)| {
                let expected = rest.split_once("`, ")?.1;
                Some((take(table.get_mut(), &span)?, span, expected))
            });
        let Some((key, span, expected)) = taken else {
            // 缺的那一项往往就是写错了名字的那一项。 / A missing option is often one misspelt.
            let missing = error.message().starts_with("missing field");
            // 里层的表缺了东西就指到那张表；整个文件缺的没有行可指。
            // An inner table that lacks something is named by its line; the whole file has none.
            let whole = missing && error.span().is_none_or(|span| span == table.span());
            let line = place(&error).filter(|_| !whole);
            let mut why = error.message().to_owned();
            for Unknown { line, key, .. } in unknown.iter().filter(|_| missing) {
                why.push_str(&format!("; line {line} has an unknown option `{key}`"));
            }
            return Err((line, why));
        };
        unknown.push(Unknown {
            line: line_of(text, span.start) + 1,
            meant: nearest(&key, expected.split('`').skip(1).step_by(2)),
            key,
        });
    }
}

/// 拿掉键在 `span` 的那一项，返回键名。 / Removes the entry whose key is at `span`, returning the key.
fn take(table: &mut DeTable<'_>, span: &Range<usize>) -> Option<String> {
    let here = table.iter().find(|(key, _)| key.span() == *span);
    if let Some(key) = here.map(|(key, _)| key.get_ref().to_string()) {
        table.remove(key.as_str());
        return Some(key);
    }
    fn inside(value: &mut Spanned<DeValue<'_>>, span: &Range<usize>) -> Option<String> {
        match value.get_mut() {
            DeValue::Table(table) => take(table, span),
            DeValue::Array(list) => list.iter_mut().find_map(|value| inside(value, span)),
            _ => None,
        }
    }
    table.iter_mut().find_map(|(_, value)| inside(value, span))
}

fn nearest<'a>(key: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    let distance = |other: &str| {
        let other: Vec<char> = other.chars().collect();
        let mut row: Vec<usize> = (0..=other.len()).collect();
        for (i, a) in key.chars().enumerate() {
            let mut corner = std::mem::replace(&mut row[0], i + 1);
            for (j, b) in other.iter().enumerate() {
                let replace = corner + usize::from(a != *b);
                corner = row[j + 1];
                row[j + 1] = replace.min(corner + 1).min(row[j] + 1);
            }
        }
        row[other.len()]
    };
    known
        .map(|other| (distance(other), other))
        .min()
        .filter(|(edits, other)| *edits <= other.chars().count() / 4 + 1)
        .map(|(_, other)| other.to_owned())
}

#[cfg(test)]
mod tests;
