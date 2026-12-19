use serde::Deserialize;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_claims: usize,
    pub max_claims_per_player: usize,
    pub max_width: u32,
    pub max_height: u32,
    pub max_depth: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_claims: 1024,
            max_claims_per_player: 8,
            max_width: 128,
            max_height: 512,
            max_depth: 128,
        }
    }
}

impl Limits {
    // Disk validation always uses these stable bounds, never a server's current policy.
    pub const MAX: Self = Self {
        max_claims: 4096,
        max_claims_per_player: 128,
        max_width: 4096,
        max_height: 1024,
        max_depth: 4096,
    };

    pub fn load(directory: &Path) -> io::Result<Self> {
        let path = directory.join("config.toml");
        if !path.try_exists()? {
            let mut file = tempfile::NamedTempFile::new_in(directory)?;
            file.write_all(include_bytes!("../default.toml"))?;
            file.as_file().sync_all()?;
            if let Err(e) = file.persist_noclobber(&path)
                && e.error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(e.error);
            }
        }
        let cfg: Self = toml::from_str(&fs::read_to_string(path)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let max = Self::MAX;
        for (name, value, ceiling) in [
            ("max_claims", cfg.max_claims, max.max_claims),
            (
                "max_claims_per_player",
                cfg.max_claims_per_player,
                max.max_claims_per_player,
            ),
            ("max_width", cfg.max_width as usize, max.max_width as usize),
            (
                "max_height",
                cfg.max_height as usize,
                max.max_height as usize,
            ),
            ("max_depth", cfg.max_depth as usize, max.max_depth as usize),
        ] {
            if !(1..=ceiling).contains(&value) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{name} = {value} 超出有效范围 1–{ceiling}"),
                ));
            }
        }
        Ok(cfg)
    }

    pub fn summary(self) -> String {
        format!(
            "新建领地上限：每人 {} 块，全服 {} 块，尺寸 {}×{}×{}（X×Y×Z）。",
            self.max_claims_per_player,
            self.max_claims,
            self.max_width,
            self.max_height,
            self.max_depth
        )
    }
}
