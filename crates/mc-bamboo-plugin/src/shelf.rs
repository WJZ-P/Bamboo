//! `plugins/` 目录上的动作：看一个包、装和换、关掉、删掉、改配置。全是文件操作，不碰正在跑的插件，
//! 重启后生效。界面和命令行共用这一份，服主也可以自己动手做同样的事。
//!
//! ```text
//! plugins/
//!   shop.zip                 插件包，文件名随便，认里面的 id
//!   shop/                    它的配置和数据（散装的还有 plugin.toml、lib/、datapack/）
//!   shop.off                 有这个文件就是关掉了，下次开服不装
//!   old.remove               下次开服前删掉 old：空文件或一行 code 删程序，一行 data 删数据；
//!                            一行 folder 只删散装的程序，之后放进来的 zip 留着
//!   .incoming/               收到了、还没说要装的包，半小时后删
//!   .trash/<id>-<版本>-<毫秒>/  换下来的包、删掉的东西，留 30 天
//! ```
//!
//! 每个开关是一个单独的文件：建和删都是一步，几个程序同时动也不会互相盖掉，也不会写坏。
//!
//! What can be done to a `plugins/` directory: look at a package, install or replace, turn off,
//! remove, edit config. These are file operations that leave running plugins alone and count after
//! a restart. The front ends share them and an owner can do the same by hand with the files above.
//! Every switch is a file of its own: made and removed in one step, so several programs never
//! undo each other's work or leave half a file behind.

mod config;
mod examine;
#[cfg(test)]
mod tests;

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use semver::Version;
use serde::Serialize;
use tracing::error;

pub use config::{ConfigFile, MAX_CONFIG_BYTES};

use crate::{
    dev::DEV_STATE_DIR,
    facts::PluginFacts,
    manifest::{package, valid_id},
    report::{PluginInfo, PluginSource, SkipReason, file_name},
};

const INCOMING: &str = ".incoming";
const TRASH: &str = ".trash";
/// 收到的包没人说要装，这么久以后删掉。 / A received package nobody installs goes after this.
pub const KEEP_INCOMING: Duration = Duration::from_secs(30 * 60);
const KEEP_TRASH: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// 散装目录里属于程序的，其余是配置和数据。先拿走清单，做到一半断电也不会剩下半个插件。
/// What belongs to the program in a loose directory; the rest is config and data. The manifest
/// goes first, so losing power midway never leaves half a plugin behind.
const PROGRAM: [&str; 3] = ["plugin.toml", "lib", "datapack"];

/// 没做成的原因。 / Why something was not done.
#[derive(Debug)]
pub enum ShelfError {
    Io(io::Error),
    /// 没有这个插件或文件，可能刚被删掉。 / No such plugin or file; it may just have been removed.
    NotFound,
    /// 同一个插件是散装在文件夹里的，不替人换。 / The plugin is installed as a loose folder.
    Loose,
    /// 要用的文件名被别的东西占着。 / Something else has the file name.
    NameTaken(String),
    /// 包和刚才看的不一样了。 / The package is not the one that was looked at.
    PackageChanged,
    /// 不能在这里看或改的文件。 / A file that cannot be shown or edited here.
    NotEditable,
    TooLarge,
    /// 别处改过了。 / Changed elsewhere since it was read.
    Changed,
    /// 内容写错了，没有保存。 / The content is not valid and was not saved.
    Invalid {
        line: Option<usize>,
        message: String,
    },
}

impl From<io::Error> for ShelfError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

type Outcome<T> = Result<T, ShelfError>;

/// 看过、还没装的包。 / A package that was looked at and not installed.
#[derive(Clone, Debug)]
pub struct Draft {
    /// 读不出来时是空的，下面几项也是。 / Empty when unreadable, like those below.
    pub id: String,
    pub name: String,
    pub version: String,
    pub authors: Vec<String>,
    pub description: String,
    pub targets: Vec<String>,
    pub bytes: u64,
    pub sha256: String,
    /// 装不上的原因。只差前置插件的照样可以装，前置接着装就行。
    /// Why it would not load. One that only lacks other plugins may be installed first.
    pub problem: Option<SkipReason>,
    pub detail: Option<String>,
    pub facts: Option<PluginFacts>,
    /// 会换掉的版本。 / The version it replaces.
    pub replaces: Option<String>,
    /// 比装着的旧。 / Older than the installed one.
    pub downgrade: bool,
    pub missing: Vec<String>,
}

impl Draft {
    pub fn installable(&self) -> bool {
        matches!(self.problem, None | Some(SkipReason::Dependency))
    }
}

/// 装好了什么。 / What was installed.
#[derive(Debug, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub version: String,
    /// 换下来的版本，新装的没有。 / The version it replaced, none for a new plugin.
    pub replaced: Option<String>,
}

/// 删掉了什么。 / What was removed.
#[derive(Debug, PartialEq, Eq)]
pub struct Removed {
    pub id: String,
    pub version: String,
}

/// 重启后会变成什么样。 / What a restart will do to a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pending {
    Install,
    Update,
    Remove,
    On,
    Off,
}

/// 服主留下的开关。 / The switches an owner left.
#[derive(Default)]
pub(crate) struct Mark {
    pub off: bool,
    pub code: bool,
    /// 程序只删散装的那份：删的时候断过电，再来一次也不会删到顶上来的 zip。
    /// Only the loose program goes. Should the power fail while it does, doing it over never takes
    /// the zip that came to replace it.
    pub folder: bool,
    pub data: bool,
}

impl Mark {
    pub fn read(plugins: &Path, id: &str) -> Self {
        if !valid_id(id) {
            return Self::default();
        }
        let mut mark = Self {
            off: is_file(&plugins.join(format!("{id}.off"))),
            ..Self::default()
        };
        let path = plugins.join(format!("{id}.remove"));
        if is_file(&path) {
            let text = fs::read_to_string(path).unwrap_or_default();
            // 一个词也没有就是删程序；既说了 `code` 又说了 `folder`，按 `code`。
            // No word at all means the program. With both `code` and `folder`, `code` it is.
            mark.code = text.trim().is_empty();
            for word in text.split_whitespace() {
                mark.code |= word == "code" || word == "folder";
                mark.folder |= word == "folder";
                mark.data |= word == "data";
            }
            mark.folder &= !text.split_whitespace().any(|word| word == "code");
        }
        mark
    }
}

fn is_file(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// 一个 zip 和它的版本。 / A zip and its version.
type Package = (PathBuf, Option<Version>);

/// 一个 `plugins/` 目录。 / A `plugins/` directory.
#[derive(Clone, Debug)]
pub struct Shelf {
    plugins: PathBuf,
}

impl Shelf {
    pub fn new(plugins: &Path) -> Self {
        Self {
            plugins: plugins.to_owned(),
        }
    }

    /// 放收到的包的目录，顺便清掉过期的。和 `plugins/` 在同一个盘上，装的时候改个名就行。
    /// Where received packages go, after clearing out old ones. It is on the same disk as
    /// `plugins/`, so installing is a rename.
    pub fn incoming(&self) -> io::Result<PathBuf> {
        fs::create_dir_all(&self.plugins)?;
        let folder = self.own_folder(INCOMING)?;
        self.clear_incoming();
        Ok(folder)
    }

    fn own_folder(&self, name: &str) -> io::Result<PathBuf> {
        let folder = self.plugins.join(name);
        match fs::create_dir(&folder) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        if folder.symlink_metadata()?.is_dir() {
            Ok(folder)
        } else {
            Err(io::Error::other(format!(
                "{} is not a folder",
                folder.display()
            )))
        }
    }

    /// 盘上现在的样子，和下次开服会装的一样。 / What is on disk now, as the next start will see it.
    pub fn list(&self) -> io::Result<Vec<PluginInfo>> {
        crate::try_scan(&self.plugins)
    }

    /// 看一个包能不能装，不加载，也不改任何东西。
    /// See whether a package can be installed, without loading it or changing anything.
    pub fn inspect(&self, package: &Path) -> Outcome<Draft> {
        let mut seen = examine::Seen::default();
        let sha256 = package::fresh_digest(package)?;
        let bytes = package.metadata()?.len();
        let fault = examine::examine(package, &mut seen).err();
        let mut draft = Draft {
            id: String::new(),
            name: String::new(),
            version: String::new(),
            authors: Vec::new(),
            description: String::new(),
            targets: seen.targets,
            bytes,
            sha256,
            problem: None,
            detail: None,
            facts: None,
            replaces: None,
            downgrade: false,
            missing: Vec::new(),
        };
        if let Some(fault) = fault {
            draft.problem = Some(fault.reason);
            draft.detail = Some(fault.detail);
            draft.facts = Some(fault.facts);
        }
        let Some(manifest) = seen.manifest else {
            return Ok(draft);
        };
        let installed = self.list()?;
        draft.missing = manifest
            .dependencies
            .iter()
            .filter(|(id, requirement)| {
                !installed.iter().any(|other| {
                    let version = other.version.parse::<Version>();
                    other.id == **id
                        && other.state == crate::PluginState::Ready
                        && version.is_ok_and(|version| requirement.matches(&version))
                })
            })
            .map(|(id, _)| id.clone())
            .collect();
        if let Some(old) = current(&installed, &manifest.id) {
            draft.replaces = (!old.version.is_empty()).then(|| old.version.clone());
            let version = old.version.parse::<Version>();
            draft.downgrade = version.is_ok_and(|version| manifest.version < version);
        }
        if draft.problem.is_none() && self.is_loose(&manifest.id) {
            draft.problem = Some(SkipReason::DuplicateId);
            draft.detail = Some(format!("{} is installed as a folder", manifest.id));
            draft.facts = Some(PluginFacts::DuplicateId {
                other: manifest.id.clone(),
                other_version: draft.replaces.clone().unwrap_or_default(),
            });
        }
        if draft.problem.is_none() && !draft.missing.is_empty() {
            // 借装载时的那套说法：当它已经放进来了，看它差什么。
            // Reuse the loader's wording, as if the package were already there.
            let mut info = PluginInfo::from_manifest(
                Some(&manifest),
                &manifest.id,
                PluginSource::Archive {
                    path: package.to_owned(),
                    target: crate::TARGET,
                },
                crate::PluginState::Skipped {
                    reason: SkipReason::Dependency,
                    detail: format!("requires {}", draft.missing.join(", ")),
                },
            );
            let mut others = installed;
            let mut all: Vec<_> = others.iter_mut().filter(|o| o.id != info.id).collect();
            all.push(&mut info);
            crate::facts::explain(&mut all);
            draft.problem = Some(SkipReason::Dependency);
            draft.facts = info.facts;
            draft.detail = Some(format!("requires {}", draft.missing.join(", ")));
        }
        draft.id = manifest.id;
        draft.name = manifest.name;
        draft.version = manifest.version.to_string();
        draft.authors = manifest.authors;
        draft.description = manifest.description;
        Ok(draft)
    }

    /// 散装在 `plugins/<id>/` 里，而且没有等着删。 / Loose in `plugins/<id>/`, not about to go.
    fn is_loose(&self, id: &str) -> bool {
        exists(&self.plugins.join(id).join("plugin.toml")) && !Mark::read(&self.plugins, id).code
    }

    /// 装上或换掉。`package` 要在 [`Self::incoming`] 里，`draft` 是看它时给的那份；装好以后包已经
    /// 不在原处。
    ///
    /// 随时断电、哪一步失败，下次开服用的都是完整的旧包或者完整的新包：多余的几份先收走，旧包在
    /// `.trash/` 里留一份、改成要用的名字，最后一步才换上新的，那以后不会再失败。
    ///
    /// Install or replace. `package` must be in [`Self::incoming`] and `draft` is what looking at
    /// it gave. The package is moved away.
    ///
    /// Whenever the power goes out or a step fails, the next start uses either the whole old
    /// package or the whole new one. Spare copies are cleared away first, the old package is kept in
    /// `.trash/` and takes the final name, and the new one replaces it as the last step, after which
    /// nothing can fail.
    pub fn install(&self, package: &Path, draft: &Draft) -> Outcome<Installed> {
        let id = &draft.id;
        match package::fresh_digest(package) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            Ok(digest) if digest == draft.sha256 && draft.installable() => {}
            // 放太久被清掉的也算。 / So does one that was cleared away for its age.
            _ => return Err(ShelfError::PackageChanged),
        }
        if self.is_loose(id) {
            return Err(ShelfError::Loose);
        }
        let mut spare = self.packages_of(id)?;
        let target = self.place(id, &draft.version, &spare)?;
        sync_file(package)?;
        let old = spare.pop();
        let new = old.is_none() && !exists(&self.plugins.join(id).join("plugin.toml"));
        let mut replaced = None;
        if let Some((path, version)) = old {
            replaced = version.map(|version| version.to_string());
            let trash = self.trash(id, replaced.as_deref().unwrap_or_default())?;
            for (path, _) in &spare {
                fs::rename(path, trash.join(file_name(path)))?;
            }
            let kept = trash.join(file_name(&path));
            if fs::hard_link(&path, &kept).is_err() {
                fs::copy(&path, &kept)?;
                sync_file(&kept)?;
            }
            if path != target {
                fs::rename(&path, &target)?;
            }
        }
        self.settle_marks(id, new)?;
        sync_folder(&self.plugins);
        fs::rename(package, &target)?;
        sync_folder(&self.plugins);
        Ok(Installed {
            id: id.clone(),
            version: draft.version.clone(),
            replaced,
        })
    }

    /// 装到哪个文件名上：`<id>.zip`，被别的插件占着就带上版本。
    /// The file name to install to: `<id>.zip`, with the version when another plugin has that.
    fn place(&self, id: &str, version: &str, ours: &[Package]) -> Outcome<PathBuf> {
        let names = [format!("{id}.zip"), format!("{id}-{version}.zip")];
        let mut all = Vec::new();
        for entry in fs::read_dir(&self.plugins)? {
            all.push(entry?.path());
        }
        for name in &names {
            let path = self.plugins.join(name);
            // 有的系统不分大小写，占着的可能写成别的样子。先找一模一样的：分大小写时 `SHOP.zip` 是
            // 自己的，不等于 `shop.zip` 也是。
            // Where case does not count, what is there may be spelled differently. An exact match
            // comes first: where case counts, owning `SHOP.zip` says nothing about `shop.zip`.
            let alike = |other: &&PathBuf| file_name(other).eq_ignore_ascii_case(name);
            let holder = all.iter().find(|other| **other == path);
            let holder = holder.or_else(|| all.iter().find(alike));
            let own = holder.is_some_and(|holder| ours.iter().any(|(path, _)| path == holder));
            if own || !exists(&path) {
                return Ok(path);
            }
        }
        let [name, _] = names;
        Err(ShelfError::NameTaken(name))
    }

    /// 换上新的之前收拾开关：原来没装的，剩下的 `.off` 不算数；说过要删程序的不删了，数据照删。
    /// Put the switches right before the new package is in place: a leftover `.off` of a plugin that
    /// was not there does not count, and the program is no longer to be removed, though its data
    /// still is.
    fn settle_marks(&self, id: &str, new: bool) -> io::Result<()> {
        if new {
            remove_file(&self.plugins.join(format!("{id}.off")))?;
        }
        let mark = Mark::read(&self.plugins, id);
        // 散装的那份还等着下次开服删，那时这个包就顶上了。
        // The loose one still waits for the next start, when this package takes over.
        if mark.code {
            let loose = exists(&self.plugins.join(id).join("plugin.toml"));
            self.write_removal(id, loose.then_some("folder"), mark.data)?;
        }
        Ok(())
    }

    /// 关掉或打开，下次开服算数。数据都留着，正在跑的不动。
    /// Turn off or on from the next start. The data stays and a running plugin is left alone.
    pub fn set_on(&self, id: &str, on: bool) -> Outcome<()> {
        if !valid_id(id) {
            return Err(ShelfError::NotFound);
        }
        let path = self.plugins.join(format!("{id}.off"));
        if on {
            remove_file(&path)?;
        } else {
            let listed = self.list()?;
            current(&listed, id).ok_or(ShelfError::NotFound)?;
            if !is_file(&path) {
                File::create_new(&path)?;
            }
        }
        sync_folder(&self.plugins);
        Ok(())
    }

    /// 删掉一个插件，东西都挪进 `.trash/`。`file` 要和 [`Self::list`] 里的一模一样，不拿来拼路径。
    ///
    /// 服务器在跑时，zip 当场挪走，它的库是从缓存里打开的；散装目录和数据留到下次开服前，插件关服时
    /// 还要往里写。
    ///
    /// Remove a plugin by moving it to `.trash/`. `file` has to match one of [`Self::list`] and is
    /// never made into a path. While the server runs a zip moves at once, since its library is open
    /// from the cache; a loose directory and data wait for the next start, because the plugin still
    /// writes there as it stops.
    pub fn remove(&self, file: &str, keep_data: bool, running: bool) -> Outcome<Removed> {
        let listed = self.list()?;
        let mut same = listed.iter().filter(|info| info.file() == file);
        let info = match (same.next(), same.next()) {
            (Some(info), None) => info,
            _ => return Err(ShelfError::NotFound),
        };
        let id = &info.id;
        // 不是在用的那份：旧版本，几份一样的，还有名字相同的坏包。数据和开关是在用的那份的。
        // Not the one in use: an older version, one of several equals, or a broken package that
        // merely has the name. Data and switches belong to the one in use.
        let spare = info.state.skipped() == Some(SkipReason::DuplicateId)
            || current(&listed, id).is_some_and(|used| used.file() != file);
        let loose = matches!(info.source, PluginSource::Directory { .. });
        let home = file == id && valid_id(id);
        let data = !keep_data && !spare && valid_id(id);
        // 先前说过要删的还算数。 / What was asked for before still counts.
        let mark = Mark::read(&self.plugins, id);
        let asked = match &mark {
            Mark { folder: true, .. } => Some("folder"),
            Mark { code: true, .. } => Some("code"),
            _ => None,
        };
        if running && loose && home && !spare && !info.version.is_empty() {
            self.write_removal(id, asked.or(Some("folder")), data || mark.data)?;
        } else {
            let trash = self.trash(id, &info.version)?;
            let path = info.source.path();
            if loose {
                move_program(path, &trash)?;
            } else {
                fs::rename(path, trash.join(file))?;
            }
            if data && running {
                self.write_removal(id, asked, true)?;
            } else if data {
                self.move_data(id, &trash)?;
            }
            // 名字不对的散装目录不放数据，整个拿走。 / A misnamed directory holds no data to keep.
            if loose && !home && !keep_data && exists(path) {
                fs::rename(path, trash.join(file))?;
            }
        }
        // 还剩别的几份时开关留着，不然关掉的插件换成旧版又开了。
        // The switch stays while other copies do, or an older one would come up in its place.
        let last = !listed
            .iter()
            .any(|other| other.id == *id && other.file() != file);
        if last && valid_id(id) {
            remove_file(&self.plugins.join(format!("{id}.off")))?;
        }
        sync_folder(&self.plugins);
        Ok(Removed {
            id: id.clone(),
            version: info.version.clone(),
        })
    }

    /// `.trash/` 里一个新的文件夹。 / A new folder in `.trash/`.
    fn trash(&self, id: &str, version: &str) -> io::Result<PathBuf> {
        let id = if valid_id(id) { id } else { "unknown" };
        let version = if version.is_empty() { "0" } else { version };
        let root = self.own_folder(TRASH)?;
        let mut at = now_ms();
        loop {
            let folder = root.join(format!("{id}-{version}-{at}"));
            match fs::create_dir(&folder) {
                Ok(()) => return Ok(folder),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => at += 1,
                Err(error) => return Err(error),
            }
        }
    }

    /// 配置和数据，还有开发重启带过去的状态。 / Config and data, and carried dev state.
    fn move_data(&self, id: &str, trash: &Path) -> io::Result<()> {
        let home = self.plugins.join(id);
        if exists(&home) {
            fs::rename(home, trash.join("data"))?;
        }
        remove_file(&self.plugins.join(DEV_STATE_DIR).join(format!("{id}.bin")))
    }

    /// 写下次开服前要删什么；都不删就把它去掉。写好再换上去，断电也不会剩下半个。
    /// Write what to remove before the next start, or nothing to call it off. It is swapped in
    /// whole.
    fn write_removal(&self, id: &str, code: Option<&str>, data: bool) -> io::Result<()> {
        let path = self.plugins.join(format!("{id}.remove"));
        let text = match (code, data) {
            (Some(code), true) => format!("{code}\ndata\n"),
            (Some(code), false) => format!("{code}\n"),
            (None, true) => "data\n".to_owned(),
            (None, false) => return remove_file(&path),
        };
        let mut file = tempfile::NamedTempFile::new_in(self.own_folder(INCOMING)?)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(&path)?;
        Ok(())
    }

    /// 开服装插件之前：照 `.remove` 删，清掉过期的。没做成的留着标记，那个插件这次不装。
    /// Before plugins are loaded: carry out the `.remove`s and clear out what is too old. One that
    /// fails keeps its mark, and that plugin is not loaded this time.
    pub(crate) fn settle(&self) {
        let entries = fs::read_dir(&self.plugins).into_iter().flatten().flatten();
        let marked: Vec<String> = entries
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                name.strip_suffix(".remove").map(str::to_owned)
            })
            .filter(|id| valid_id(id))
            .collect();
        for id in marked {
            let mark = Mark::read(&self.plugins, &id);
            if !mark.code && !mark.data {
                continue;
            }
            match self.carry_out(&id, &mark) {
                Ok(()) => {
                    tracing::info!(plugin = %id, "removed a plugin as asked before this start")
                }
                Err(error) => error!(plugin = %id, %error, "cannot remove the plugin"),
            }
        }
        self.clear_incoming();
        self.clear_trash();
    }

    fn carry_out(&self, id: &str, mark: &Mark) -> io::Result<()> {
        let home = self.plugins.join(id);
        // 标记还在，扫描时就看不到要删的那份，所以先问清单里写的。
        // While marked, a scan leaves out what is to go, so the packages are asked directly.
        let packages = if !mark.code || mark.folder || exists(&home.join("plugin.toml")) {
            Vec::new()
        } else {
            self.packages_of(id)?
        };
        let version = packages.last().and_then(|(_, version)| version.as_ref());
        let trash = self.trash(id, &version.map(Version::to_string).unwrap_or_default())?;
        if mark.code {
            for (path, _) in &packages {
                fs::rename(path, trash.join(file_name(path)))?;
            }
            move_program(&home, &trash)?;
        }
        if mark.data {
            self.move_data(id, &trash)?;
        }
        remove_file(&self.plugins.join(format!("{id}.remove")))?;
        // 什么也没拿走就不留空文件夹。 / Leave no empty folder when nothing was taken.
        let _ = fs::remove_dir(trash);
        sync_folder(&self.plugins);
        Ok(())
    }

    /// 这个 id 的全部 zip，在用的那份在最后。读不出来的看文件名，版本是空的。
    /// Every zip of this id, the one in use last. Unreadable ones go by their file name and have no
    /// version.
    fn packages_of(&self, id: &str) -> io::Result<Vec<Package>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.plugins)? {
            let path = entry?.path();
            let zip = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
            if !zip || !path.is_file() {
                continue;
            }
            match package::Archive::open(&path) {
                Ok((_, manifest)) if manifest.id == id => {
                    found.push((path, Some(manifest.version)));
                }
                Err(_) if path.file_stem().is_some_and(|stem| stem == id) => {
                    found.push((path, None));
                }
                _ => {}
            }
        }
        found.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
        Ok(found)
    }

    fn clear_incoming(&self) {
        let folder = self.plugins.join(INCOMING);
        if !folder.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return;
        }
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let age = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .map(|at| at.elapsed().unwrap_or_default());
            if age.is_ok_and(|age| age > KEEP_INCOMING) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn clear_trash(&self) {
        let folder = self.plugins.join(TRASH);
        if !folder.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return;
        }
        let limit = now_ms().saturating_sub(KEEP_TRASH.as_millis() as u64);
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            // 时间写在名字里，只认自己放的。 / The name holds the time; only our own are touched.
            let name = entry.file_name();
            let at = name
                .to_str()
                .and_then(|name| name.rsplit('-').next()?.parse::<u64>().ok());
            if at.is_some_and(|at| at < limit) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// `plugins/` 里放错的东西。 / Things in `plugins/` that do not belong there.
    pub fn strays(&self) -> Vec<Stray> {
        let mut strays: Vec<_> = fs::read_dir(&self.plugins)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let file = file_name(&path);
                let meta = entry.metadata().ok()?;
                let why = if meta.is_file() {
                    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
                        "jar" => StrayKind::Bukkit,
                        "so" | "dll" | "dylib" => StrayKind::Library,
                        _ => return None,
                    }
                } else {
                    // 多包了一层的：自己没有清单，里面那个文件夹有。
                    // One folder too many: no manifest here, but one inside a folder below.
                    let nested = |inner: fs::DirEntry| is_file(&inner.path().join("plugin.toml"));
                    let extra = meta.is_dir()
                        && !file.starts_with('.')
                        && !exists(&path.join("plugin.toml"))
                        && fs::read_dir(&path).ok()?.flatten().take(64).any(nested);
                    extra.then_some(StrayKind::Folder)?
                };
                Some(Stray { file, why })
            })
            .collect();
        strays.sort_by(|a, b| a.file.cmp(&b.file));
        strays.truncate(100);
        strays
    }
}

/// `plugins/` 里不是插件的一样东西。 / Something in `plugins/` that is no plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Stray {
    pub file: String,
    pub why: StrayKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StrayKind {
    /// Bukkit / Paper 的 `.jar`。
    Bukkit,
    /// 单独一个动态库，没有清单。 / A bare library without a manifest.
    Library,
    /// 插件在里面那一层文件夹里。 / The plugin is one folder further in.
    Folder,
}

/// 同一个 id 的几份里正在用的那份。 / The one in use of several with an id.
fn current<'a>(listed: &'a [PluginInfo], id: &str) -> Option<&'a PluginInfo> {
    let all = listed.iter().filter(|info| info.id == id);
    all.min_by_key(|info| {
        let spare = info.state.skipped() == Some(SkipReason::DuplicateId);
        (spare, info.version.is_empty())
    })
}

/// 装载时的样子和盘上现在的样子差在哪。`running` 里每个一项，后面是只在盘上有的。
///
/// 不另外记账，所以手动拷进来、删掉的也认得出。
///
/// How the plugins as loaded differ from what is on disk: one entry per running plugin, then those
/// only on disk. Nothing is recorded anywhere, so changes made by hand count as well.
pub fn pending(running: Vec<PluginInfo>, disk: Vec<PluginInfo>) -> Vec<Compared> {
    // 同一个 id 里不是在用的那份：旧版本，或者名字相同的坏包。它们各看各的文件。
    // Not the one in use of its id: an older version, or a broken package that merely has the name.
    // Each of those is followed by its own file.
    let is_spare = |all: &[PluginInfo], info: &PluginInfo| {
        current(all, &info.id).is_some_and(|used| used.file() != info.file())
    };
    let mut compared: Vec<_> = running
        .iter()
        .filter_map(|info| {
            let used = current(&disk, &info.id);
            let spare = is_spare(&running, info);
            let now = if spare {
                disk.iter().find(|other| other.file() == info.file())
            } else {
                used
            };
            // 在用的那份删掉以后轮到它了，已经写在那一项上。
            // It takes over from the one in use, whose entry says so already.
            if spare && now.is_some_and(|now| used.is_some_and(|used| used.file() == now.file())) {
                return None;
            }
            let was_off = info.state.skipped() == Some(SkipReason::TurnedOff);
            let is_off = |now: &PluginInfo| now.state.skipped() == Some(SkipReason::TurnedOff);
            let pending = match now {
                None => Some(Pending::Remove),
                Some(_) if spare => None,
                Some(now) if is_off(now) => (!was_off).then_some(Pending::Off),
                Some(_) if was_off => Some(Pending::On),
                Some(now) if now.digest != info.digest => Some(Pending::Update),
                Some(_) => None,
            };
            Some(Compared {
                info: info.clone(),
                pending,
                file: now.map_or_else(|| info.file(), PluginInfo::file),
                next: now
                    .filter(|_| pending == Some(Pending::Update))
                    .map(|now| now.version.clone()),
            })
        })
        .collect();
    let spares: Vec<bool> = disk.iter().map(|info| is_spare(&disk, info)).collect();
    for (info, spare) in disk.into_iter().zip(spares) {
        let known = if spare {
            compared.iter().any(|other| other.file == info.file())
        } else {
            running.iter().any(|other| other.id == info.id)
        };
        if !known {
            let off = info.state.skipped() == Some(SkipReason::TurnedOff);
            compared.push(Compared {
                file: info.file(),
                info,
                pending: (!spare && !off).then_some(Pending::Install),
                next: None,
            });
        }
    }
    compared
}

/// 一个插件和它重启后的变化。 / A plugin and what a restart will do to it.
#[derive(Debug)]
pub struct Compared {
    pub info: PluginInfo,
    pub pending: Option<Pending>,
    /// 现在盘上的文件名。 / Its file name on disk now.
    pub file: String,
    /// 换上来的版本。 / The version that will replace it.
    pub next: Option<String>,
}

fn move_program(home: &Path, trash: &Path) -> io::Result<()> {
    // 开发时会放一个链接，指着自己的工程。只拿走链接，不进去动里面的。
    // In development this may be a link to a project. Take the link and leave the project alone.
    if home.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
        return fs::rename(home, trash.join("link"));
    }
    for name in PROGRAM {
        let path = home.join(name);
        if exists(&path) {
            fs::rename(path, trash.join(name))?;
        }
    }
    Ok(())
}

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// 内容先落盘再改名，断电以后才不会剩下一个空文件。
/// Content reaches the disk before the rename, or a power cut could leave an empty file.
fn sync_file(path: &Path) -> io::Result<()> {
    // Windows 要能写才让刷。 / Windows flushes only what is open for writing.
    fs::OpenOptions::new().write(true).open(path)?.sync_all()
}

/// 改名、新建也写到盘上，断电以后不会倒回去。Windows 没有这个动作，也不需要。
/// Get renames and new files onto the disk so that they survive a power cut. Windows neither has
/// nor needs this.
fn sync_folder(path: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = File::open(path) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
}
