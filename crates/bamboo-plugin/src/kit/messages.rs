//! 按语言选的文字，服主能在文件里改。 / Text by language, which server owners can edit in files.
use super::{
    error::{Error, Result, blame},
    markup::Markup,
    rcu::Shelf,
    text::Text,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

/// 一种语言的一份文字，键对着 [`Markup`]。 / One language's phrases, keys to [`Markup`].
type Table = HashMap<String, Markup>;
struct Language {
    name: String,
    /// 服主改过的在前，自带的垫底，旧文件里没有的新键照样有字。
    /// The owner's edits over the built-in defaults, so keys new to an old file still have text.
    phrases: Table,
}

/// 按玩家客户端语言选的文字。缺的一条一条往后退：`zh_tw` → 同语种的 `zh_cn` → `en_us` → 第一份。
/// 控制台缺省看 `zh_cn`。
///
/// 用 [`App::messages`](super::App::messages) 登记，之后 `player.tell("shop.bought", &[..])` 就按他的
/// 语言说。键 `bamboo.*` 是 SDK 自己的提示（冷却、只能由玩家执行、翻页……），文件里写上同名的就换掉它。
///
/// Text in the language of each player's client. A missing phrase falls back one by one: `zh_tw`,
/// then `zh_cn` as the same language, then `en_us`, then the first one given. The console reads
/// `zh_cn` by default.
///
/// Declare it with [`App::messages`](super::App::messages), and `player.tell("shop.bought", &[..])`
/// speaks their language. Keys under `bamboo.*` are the SDK's own phrases, such as cooldowns and
/// page turns; giving the same key replaces them.
#[derive(Clone)]
pub struct Messages(Arc<Inner>);
type Reader = fn(&Path) -> Result<Table>;
/// 一种语言的来处。 / Where one language comes from.
struct File {
    name: String,
    /// 自带的。 / Built in.
    defaults: Table,
    /// 服主能改的文件和读它的函数；不用文件的插件里就不带解析器。
    /// The file owners edit and what reads it, so plugins without files carry no parser.
    edited: Option<(PathBuf, Reader)>,
}
struct Inner {
    now: Shelf<Vec<Language>>,
    console: OnceLock<String>,
    files: Vec<File>,
}
impl Messages {
    fn build(files: Vec<File>) -> Result<Self> {
        if files.is_empty() {
            return Err(Error::new(
                "至少要有一种语言 / at least one language is needed",
            ));
        }
        let now = Shelf::new(gather(&files)?);
        Ok(Self(Arc::new(Inner {
            now,
            console: OnceLock::new(),
            files,
        })))
    }
    /// 写在代码里、不出文件的文字：`Messages::fixed([("zh_cn", &[("hi", "你好")])])`。
    /// Phrases kept in code without files: `Messages::fixed([("en_us", &[("hi", "Hello")])])`.
    #[track_caller]
    pub fn fixed<'a>(
        all: impl IntoIterator<Item = (&'a str, &'a [(&'a str, &'a str)])>,
    ) -> Result<Self> {
        blame!({
            let table = |(language, phrases): (&str, &[(&str, &str)])| {
                let phrases = phrases.iter().map(|(key, source)| phrase(key, source));
                Ok(File {
                    name: language.to_owned(),
                    defaults: phrases.collect::<Result<_>>()?,
                    edited: None,
                })
            };
            Self::build(all.into_iter().map(table).collect::<Result<_>>()?)
        })
    }
    /// 每种语言一份 TOML，放在 `<插件目录>/lang/<语言>.toml`；不在就写下自带的那份。
    /// One TOML per language at `<plugin dir>/lang/<language>.toml`, written when missing.
    #[cfg(feature = "config")]
    pub(super) fn open(dir: &Path, defaults: &[(&str, &str)]) -> Result<Self> {
        let mut files = Vec::new();
        for (language, source) in defaults {
            let path = dir.join("lang").join(format!("{language}.toml"));
            super::disk::write_new(&path, source.as_bytes())?;
            let defaults = parse(source).map_err(|why| Error::new(format!("{language}{why}")))?;
            files.push(File {
                name: (*language).to_owned(),
                defaults,
                edited: Some((path, read)),
            });
        }
        Self::build(files)
    }
    /// 重新读文件。有一处写错就返回错误，继续用原来的。
    /// Reads the files again. Any mistake is an error and the old text stays.
    #[track_caller]
    pub fn reload(&self) -> Result {
        blame!({
            self.0.now.replace(gather(&self.0.files)?);
            Ok(())
        })
    }
    /// 控制台和日志用哪种语言，定一次。 / The language of the console, set once.
    pub fn console(self, language: &str) -> Self {
        let _ = self.0.console.set(language.to_owned());
        self
    }
    pub(super) fn console_language(&self) -> Option<&str> {
        self.0.console.get().map(String::as_str)
    }
    /// 一种语言里的一句，填好占位符。哪种语言都没有就显示键名，方便发现漏写。
    /// A phrase in this language with its placeholders filled. One that no language has shows its
    /// key, so omissions are visible.
    pub fn text(&self, language: &str, key: &str, args: &[(&str, Text)]) -> Text {
        self.find(language, key, args).unwrap_or_else(|| key.into())
    }
    pub(super) fn find(&self, language: &str, key: &str, args: &[(&str, Text)]) -> Option<Text> {
        let all = self.0.now.get();
        let family = |name: &str| name.split('_').next().unwrap_or_default().to_owned();
        let kin = family(language);
        let exact = all.iter().filter(|table| table.name == language);
        let akin = all.iter().filter(|table| family(&table.name) == kin);
        let common = all.iter().filter(|table| table.name == "en_us");
        let mut order = exact.chain(akin).chain(common).chain(all);
        let found = order.find_map(|table| table.phrases.get(key))?;
        Some(found.render(args))
    }
}
fn phrase(key: &str, source: &str) -> Result<(String, Markup)> {
    let markup = Markup::parse(source).map_err(|why| Error::new(format!("{key}: {why}")))?;
    Ok((key.to_owned(), markup))
}
fn gather(files: &[File]) -> Result<Vec<Language>> {
    let language = |file: &File| {
        let mut phrases = file.defaults.clone();
        if let Some((path, read)) = &file.edited {
            phrases.extend(read(path)?);
        }
        Ok(Language {
            name: file.name.clone(),
            phrases,
        })
    };
    files.iter().map(language).collect()
}
#[cfg(feature = "config")]
fn read(path: &Path) -> Result<Table> {
    let source = std::fs::read_to_string(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    parse(&source).map_err(|why| Error::new(format!("lang/{name}{why}")))
}

/// 表套表的键用点连起来：`[shop] bought = ".."` 是 `shop.bought`。
/// Nested tables join their keys with dots: `[shop] bought = ".."` is `shop.bought`.
#[cfg(feature = "config")]
fn parse(source: &str) -> std::result::Result<Table, String> {
    use super::config::line;
    use toml::de::{DeTable, DeValue};
    fn walk(
        source: &str,
        path: &str,
        table: &DeTable<'_>,
        out: &mut Table,
    ) -> std::result::Result<(), String> {
        for (key, value) in table {
            let at = line(source, value.span().start);
            let name = match path {
                "" => key.get_ref().to_string(),
                path => format!("{path}.{}", key.get_ref()),
            };
            match value.get_ref() {
                DeValue::Table(inner) => walk(source, &name, inner, out)?,
                DeValue::String(text) => {
                    let markup =
                        Markup::parse(text).map_err(|why| format!(":{at} {name}: {why}"))?;
                    out.insert(name, markup);
                }
                _ => return Err(format!(":{at} {name}: 要写成文字 / must be text")),
            }
        }
        Ok(())
    }
    let table = DeTable::parse(source).map_err(|e| match e.span() {
        Some(span) => format!(":{}: {}", line(source, span.start), e.message()),
        None => format!(": {}", e.message()),
    })?;
    let mut out = Table::new();
    walk(source, "", table.get_ref(), &mut out)?;
    Ok(out)
}

/// SDK 自己的提示。 / The SDK's own phrases.
pub(super) fn built_in() -> &'static Messages {
    static ALL: OnceLock<Messages> = OnceLock::new();
    ALL.get_or_init(|| {
        let all = [("zh_cn", ZH.as_slice()), ("en_us", EN.as_slice())];
        Messages::fixed(all).expect("the built-in phrases parse")
    })
}
const ZH: [(&str, &str); 25] = [
    ("bamboo.players_only", "<red>这条命令只能由玩家执行。"),
    ("bamboo.cooldown", "<red>还要等 {time}。"),
    ("bamboo.unknown_player", "<red>没有叫 {name} 的玩家来过。"),
    (
        "bamboo.bad_duration",
        "<red>“{text}”不是时长，要写成 1d12h、30m 或 perm。",
    ),
    ("bamboo.window_busy", "<red>现在打不开窗口。"),
    ("bamboo.page", "第 {page} / {pages} 页"),
    ("bamboo.no_page", "<red>一共只有 {pages} 页。"),
    ("bamboo.previous", "上一页"),
    ("bamboo.next", "下一页"),
    ("bamboo.close", "关闭"),
    ("bamboo.forever", "永久"),
    ("bamboo.year", "{n} 年"),
    ("bamboo.years", "{n} 年"),
    ("bamboo.month", "{n} 个月"),
    ("bamboo.months", "{n} 个月"),
    ("bamboo.week", "{n} 周"),
    ("bamboo.weeks", "{n} 周"),
    ("bamboo.day", "{n} 天"),
    ("bamboo.days", "{n} 天"),
    ("bamboo.hour", "{n} 小时"),
    ("bamboo.hours", "{n} 小时"),
    ("bamboo.minute", "{n} 分钟"),
    ("bamboo.minutes", "{n} 分钟"),
    ("bamboo.second", "{n} 秒"),
    ("bamboo.seconds", "{n} 秒"),
];
const EN: [(&str, &str); 25] = [
    (
        "bamboo.players_only",
        "<red>Only players can run this command.",
    ),
    ("bamboo.cooldown", "<red>Wait another {time}."),
    (
        "bamboo.unknown_player",
        "<red>Nobody called {name} has been here.",
    ),
    (
        "bamboo.bad_duration",
        "<red>\"{text}\" is not a length of time; write 1d12h, 30m or perm.",
    ),
    (
        "bamboo.window_busy",
        "<red>The window cannot open right now.",
    ),
    ("bamboo.page", "Page {page} of {pages}"),
    ("bamboo.no_page", "<red>There are only {pages} pages."),
    ("bamboo.previous", "Previous"),
    ("bamboo.next", "Next"),
    ("bamboo.close", "Close"),
    ("bamboo.forever", "forever"),
    ("bamboo.year", "{n} year"),
    ("bamboo.years", "{n} years"),
    ("bamboo.month", "{n} month"),
    ("bamboo.months", "{n} months"),
    ("bamboo.week", "{n} week"),
    ("bamboo.weeks", "{n} weeks"),
    ("bamboo.day", "{n} day"),
    ("bamboo.days", "{n} days"),
    ("bamboo.hour", "{n} hour"),
    ("bamboo.hours", "{n} hours"),
    ("bamboo.minute", "{n} minute"),
    ("bamboo.minutes", "{n} minutes"),
    ("bamboo.second", "{n} second"),
    ("bamboo.seconds", "{n} seconds"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_fall_back_one_by_one() {
        let zh = [("hi", "你好 {name}"), ("only_zh", "只有中文")];
        let en = [("hi", "Hello {name}"), ("only_en", "English only")];
        let all = Messages::fixed([("zh_cn", zh.as_slice()), ("en_us", en.as_slice())]).unwrap();
        let say = |language: &str, key: &str| {
            all.text(language, key, &[("name", "<red>A".into())])
                .plain()
        };
        assert_eq!(say("zh_cn", "hi"), "你好 <red>A");
        assert_eq!(say("zh_tw", "hi"), "你好 <red>A");
        assert_eq!(say("de_de", "hi"), "Hello <red>A");
        assert_eq!(say("zh_tw", "only_en"), "English only");
        assert_eq!(say("de_de", "only_zh"), "只有中文");
        assert_eq!(say("zh_cn", "missing"), "missing");
    }
    #[test]
    fn both_built_in_languages_have_every_phrase() {
        let mut keys = [ZH.map(|p| p.0), EN.map(|p| p.0)];
        keys.iter_mut().for_each(|keys| keys.sort_unstable());
        assert_eq!(keys[0], keys[1]);
        // 占位符也一样多。 / And the same placeholders.
        for (key, zh) in ZH {
            let en = EN.iter().find(|p| p.0 == key).unwrap().1;
            let count = |text: &str| text.matches('{').count();
            assert_eq!(count(zh), count(en), "{key}");
        }
        assert_eq!(
            built_in().text("zh_tw", "bamboo.next", &[]).plain(),
            "下一页"
        );
        assert_eq!(built_in().text("fr_fr", "bamboo.next", &[]).plain(), "Next");
    }
    #[cfg(feature = "config")]
    #[test]
    fn owners_edit_files_and_new_keys_still_have_text() {
        let dir = tempfile::tempdir().unwrap();
        let first = [("zh_cn", "hi = \"你好\"\n[shop]\nbought = \"<gold>买了\"\n")];
        let all = Messages::open(dir.path(), &first).unwrap();
        let file = dir.path().join("lang/zh_cn.toml");
        std::fs::write(&file, "hi = \"欢迎\"\n").unwrap();
        all.reload().unwrap();
        assert_eq!(all.text("zh_cn", "hi", &[]).plain(), "欢迎");
        assert_eq!(all.text("zh_cn", "shop.bought", &[]).plain(), "买了");
        // 写错的说清楚哪个文件第几行，原来的还在用。
        // A mistake names its file and line, and the old text stays.
        for (source, why) in [
            (
                "hi = \"欢迎\"\n[shop]\nbought = \"<glod>x\"",
                "lang/zh_cn.toml:3 shop.bought: ",
            ),
            ("hi = 3", "lang/zh_cn.toml:1 hi: "),
            ("\nhi = ", "lang/zh_cn.toml:2: "),
        ] {
            std::fs::write(&file, source).unwrap();
            let error = all.reload().unwrap_err().to_string();
            assert!(error.starts_with(why), "{error}");
        }
        assert_eq!(all.text("zh_cn", "hi", &[]).plain(), "欢迎");
    }
}
