use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, RwLock},
};

use crate::config::Limits;
use bamboo_plugin::abi;
use tempfile::NamedTempFile;

pub type Point = [i32; 3];
pub type PlayerUuid = [u64; 2];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Builder {
    pub uuid: PlayerUuid,
    // A revocation label, never the identity used to grant access.
    pub name: String,
}

pub enum ClaimEdit<'a> {
    Trust(Builder),
    Revoke(&'a str),
    DenyGuestInteraction(bool),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Dimension {
    #[serde(rename = "minecraft:overworld")]
    Overworld,
    #[serde(rename = "minecraft:the_nether")]
    Nether,
    #[serde(rename = "minecraft:the_end")]
    End,
}

impl Dimension {
    // Bamboo 1.3 passes DimId::index() in player snapshots and block events.
    // Store names rather than runtime handles.
    pub fn from_handle(id: abi::Handle) -> Option<Self> {
        match id {
            0 => Some(Self::Overworld),
            1 => Some(Self::Nether),
            2 => Some(Self::End),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Overworld => "主世界",
            Self::Nether => "下界",
            Self::End => "末地",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub name: String,
    pub dimension: Dimension,
    pub min: Point,
    pub max: Point,
    pub owner: PlayerUuid,
    pub owner_name: String,
    #[serde(default)]
    pub trusted: Vec<Builder>,
    // Version 1 snapshots written before 0.3 allow direct right clicks.
    #[serde(default)]
    pub deny_guest_interaction: bool,
}

impl Claim {
    pub fn allows(&self, actor: PlayerUuid) -> bool {
        self.owner == actor || self.trusted.iter().any(|p| p.uuid == actor)
    }

    fn check_trust(&self, builder: &Builder, previous: &[Builder]) -> Result<(), &'static str> {
        if builder.uuid == self.owner {
            return Err("领主自己已经可以建造。");
        }
        if previous.iter().any(|p| p.uuid == builder.uuid) {
            return Err("该玩家已经有建造权限，可用 /res info 查看授权时的名字。");
        }
        if previous
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&builder.name))
        {
            return Err("已有同名玩家的授权，请核对后先撤销旧授权。");
        }
        if builder.name.is_empty() || builder.name.chars().any(char::is_whitespace) {
            return Err("无效的玩家名。");
        }
        if previous.len() >= 16 {
            return Err("每块领地最多授权 16 人。");
        }
        Ok(())
    }

    pub fn contains(&self, dimension: Dimension, point: Point) -> bool {
        self.dimension == dimension
            && (0..3).all(|i| (self.min[i]..=self.max[i]).contains(&point[i]))
    }

    fn overlaps(&self, other: &Claim) -> bool {
        self.dimension == other.dimension
            && (0..3).all(|i| self.min[i] <= other.max[i] && self.max[i] >= other.min[i])
    }

    fn validate(&self, existing: &[Claim], limits: Limits) -> Result<(), &'static str> {
        for (i, builder) in self.trusted.iter().enumerate() {
            self.check_trust(builder, &self.trusted[..i])?;
        }
        if self.name.is_empty()
            || self.name.chars().count() > 24
            || !self
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err("名字限 1–24 个字母、汉字、数字、下划线或短横线。");
        }
        let sides = [limits.max_width, limits.max_height, limits.max_depth];
        if (0..3)
            .any(|i| self.min[i] > self.max[i] || self.min[i].abs_diff(self.max[i]) >= sides[i])
        {
            return Err("选区过大或无效，输入 /res 查看本服尺寸上限。");
        }
        if existing.len() >= limits.max_claims {
            return Err("本服领地数量已达上限。");
        }
        if existing.iter().filter(|c| c.owner == self.owner).count() >= limits.max_claims_per_player
        {
            return Err("你的领地数量已达上限，输入 /res list 查看已有领地。");
        }
        if existing
            .iter()
            .any(|c| c.dimension == self.dimension && c.name.eq_ignore_ascii_case(&self.name))
        {
            return Err("本维度已有同名领地。");
        }
        if existing.iter().any(|c| c.overlaps(self)) {
            return Err("选区与已有领地重叠。");
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    version: u8,
    claims: Vec<Claim>,
}

pub struct Store {
    pub limits: Limits,
    path: PathBuf,
    _lock: File,
    writer: Mutex<()>,
    // Readers on island threads only see complete snapshots and never wait on file I/O.
    claims: RwLock<Vec<Claim>>,
}

impl Store {
    pub fn open(dir: &Path, limits: Limits) -> io::Result<Self> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("lands.lock"))?;
        lock.try_lock()?;
        let path = dir.join("lands.json");
        let claims = match fs::read(&path) {
            Ok(bytes) => {
                let data: Save = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
                if data.version != 1 {
                    return Err(io::Error::other("unsupported lands.json version"));
                }
                for (i, claim) in data.claims.iter().enumerate() {
                    claim
                        .validate(&data.claims[..i], Limits::MAX)
                        .map_err(io::Error::other)?;
                }
                data.claims
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Self {
            limits,
            path,
            _lock: lock,
            writer: Mutex::new(()),
            claims: RwLock::new(claims),
        })
    }

    pub fn read<R>(&self, f: impl FnOnce(&[Claim]) -> R) -> R {
        f(&self.claims.read().unwrap())
    }

    // Serialize the check, durable replace and publication. A failed write never mutates
    // the current claims. Atomic rename also keeps readers of lands.json from seeing a prefix.
    fn change(
        &self,
        edit: impl FnOnce(&mut Vec<Claim>) -> Result<(), &'static str>,
    ) -> io::Result<Result<(), &'static str>> {
        let _writer = self.writer.lock().unwrap();
        let mut claims = self.read(<[Claim]>::to_vec);
        if let Err(reason) = edit(&mut claims) {
            return Ok(Err(reason));
        }
        let dir = self.path.parent().unwrap();
        let temp = NamedTempFile::new_in(dir)?;
        let data = Save { version: 1, claims };
        serde_json::to_writer_pretty(temp.as_file(), &data).map_err(io::Error::other)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)?;
        *self.claims.write().unwrap() = data.claims;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(Ok(()))
    }

    pub fn create(&self, claim: Claim) -> io::Result<Result<(), &'static str>> {
        self.change(move |claims| {
            claim.validate(claims, self.limits)?;
            claims.push(claim);
            Ok(())
        })
    }

    // Verify ownership and update the most recent record within the same writer lock.
    pub fn edit_owned(
        &self,
        actor: PlayerUuid,
        dimension: Dimension,
        name: &str,
        change: ClaimEdit<'_>,
    ) -> io::Result<Result<(), &'static str>> {
        self.change(move |claims| {
            let claim = claims
                .iter_mut()
                .find(|c| {
                    c.owner == actor
                        && c.dimension == dimension
                        && c.name.eq_ignore_ascii_case(name)
                })
                .ok_or("本维度没有属于你的这块领地。")?;
            match change {
                ClaimEdit::Trust(builder) => {
                    claim.check_trust(&builder, &claim.trusted)?;
                    claim.trusted.push(builder);
                }
                ClaimEdit::Revoke(label) => {
                    let index = claim
                        .trusted
                        .iter()
                        .position(|p| p.name.eq_ignore_ascii_case(label))
                        .ok_or("找不到这条授权，用 /res info 查看授权时的名字。")?;
                    claim.trusted.remove(index);
                }
                ClaimEdit::DenyGuestInteraction(deny) => claim.deny_guest_interaction = deny,
            }
            Ok(())
        })
    }

    pub fn remove(&self, expected: &Claim) -> io::Result<Result<(), &'static str>> {
        self.change(|claims| {
            let i = claims
                .iter()
                .position(|c| c == expected)
                .ok_or("领地已变化，请重新确认。")?;
            claims.remove(i);
            Ok(())
        })
    }
}
