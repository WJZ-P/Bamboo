//! 看和改插件自己目录里的配置文件。
//!
//! 每一层文件夹都从打开着的上一层里打开，不跟链接，所以检查完到动手之间就算有人把哪一层换成链接，
//! 也走不到外面去。名字只认列表里有的。配置里可能有密钥，内容不进日志，报错也只交给改的人看。
//!
//! Showing and editing the config files in a plugin's own directory.
//!
//! Each folder is opened from the open one above it and links are not followed, so swapping one
//! for a link between the check and the use leads nowhere. Only names from the listing are taken.
//! Config may hold secrets: content never reaches the log, and errors go to the person editing.

use std::io::{self, Read, Write};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, File, OpenOptions},
};
use sha2::{Digest, Sha256};

use super::{PROGRAM, Shelf, ShelfError, valid_id};

/// 能在界面里改的最大多大。 / The largest file that can be edited.
pub const MAX_CONFIG_BYTES: u64 = 256 * 1024;
const MAX_DEPTH: usize = 3;
const MAX_FILES: usize = 200;
/// 数据文件多的插件也不能把一次列表拖太久。 / Keeps a plugin with many data files quick to list.
const MAX_SEEN: usize = 10_000;
const BOM: &str = "\u{feff}";

/// 插件目录里的一个文件。 / A file in a plugin's directory.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ConfigFile {
    /// 相对插件自己的目录，用 `/` 隔开。 / Relative to the plugin's directory, with `/`.
    pub name: String,
    pub bytes: u64,
    pub editable: bool,
    /// 存之前会看写没写错。YAML 手边没有解析器，照原样存，界面要说一声。
    /// Saving looks for mistakes first. There is no parser at hand for YAML, which is saved as it
    /// is; a front end should say so.
    pub checked: bool,
}

#[derive(Clone, Copy)]
enum Format {
    Toml,
    Json,
    /// 手边没有解析器，照原样存。 / No parser at hand, saved as it is.
    Yaml,
    Properties,
}

impl Format {
    fn of(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "toml" => Some(Self::Toml),
            "json" => Some(Self::Json),
            "yml" | "yaml" => Some(Self::Yaml),
            "properties" => Some(Self::Properties),
            _ => None,
        }
    }

    fn check(self, text: &str) -> Result<(), ShelfError> {
        let wrong = |line, message| Err(ShelfError::Invalid { line, message });
        match self {
            Self::Toml => match text.parse::<toml::Table>() {
                Ok(_) => Ok(()),
                Err(error) => {
                    let line = error
                        .span()
                        .and_then(|span| Some(text.get(..span.start)?.matches('\n').count() + 1));
                    wrong(line, error.message().to_owned())
                }
            },
            Self::Json => match serde_json::from_str::<serde::de::IgnoredAny>(text) {
                Ok(_) => Ok(()),
                Err(error) => wrong(
                    Some(error.line()).filter(|&line| line > 0),
                    error.to_string(),
                ),
            },
            Self::Yaml => Ok(()),
            Self::Properties => {
                for (index, line) in text.lines().enumerate() {
                    if !line.trim_start().starts_with(['#', '!']) && bad_escape(line) {
                        let message = "\\u needs four hexadecimal digits".to_owned();
                        return wrong(Some(index + 1), message);
                    }
                }
                Ok(())
            }
        }
    }
}

/// `\u` 后面不是四位十六进制：Java 读到它就整个文件都不要了。
/// A `\u` without four hexadecimal digits, for which Java gives up on the whole file.
fn bad_escape(line: &str) -> bool {
    let mut rest = line.as_bytes();
    while let Some(at) = rest.iter().position(|&byte| byte == b'\\') {
        rest = &rest[at + 1..];
        if rest.first() == Some(&b'u') {
            let digits = rest.get(1..5);
            if !digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)) {
                return true;
            }
        }
        rest = rest.get(1..).unwrap_or_default();
    }
    false
}

impl Shelf {
    /// 插件目录里的文件，三层以内。程序的部分和点开头的不列。
    /// The files in a plugin's directory, up to three levels, without its program or dotfiles.
    pub fn files(&self, id: &str) -> Result<Vec<ConfigFile>, ShelfError> {
        let mut found = Vec::new();
        let Some(home) = self.home(id)? else {
            return Ok(found);
        };
        walk(&home, "", 1, &mut 0, &mut found)?;
        found.sort_by(|a, b| {
            let depth = |file: &ConfigFile| (!file.editable, file.name.matches('/').count());
            depth(a).cmp(&depth(b)).then_with(|| a.name.cmp(&b.name))
        });
        found.truncate(MAX_FILES);
        Ok(found)
    }

    /// 内容和它的 SHA-256，存的时候要带上。开头的 BOM 不给，存的时候会放回去。
    /// The content and its SHA-256, which saving asks for. A leading BOM is left out here and put
    /// back when saving.
    pub fn read(&self, id: &str, name: &str) -> Result<(String, String), ShelfError> {
        let (folder, leaf, _) = self.find(id, name)?;
        let bytes = read(&mut open(&folder, &leaf)?)?;
        let hash = hash(&bytes);
        let text = String::from_utf8(bytes).map_err(|_| ShelfError::NotEditable)?;
        let text = text.strip_prefix(BOM).map(str::to_owned).unwrap_or(text);
        Ok((text, hash))
    }

    /// 存下来，返回新的 SHA-256。`seen` 是读到时的；别处改过、内容写错了都不存。换行、BOM 和权限
    /// 照原来的。
    ///
    /// Save and return the new SHA-256. `seen` is what reading gave. Nothing is saved when the file
    /// changed since or the content is not valid. Line endings, BOM and permissions stay as before.
    pub fn write(
        &self,
        id: &str,
        name: &str,
        text: &str,
        seen: &str,
    ) -> Result<String, ShelfError> {
        let (folder, leaf, format) = self.find(id, name)?;
        let mut file = open(&folder, &leaf)?;
        let before = read(&mut file)?;
        if hash(&before) != seen {
            return Err(ShelfError::Changed);
        }
        let text = text.strip_prefix(BOM).unwrap_or(text);
        format.check(text)?;
        let bytes = like(&before, text);
        if bytes.len() as u64 > MAX_CONFIG_BYTES {
            return Err(ShelfError::TooLarge);
        }
        if bytes == before {
            return Ok(seen.to_owned());
        }
        let permissions = file.metadata()?.permissions();
        drop(file);
        let staged = Staged::new(&folder, &leaf)?;
        // 权限先弄对再写内容，里面可能有密钥。 / Permissions first: the content may be secret.
        staged.file.set_permissions(permissions)?;
        (&staged.file).write_all(&bytes)?;
        staged.file.sync_all()?;
        // 写盘要一会儿，换上去之前再看一眼。 / Writing took a moment, so look once more.
        if hash(&read(&mut open(&folder, &leaf)?)?) != seen {
            return Err(ShelfError::Changed);
        }
        staged.publish(&leaf)?;
        Ok(hash(&bytes))
    }

    /// 插件自己的目录；还没有就是空的。 / The plugin's own directory, if there is one yet.
    fn home(&self, id: &str) -> Result<Option<Dir>, ShelfError> {
        if !valid_id(id) {
            return Err(ShelfError::NotFound);
        }
        let plugins = match Dir::open_ambient_dir(&self.plugins, ambient_authority()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            plugins => plugins?,
        };
        match plugins.symlink_metadata(id) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Ok(meta) if !meta.is_dir() => Err(ShelfError::NotEditable),
            _ => Ok(Some(plugins.open_dir_nofollow(id)?)),
        }
    }

    /// 打开它所在的文件夹。 / Open the folder it is in.
    fn find(&self, id: &str, name: &str) -> Result<(Dir, String, Format), ShelfError> {
        let files = self.files(id)?;
        let listed = files.iter().find(|file| file.name == name);
        let listed = listed.ok_or(ShelfError::NotFound)?;
        let format = Format::of(name).filter(|_| listed.editable);
        let format = format.ok_or(if listed.bytes > MAX_CONFIG_BYTES {
            ShelfError::TooLarge
        } else {
            ShelfError::NotEditable
        })?;
        let mut folder = self.home(id)?.ok_or(ShelfError::NotFound)?;
        let mut parts: Vec<&str> = name.split('/').collect();
        let leaf = parts.pop().ok_or(ShelfError::NotFound)?;
        for part in parts {
            folder = folder.open_dir_nofollow(part)?;
        }
        Ok((folder, leaf.to_owned(), format))
    }
}

fn walk(
    folder: &Dir,
    prefix: &str,
    depth: usize,
    seen: &mut usize,
    found: &mut Vec<ConfigFile>,
) -> io::Result<()> {
    for entry in folder.entries()? {
        *seen += 1;
        if *seen > MAX_SEEN {
            return Ok(());
        }
        // 刚被插件删掉的跳过。 / Skip what the plugin just deleted.
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let program = depth == 1 && PROGRAM.contains(&name.to_lowercase().as_str());
        // 反斜杠、冒号在 Windows 上另有意思。 / On Windows `\` and `:` mean something else.
        if name.starts_with('.') || name.contains(['\\', ':', '/']) || program {
            continue;
        }
        let Ok(meta) = folder.symlink_metadata(&name) else {
            continue;
        };
        let path = format!("{prefix}{name}");
        if meta.is_dir() {
            if depth < MAX_DEPTH
                && let Ok(inner) = folder.open_dir_nofollow(&name)
            {
                walk(&inner, &format!("{path}/"), depth + 1, seen, found)?;
            }
        } else if meta.is_file() {
            let format = Format::of(&name).filter(|_| meta.len() <= MAX_CONFIG_BYTES);
            found.push(ConfigFile {
                editable: format.is_some(),
                checked: format.is_some_and(|format| !matches!(format, Format::Yaml)),
                name: path,
                bytes: meta.len(),
            });
        }
    }
    Ok(())
}

fn open(folder: &Dir, name: &str) -> Result<File, ShelfError> {
    // 先看再开：管道一打开就会卡住。 / Look first: opening a pipe would block.
    if !folder.symlink_metadata(name)?.is_file() {
        return Err(ShelfError::NotEditable);
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = folder.open_with(name, &options)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(ShelfError::NotEditable)
    }
}

fn read(file: &mut File) -> Result<Vec<u8>, ShelfError> {
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ShelfError::TooLarge);
    }
    Ok(bytes)
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// 网页的输入框只给 `\n`，也不会带 BOM；原来是什么样就放回什么样。
/// Text boxes give plain `\n` and no BOM; put back what the file had.
fn like(before: &[u8], text: &str) -> Vec<u8> {
    let windows = !text.contains('\r')
        && before.contains(&b'\n')
        && before
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'\n')
            .all(|(at, _)| at > 0 && before[at - 1] == b'\r');
    let mut bytes = Vec::with_capacity(text.len() + BOM.len());
    if before.starts_with(BOM.as_bytes()) {
        bytes.extend(BOM.as_bytes());
    }
    if windows {
        bytes.extend(text.replace('\n', "\r\n").as_bytes());
    } else {
        bytes.extend(text.as_bytes());
    }
    bytes
}

/// 写到一半的新内容，没换上去就删掉。 / New content being written, deleted unless published.
struct Staged<'a> {
    folder: &'a Dir,
    name: String,
    file: File,
    done: bool,
}

impl<'a> Staged<'a> {
    fn new(folder: &'a Dir, leaf: &str) -> io::Result<Self> {
        // 名字固定：上次断电剩下的正好盖掉，不会越积越多。
        // A fixed name: whatever a power cut left behind is replaced and does not pile up.
        let name = format!(".{leaf}.bamboo-tmp");
        match folder.remove_file(&name) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        #[cfg(unix)]
        cap_std::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = folder.open_with(&name, &options)?;
        Ok(Self {
            folder,
            name,
            file,
            done: false,
        })
    }

    fn publish(mut self, leaf: &str) -> io::Result<()> {
        self.folder.rename(&self.name, self.folder, leaf)?;
        self.done = true;
        #[cfg(unix)]
        self.folder.open(".")?.sync_all()?;
        Ok(())
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.folder.remove_file(&self.name);
        }
    }
}
