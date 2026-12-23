//! 配置：serde 结构体对着带注释的 TOML。语法、类型、取值范围出错都指到行。
//! Settings: a serde struct over commented TOML. Mistakes in syntax, types and ranges name the line.
use super::{
    error::{Error, Result, blame},
    rcu::Shelf,
};
use crate::{
    Logger, abi,
    settings::{self, Loaded, Unknown},
};
use serde::de::DeserializeOwned;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 一份配置。字段用 serde 声明，取值范围写在 `check` 里；没有要检查的就写 `impl Config for X {}`。
/// 结构体上再写 `#[serde(deny_unknown_fields)]`，服主写错的名字才会被指出来，配置照样能用。
///
/// Settings. Declare the fields with serde and the rules in `check`; without any, write
/// `impl Config for X {}`. Add `#[serde(deny_unknown_fields)]` to have misspelt names pointed out;
/// the settings still work.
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
    log: Option<Logger>,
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
        blame!(Self::open_in(path, default, None))
    }
    pub(super) fn open_in(path: PathBuf, default: &str, log: Option<Logger>) -> Result<Self> {
        let (added, unwritten) = match settings::add_new_options(&path, default)? {
            Ok(added) => (added, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        let mut loaded = read::<T>(&path)?;
        (loaded.added, loaded.unwritten) = (added, unwritten);
        tell(log, &loaded);
        let now = Shelf::new(loaded.value);
        Ok(Self(Arc::new(Shown { now, path, log })))
    }
    /// 重新读文件。读不懂或检查不过就返回错误，继续用原来那份。
    /// Reads the file again. On any mistake this is an error and the old settings stay.
    #[track_caller]
    pub fn reload(&self) -> Result {
        blame!({
            let loaded = read::<T>(&self.0.path)?;
            tell(self.0.log, &loaded);
            self.0.now.replace(loaded.value);
            Ok(())
        })
    }
}

/// 该让服主知道的写进日志。 / Logs what the owner should hear.
fn tell<T>(log: Option<Logger>, loaded: &Loaded<T>) {
    let Some(log) = log else { return };
    for note in loaded.notes() {
        log.log(abi::LOG_WARN, &note);
    }
}

fn read<T: Config>(path: &Path) -> Result<Loaded<T>> {
    let file = settings::file_name(path);
    let source = fs::read_to_string(path)?;
    let (value, unknown) = parse(&source, &file).map_err(Error::new)?;
    Ok(Loaded {
        value,
        added: Vec::new(),
        unknown,
        unwritten: None,
        file,
    })
}

/// 解析并检查。错误开头就是 `shop.toml:6`，编辑器里点得开。
/// Parses and checks. Mistakes start as `shop.toml:6`, which editors can open.
fn parse<T: Config>(source: &str, file: &str) -> std::result::Result<(T, Vec<Unknown>), String> {
    let (value, unknown) = settings::parse::<T>(source).map_err(|(at, why)| {
        at.map_or_else(
            || format!("{file}: {why}"),
            |at| format!("{file}:{at}: {why}"),
        )
    })?;
    value.check().map_err(|problem| {
        let Problem { path, text } = problem;
        let mut why = if path.is_empty() {
            format!("{file}: {text}")
        } else {
            locate(source, &path).map_or_else(
                || format!("{file} {path}: {text}"),
                |at| format!("{file}:{at} {path}: {text}"),
            )
        };
        // 名字写错的那一项被略过，往往正是检查不过的原因。
        // A misspelt option is left out, which is often why the check fails.
        for unknown in &unknown {
            why = format!("{why}; {}", unknown.note(file));
        }
        why
    })?;
    Ok((value, unknown))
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
        parse::<Shop>(source, "").err().expect("应该读不过")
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
        // 里层缺的指到它那张表。 / What an inner table lacks points at that table.
        let lacking = why("items = [\n{ price = 1 },\n{ prise = 2 }]");
        assert!(
            lacking.starts_with(":3: missing field `price`"),
            "{lacking}"
        );
    }

    /// 写错的名字：配置照用，日志里指出来；检查因此不过时一并说。
    /// A misspelt name: the settings still work and the log points at it. When that makes the check
    /// fail, both are said.
    #[test]
    fn upgrades_add_options_and_misspelt_names_are_pointed_out() {
        use std::sync::Mutex;
        static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
        extern "C" fn hear(_: u8, text: abi::Str) -> crate::Status {
            let text = unsafe { std::slice::from_raw_parts(text.ptr, text.len) };
            let text = String::from_utf8(text.to_vec()).unwrap();
            HEARD.lock().unwrap().push(text);
            crate::Status::OK
        }
        fn heard() -> Vec<String> {
            std::mem::take(&mut HEARD.lock().unwrap())
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Bank {
            tax: i64,
            #[serde(default = "one")]
            rows: i64,
        }
        fn one() -> i64 {
            1
        }
        impl Config for Bank {
            fn check(&self) -> Result<(), Problem> {
                Problem::unless(self.rows > 1, "rows", "要大于 1")
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.toml");
        let open = |default: &str| Live::<Bank>::open_in(path.clone(), default, Some(Logger(hear)));
        assert!(open("tax = 1\n").is_err());
        fs::write(&path, "tax = 9 # 我们的\n").unwrap();
        let live = open("tax = 1\n# 几行\nrows = 3\n").unwrap();
        assert_eq!((live.tax, live.rows), (9, 3));
        let now = fs::read_to_string(&path).unwrap();
        assert_eq!(now, "tax = 9 # 我们的\n# 几行\nrows = 3\n");
        let notes = heard();
        assert!(notes.len() == 1 && notes[0].contains("rows"), "{notes:?}");

        fs::write(&path, "tax = 9\nrows = 4\nrowz = 5\n").unwrap();
        live.reload().unwrap();
        assert_eq!(live.rows, 4);
        let notes = heard();
        assert!(
            notes[0].starts_with("bank.toml:3 不认识 rowz，是不是想写 rows"),
            "{notes:?}"
        );

        fs::write(&path, "tax = 9\nrowz = 5\n").unwrap();
        let why = live.reload().unwrap_err().to_string();
        assert!(
            why.starts_with("bank.toml rows: 要大于 1; bank.toml:2 不认识 rowz"),
            "{why}"
        );
        assert_eq!(live.rows, 4);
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
