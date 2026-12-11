//! 领地保护：爆炸不炸领地里的方块，火不往领地里烧，领地外的活塞推不进、拉不走领地里的方块。
//! Land claims: explosions spare claimed blocks, fire stays out, and outside pistons can
//! neither push into nor pull out of a claim.
use bamboo_plugin::{Api, Event, EventData, Plugin, Positions, Registrar, Status, abi};
use std::{fs, io};

/// 一块领地，闭区间。 / One claim, inclusive bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Claim {
    dimension: u64,
    min: [i32; 3],
    max: [i32; 3],
}

impl Claim {
    /// 没有配置文件时保护主世界 X/Z 0..=15 的整列。 / Default: the overworld column 0..=15.
    const DEFAULT: Self = Self {
        dimension: 0,
        min: [0, -64, 0],
        max: [15, 319, 15],
    };

    fn read(table: &toml::Table) -> Result<Self, Status> {
        let corner = |key: &str| -> Result<[i32; 3], Status> {
            let values = table
                .get(key)
                .and_then(toml::Value::as_array)
                .ok_or(Status::INVALID)?;
            let [x, y, z] = values.as_slice() else {
                return Err(Status::INVALID);
            };
            let int = |v: &toml::Value| {
                v.as_integer()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or(Status::INVALID)
            };
            Ok([int(x)?, int(y)?, int(z)?])
        };
        let (min, max) = (corner("min")?, corner("max")?);
        if min.iter().zip(max).any(|(&lo, hi)| lo > hi) {
            return Err(Status::INVALID);
        }
        let dimension = match table.get("dimension").map(toml::Value::as_str) {
            None | Some(Some("minecraft:overworld")) => 0,
            Some(Some("minecraft:the_nether")) => 1,
            Some(Some("minecraft:the_end")) => 2,
            _ => return Err(Status::INVALID),
        };
        Ok(Self {
            dimension,
            min,
            max,
        })
    }

    fn contains(&self, dimension: u64, pos: abi::BlockPos) -> bool {
        dimension == self.dimension
            && [pos.x, pos.y, pos.z]
                .into_iter()
                .zip(self.min.into_iter().zip(self.max))
                .all(|(n, (lo, hi))| (lo..=hi).contains(&n))
    }
}

/// 朝向编号（官方 `Direction` 的三维编号）对应的一格位移。
/// Step for a direction id (vanilla `Direction` 3D data value).
fn step(direction: u8) -> Option<[i32; 3]> {
    Some(match direction {
        0 => [0, -1, 0],
        1 => [0, 1, 0],
        2 => [0, 0, -1],
        3 => [0, 0, 1],
        4 => [-1, 0, 0],
        5 => [1, 0, 0],
        _ => return None,
    })
}

fn offset(pos: abi::BlockPos, [dx, dy, dz]: [i32; 3]) -> abi::BlockPos {
    abi::BlockPos {
        x: pos.x.saturating_add(dx),
        y: pos.y.saturating_add(dy),
        z: pos.z.saturating_add(dz),
    }
}

struct Claims {
    api: Api,
    claims: Vec<Claim>,
}

impl Claims {
    fn claimed(&self, dimension: u64, pos: abi::BlockPos) -> bool {
        self.claims.iter().any(|c| c.contains(dimension, pos))
    }

    /// 领地外的活塞碰到领地里的格：被推动的格的原位和新位、被打掉的格，任一在领地里就拒绝。
    /// 活塞座在领地里时一律放行，领地主人自己的机器不受影响。
    ///
    /// An outside piston touching a claim: refuse when any moved cell's old or new
    /// position, or any destroyed cell, is claimed. Pistons inside a claim always work.
    fn piston_refused(
        &self,
        e: &abi::PistonMove,
        moved: Positions<'_>,
        destroyed: Positions<'_>,
    ) -> bool {
        if self.claimed(e.dimension, e.pos) {
            return false;
        }
        let Some([dx, dy, dz]) = step(e.direction) else {
            return true;
        };
        // 伸出时方块顺着朝向走，回拉时逆着走。 / Extending moves along the facing, pulling against it.
        let push = if e.extending != 0 {
            [dx, dy, dz]
        } else {
            [-dx, -dy, -dz]
        };
        moved
            .iter()
            .any(|cell| self.claimed(e.dimension, cell) || self.claimed(e.dimension, offset(cell, push)))
            || destroyed.iter().any(|cell| self.claimed(e.dimension, cell))
            // 伸出时活塞头占的那一格。 / The cell the extending head takes.
            || (e.extending != 0 && self.claimed(e.dimension, offset(e.pos, push)))
    }
}

impl Plugin for Claims {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        let claims = match fs::read_to_string(reg.plugin_dir().join("config.toml")) {
            Ok(text) => {
                let table = text.parse::<toml::Table>().map_err(|_| Status::INVALID)?;
                table
                    .get("claim")
                    .and_then(toml::Value::as_array)
                    .ok_or(Status::INVALID)?
                    .iter()
                    .map(|claim| {
                        claim
                            .as_table()
                            .ok_or(Status::INVALID)
                            .and_then(Claim::read)
                    })
                    .collect::<Result<_, _>>()?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => vec![Claim::DEFAULT],
            Err(_) => return Err(Status::INVALID),
        };
        for kind in [
            abi::BLOCK_EXPLODE,
            abi::FIRE_SPREAD,
            abi::BLOCK_BURN,
            abi::PISTON_MOVE,
        ] {
            reg.event(kind, abi::NORMAL, true, 0)?;
        }
        Ok(Self {
            api: reg.api(),
            claims,
        })
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let refused = match event.data {
            EventData::BlockExplode(blast) => {
                let dimension = blast.location.dimension;
                return self
                    .api
                    .retain_exploded_blocks(|cell| !self.claimed(dimension, *cell));
            }
            EventData::FireSpread(fire) => self.claimed(fire.dimension, fire.pos),
            EventData::BlockBurn(burn) => self.claimed(burn.dimension, burn.pos),
            EventData::PistonMove(piston, moved, destroyed) => {
                self.piston_refused(&piston, moved, destroyed)
            }
            _ => false,
        };
        if refused {
            event.set_cancelled(true);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Claims, static_when = feature = "static-registration");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_reads_its_bounds_and_dimension() {
        let table: toml::Table =
            "dimension = \"minecraft:the_nether\"\nmin = [-8, 0, -8]\nmax = [8, 128, 8]"
                .parse()
                .unwrap();
        let claim = Claim::read(&table).unwrap();
        assert!(claim.contains(1, abi::BlockPos { x: -8, y: 0, z: 8 }));
        assert!(!claim.contains(0, abi::BlockPos { x: 0, y: 64, z: 0 }));
        assert!(!claim.contains(1, abi::BlockPos { x: 9, y: 64, z: 0 }));
        let backwards: toml::Table = "min = [1, 0, 0]\nmax = [0, 0, 0]".parse().unwrap();
        assert_eq!(Claim::read(&backwards), Err(Status::INVALID));
    }
}
