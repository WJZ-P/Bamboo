//! 配置：serde 结构体对着带注释的 TOML。语法、类型、取值范围出错都指到行。
//! Settings: a serde struct over commented TOML. Mistakes in syntax, types and ranges name the line.
use super::{
    disk,
    error::{Error, Result, blame},
    rcu::Shelf,
};
use serde::de::DeserializeOwned;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 一份配置。字段用 serde 声明，取值范围写在 `check` 里；没有要检查的就写 `impl Config for X {}`。
/// Settings. Declare the fields with serde and the rules in `check`; without any, write
/// `impl Config for X {}`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 还不能当配置用 / cannot be used as settings yet",
    note = "加上 `#[derive(serde::Deserialize)]` 和 `impl Config for {Self} {{}}` / add `#[derive(serde::Deserialize)]` and `impl Config for {Self} {{}}`"
)]
pub trait Config: DeserializeOwned + Send + Sync + 'static {
    /// 检查类型表达不了的规则。 / Checks the rules types cannot express.
    fn check(&self) -> Result<(), Problem> {
        Ok(())
    }
}

/// 哪个字段有什么问题。 / Which field has what problem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    path: String,
    text: String,
}
impl Problem {
    /// `path` 是字段路径，例如 `menus.main.buttons[2].icon`；空串指整个文件。
    /// `path` names the field, such as `menus.main.buttons[2].icon`; empty for the whole file.
    pub fn at(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: text.into(),
        }
    }
    /// 不满足条件时返回这个问题，一行写一条规则。
    /// This problem unless the condition holds, for one rule per line.
    pub fn unless(ok: bool, path: impl Into<String>, text: impl Into<String>) -> Result<(), Self> {
        match ok {
            true => Ok(()),
            false => Err(Self::at(path, text)),
        }
    }
}

/// 当前这份配置，直接当结构体用。读不加锁；重载换上新的，读到一半的人手里还是旧的那份。
/// The current settings, used as the struct itself. Reading takes no lock; a reload puts a new
/// version in place while whoever is reading keeps the old one.
pub struct Live<T>(Arc<Shown<T>>);
struct Shown<T> {
    now: Shelf<T>,
    path: PathBuf,
}
impl<T> Clone for Live<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> std::ops::Deref for Live<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0.now.get()
    }
}
impl<T: Config> Live<T> {
    /// 直接打开一份配置；插件里用 `app.config(..)`，这个给单独测试配置用。
    /// Opens settings directly. Plugins use `app.config(..)`; this is for testing them alone.
    #[track_caller]
    pub fn open(path: PathBuf, default: &str) -> Result<Self> {
        blame!({
            disk::write_new(&path, default.as_bytes())?;
            let now = Shelf::new(read::<T>(&path)?);
            Ok(Self(Arc::new(Shown { now, path })))
        })
    }
    /// 重新读文件。读不懂或检查不过就返回错误，继续用原来那份。
    /// Reads the file again. On any mistake this is an error and the old settings stay.
    #[track_caller]
    pub fn reload(&self) -> Result {
        blame!({
            self.0.now.replace(read::<T>(&self.0.path)?);
            Ok(())
        })
    }
}

fn read<T: Config>(path: &Path) -> Result<T> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let source = fs::read_to_string(path)?;
    // 开头就是 `shop.toml:6`，编辑器里点得开。 / Starts as `shop.toml:6`, which editors can open.
    parse(&source).map_err(|why| Error::new(format!("{name}{why}")))
}

/// 解析并检查，错误以 `:行号` 开头。 / Parses and checks; mistakes start with `:line`.
pub(super) fn parse<T: Config>(source: &str) -> std::result::Result<T, String> {
    let value: T = toml::from_str(source).map_err(|e| {
        let at = e.span().map(|span| line(source, span.start));
        let why = e.message();
        at.map_or_else(|| format!(": {why}"), |at| format!(":{at}: {why}"))
    })?;
    value.check().map_err(|problem| {
        let Problem { path, text } = problem;
        if path.is_empty() {
            return format!(": {text}");
        }
        locate(source, &path).map_or_else(
            || format!(" {path}: {text}"),
            |at| format!(":{at} {path}: {text}"),
        )
    })?;
    Ok(value)
}
pub(super) fn line(source: &str, offset: usize) -> usize {
    source.as_bytes()[..offset.min(source.len())]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
        + 1
}
/// 走到路径上能走到的最深一层；缺的字段就指到它所在的表。
/// Follows the path as deep as it goes; a missing field points at its table.
fn locate(source: &str, path: &str) -> Option<usize> {
    use toml::de::{DeTable, DeValue};
    let table = DeTable::parse(source).ok()?;
    let root = DeValue::Table(table.into_inner());
    let (mut now, mut rest, mut at) = (&root, path, None);
    while !rest.is_empty() {
        let step = if let Some(tail) = rest.strip_prefix('[') {
            let (index, tail) = tail.split_once(']')?;
            let value = index.parse::<usize>().ok().and_then(|index| now.get(index));
            value.map(|value| (value.span().start, value.get_ref(), tail))
        } else {
            // 键名里可以有点，例如权限节点，所以挑能对上的最长的那个。
            // Keys may contain dots, as permission nodes do, so the longest match wins.
            now.as_table().and_then(|table| {
                table
                    .iter()
                    .filter_map(|(key, value)| {
                        let tail = rest.strip_prefix(&**key.get_ref())?;
                        (tail.is_empty() || tail.starts_with(['.', '[']))
                            .then(|| (key.span().start, value.get_ref(), tail))
                    })
                    .min_by_key(|(_, _, tail)| tail.len())
            })
        };
        let Some((start, value, tail)) = step else {
            break;
        };
        (now, rest) = (value, tail.strip_prefix('.').unwrap_or(tail));
        at = Some(line(source, start));
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(serde::Deserialize)]
    struct Shop {
        #[serde(default)]
        nodes: BTreeMap<String, u8>,
        items: Vec<Item>,
    }
    #[derive(serde::Deserialize)]
    struct Item {
        price: i64,
    }
    impl Config for Shop {
        fn check(&self) -> Result<(), Problem> {
            for (node, level) in &self.nodes {
                Problem::unless(*level <= 4, format!("nodes.{node}"), "等级要在 0–4 之间")?;
            }
            for (i, item) in self.items.iter().enumerate() {
                Problem::unless(item.price > 0, format!("items[{i}].price"), "要大于 0")?;
            }
            Problem::unless(!self.items.is_empty(), "items", "不能是空的")
        }
    }
    fn why(source: &str) -> String {
        parse::<Shop>(source).err().expect("应该读不过")
    }

    #[test]
    fn every_kind_of_mistake_names_its_line() {
        assert_eq!(
            why("# 商店\n[[items]]\nprice = 3\n[[items]]\n\nprice = 0\n"),
            ":6 items[1].price: 要大于 0"
        );
        // 键名里有点也认得，不会当成下一层。 / Dots within a key are not another level.
        assert_eq!(
            why("items = [{ price = 1 }]\n[nodes]\n\"shop.use\" = 0\n\"shop.admin\" = 9\n"),
            ":4 nodes.shop.admin: 等级要在 0–4 之间"
        );
        assert!(why("items = [{ price = 'x' }]").starts_with(":1: "));
        assert!(why("\n\nitems = [").starts_with(":3: "));
        assert_eq!(why("items = []"), ":1 items: 不能是空的");
    }
    #[test]
    fn a_bad_reload_keeps_the_old_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.toml");
        let live = Live::<Shop>::open(path.clone(), "items = [{ price = 1 }]").unwrap();
        let held = &*live;
        fs::write(&path, "items = [{ price = 2 }]").unwrap();
        live.reload().unwrap();
        assert_eq!((held.items[0].price, live.items[0].price), (1, 2));
        fs::write(&path, "items = [{ price = 0 }]").unwrap();
        let error = live.reload().unwrap_err();
        assert_eq!(error.to_string(), "shop.toml:1 items[0].price: 要大于 0");
        assert_eq!(live.items[0].price, 2);
    }
}
