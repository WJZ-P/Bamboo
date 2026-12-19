//! The default home and return point keep their 0.1 storage keys. Named
//! homes share one extra compound so Unicode labels never become SDK keys.

use super::{Api, Compound, DataTarget, PersistentKey, Place, Tag};

const DEFAULT: PersistentKey<Compound> = PersistentKey::new("home");
pub(super) const BACK: PersistentKey<Compound> = PersistentKey::new("back");
const NAMED: PersistentKey<Compound> = PersistentKey::new("homes");
const LIMIT: usize = 8;
const INVALID: &str = "存档里的位置无效，请检查玩家数据。";
const SAVE_ERROR: &str = "未能保存更改，请检查玩家存档。";
const MISSING: &str = "没有这个名字的家。输入 /homes 查看自己的家。";

pub(super) fn valid_name(name: &str) -> bool {
    (1..=24).contains(&name.chars().count())
        && name
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-'))
}

pub(super) struct Homes {
    pub api: Api,
    pub target: DataTarget,
}

impl Homes {
    fn default(&self) -> Result<Option<Place>, &'static str> {
        DEFAULT
            .get(self.api, self.target)
            .map_err(|_| INVALID)?
            .map(|value| Place::decode(&value).ok_or(INVALID))
            .transpose()
    }

    fn named(&self) -> Result<Vec<(String, Place)>, &'static str> {
        let values = NAMED
            .get(self.api, self.target)
            .map_err(|_| INVALID)?
            .unwrap_or_default();
        let mut homes: Vec<(String, Place)> = Vec::new();
        // Reject malformed records instead of dropping them on the next write.
        for (name, value) in values {
            let Tag::Compound(fields) = value else {
                return Err(INVALID);
            };
            if !valid_name(&name)
                || homes.len() >= LIMIT
                || homes.iter().any(|(k, _)| k.eq_ignore_ascii_case(&name))
            {
                return Err(INVALID);
            }
            homes.push((name, Place::decode(&fields).ok_or(INVALID)?));
        }
        Ok(homes)
    }

    pub fn destination(&self, name: &str) -> Result<Place, &'static str> {
        if name.is_empty() {
            return self.default()?.ok_or("请先用 /sethome 设置家。");
        }
        self.named()?
            .into_iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, place)| place)
            .ok_or(MISSING)
    }

    pub fn change(&self, name: &str, place: Option<Place>) -> Result<(), &'static str> {
        if name.is_empty() {
            return match place {
                Some(place) => DEFAULT
                    .set(self.api, self.target, &place.encode())
                    .map_err(|_| SAVE_ERROR),
                None if !DEFAULT.has(self.api, self.target).map_err(|_| INVALID)? => {
                    Err("你还没有设置家。")
                }
                None => DEFAULT
                    .remove(self.api, self.target)
                    .map_err(|_| SAVE_ERROR),
            };
        }
        let mut homes = self.named()?;
        let index = homes
            .iter()
            .position(|(key, _)| key.eq_ignore_ascii_case(name));
        match (index, place) {
            (Some(i), Some(place)) => homes[i].1 = place,
            (Some(i), None) => {
                homes.remove(i);
            }
            (None, Some(_)) if homes.len() >= LIMIT => {
                return Err("最多设置 8 个命名家。输入 /homes 查看，或用 /delhome 名称 删除一个。");
            }
            (None, Some(place)) => homes.push((name.into(), place)),
            (None, None) => return Err(MISSING),
        }
        if homes.is_empty() {
            return NAMED.remove(self.api, self.target).map_err(|_| SAVE_ERROR);
        }
        let values = homes
            .into_iter()
            .map(|(name, p)| (name, Tag::Compound(p.encode())))
            .collect();
        NAMED
            .set(self.api, self.target, &values)
            .map_err(|_| SAVE_ERROR)
    }

    pub fn list(&self) -> Result<String, &'static str> {
        let mut lines = Vec::new();
        if let Some(default) = self.default()? {
            lines.push(format!("/home · 默认家 · {}", default.label()));
        }
        let named = self.named()?;
        for (name, place) in &named {
            lines.push(format!("/home {name} · {}", place.label()));
        }
        if lines.is_empty() {
            return Ok("你还没有设置家。试试 /sethome 或 /sethome 矿洞。".into());
        }
        Ok(format!(
            "我的家（命名家 {}/{}）\n{}",
            named.len(),
            LIMIT,
            lines.join("\n")
        ))
    }
}
