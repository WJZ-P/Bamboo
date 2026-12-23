//! 插件装不上的具体情况，分好字段，界面和控制台各自拼句子。
//! Why a plugin does not load, in fields, so that each front end words it itself.

use serde::Serialize;

use crate::{
    abi,
    report::{PluginInfo, PluginState, SkipReason},
};

/// 装不上的具体情况。 / The particulars of a plugin that does not load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PluginFacts {
    /// `plugin.toml` 写错了：哪一行、哪一项；看不出来的是空的。
    /// A mistake in `plugin.toml`: its line and key where known.
    Manifest {
        line: Option<usize>,
        key: Option<String>,
    },
    /// 包的样子不对。 / The package is not laid out as a plugin.
    Layout { found: Layout },
    /// 同一个插件已经用了另一份。 / Another package of the same plugin is used.
    DuplicateId {
        other: String,
        other_version: String,
    },
    /// 插件要的接口版本和服务端的。 / The interface the plugin needs and the one the host has.
    Abi { needs: String, host: String },
    /// 包里没有本机的库，有的是这些平台。 / No library for this machine, only for these.
    MissingLibrary { wanted: String, has: Vec<String> },
    /// 有库，但是在本机上用不了。 / There is a library that cannot work on this machine.
    BadLibrary { why: BadLibrary, found: String },
    /// 还差的前置插件。 / Required plugins that are not there.
    Dependency { needs: Vec<Need> },
    /// 这几个插件互相要求对方先装。 / These plugins each need another one first.
    Cycle { ids: Vec<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Layout {
    /// 几个插件的合集，里面还是 zip。 / A bundle of several plugin packages.
    Bundle,
    /// 外面多包了一层文件夹。 / Everything sits in one extra folder.
    Folder,
    /// 没有 `plugin.toml`，或者根本不是 zip。 / No `plugin.toml`, or no zip at all.
    Nothing,
    /// 里面的文件名会写到外面去，或者互相盖掉。 / Names that lead outside or clash.
    Unsafe,
    /// 解开以后太大，或者文件太多。 / Too large unpacked, or too many files.
    Huge,
    /// 文件坏了，多半是没下载完。 / Damaged, most likely a broken download.
    Damaged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BadLibrary {
    /// 不是动态库，或者是别的系统的。 / No library, or one of another system.
    System,
    Cpu,
    /// 没有插件入口。 / It has no plugin entry.
    Entry,
    /// 要更新的 glibc。 / It needs a newer glibc.
    Glibc,
}

/// 一个还差的前置插件。 / A required plugin that is missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Need {
    pub id: String,
    pub requirement: String,
    /// 盘上有的版本；版本够而仍然差着，是它自己没装上。
    /// The version on disk. One that satisfies the requirement did not load itself.
    pub installed: Option<String>,
    /// 服主把它关掉了。 / The owner turned it off.
    pub off: bool,
}

impl PluginFacts {
    pub(crate) fn abi(needs: impl ToString) -> Self {
        Self::Abi {
            needs: needs.to_string(),
            host: format!("{}.{}", abi::ABI_MAJOR, abi::ABI_MINOR),
        }
    }

    /// 从 TOML 的报错里找出行号和写错的那一项。报错的样子是
    /// `… at line 3, column 11`，下面一行抄着原文；缺一项时写的是 ``missing field `id` ``。
    ///
    /// The line and key of a TOML error. It says `… at line 3, column 11` with the source line
    /// quoted below, or ``missing field `id` ``.
    pub(crate) fn manifest(detail: &str) -> Self {
        let line = detail
            .split_once("at line ")
            .and_then(|(_, rest)| rest.split(',').next()?.parse().ok());
        let quoted = |name: &str| {
            let (_, rest) = detail.split_once(&format!("{name} field `"))?;
            Some(rest.split('`').next()?.to_owned())
        };
        let key = quoted("missing").or_else(|| {
            let source = detail
                .lines()
                .find_map(|text| text.strip_prefix(&format!("{} | ", line?)))?;
            let key = source.split_once('=')?.0.trim().trim_matches(['"', '\'']);
            (!key.is_empty()).then(|| key.to_owned())
        });
        // 缺一项时报的行号是整个文件的开头，没有用。 / For a missing key the line is just the top.
        let line = line.filter(|_| quoted("missing").is_none());
        Self::Manifest { line, key }
    }
}

/// 前置插件和成环的情况要看全部插件才说得清，最后一起补上。
/// Dependencies and cycles can only be told from all plugins together, so they come last.
pub(crate) fn explain(plugins: &mut [&mut PluginInfo]) {
    struct Seen {
        id: String,
        version: String,
        usable: bool,
        off: bool,
        cyclic: bool,
        requires: Vec<String>,
    }
    let seen: Vec<Seen> = plugins
        .iter()
        .map(|info| {
            let reason = info.state.skipped();
            Seen {
                id: info.id.clone(),
                version: info.version.clone(),
                usable: matches!(info.state, PluginState::Enabled | PluginState::Ready),
                off: reason == Some(SkipReason::TurnedOff),
                cyclic: reason == Some(SkipReason::Cycle),
                requires: info.dependencies.iter().map(|dep| dep.id.clone()).collect(),
            }
        })
        .collect();
    // 同一个 id 有好几份时，看真正用的那一份。 / Of several with one id, the one in use counts.
    let find = |id: &str| {
        let all = seen.iter().filter(|seen| seen.id == id);
        all.max_by_key(|seen| (seen.usable, seen.off))
    };
    let reaches = |from: &Seen, to: &str| {
        let mut todo = vec![from];
        let mut done = Vec::new();
        while let Some(next) = todo.pop() {
            for id in &next.requires {
                if id == to {
                    return true;
                }
                if let Some(other) = find(id).filter(|other| other.cyclic)
                    && !done.contains(&id)
                {
                    done.push(id);
                    todo.push(other);
                }
            }
        }
        false
    };
    for info in plugins {
        match info.state.skipped() {
            Some(SkipReason::Dependency) => {
                let required = info.dependencies.iter().filter(|dep| !dep.optional);
                let needs = required.filter_map(|dep| {
                    let there = find(&dep.id).filter(|there| !there.version.is_empty());
                    let fits = |version: &str| {
                        let version = version.parse::<semver::Version>().ok();
                        let requirement = dep.requirement.parse::<semver::VersionReq>().ok();
                        version.zip(requirement).is_some_and(|(v, r)| r.matches(&v))
                    };
                    let met = there.is_some_and(|there| there.usable && fits(&there.version));
                    (!met).then(|| Need {
                        id: dep.id.clone(),
                        requirement: dep.requirement.clone(),
                        installed: there.map(|there| there.version.clone()),
                        off: there.is_some_and(|there| there.off),
                    })
                });
                info.facts = Some(PluginFacts::Dependency {
                    needs: needs.collect(),
                });
            }
            Some(SkipReason::Cycle) => {
                let Some(me) = find(&info.id) else { continue };
                let ring = seen.iter().filter(|other| {
                    other.cyclic && reaches(me, &other.id) && reaches(other, &me.id)
                });
                let ids = ring.map(|other| other.id.clone()).collect();
                info.facts = Some(PluginFacts::Cycle { ids });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_mistakes_name_their_line_and_key() {
        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct Sample {
            id: String,
            version: semver::Version,
        }
        let facts = |text: &str| {
            let error = toml::from_str::<Sample>(text).unwrap_err();
            let PluginFacts::Manifest { line, key } = PluginFacts::manifest(&error.to_string())
            else {
                unreachable!()
            };
            (line, key)
        };
        let key = |key: &str| Some(key.to_owned());
        assert_eq!(
            facts("id = 'a'\n\nversion = '1.0'"),
            (Some(3), key("version"))
        );
        assert_eq!(facts("id = 'a'"), (None, key("version")));
        assert_eq!(facts("id = ["), (Some(1), key("id")));
        assert_eq!(facts("nonsense"), (Some(1), None));
    }
}
