//! 方块的名字、属性和朝向。 / Block names, properties and directions.
use super::{
    error::{Error, Result, blame},
    id::Dimension,
    island::Sight,
    math::BlockPosExt,
    server::Server,
};
use crate::{Status, abi};
use std::{fmt, str::FromStr};

/// 六个方向。 / The six directions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "名字就是意思 / the names say it all")]
pub enum Direction {
    Down,
    Up,
    North,
    South,
    West,
    East,
}
/// 绕竖直轴顺时针转。 / A clockwise turn about the vertical axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Turn {
    /// 不转。 / None.
    #[default]
    None,
    /// 顺时针 90 度。 / 90 degrees clockwise.
    Right,
    /// 180 度。 / 180 degrees.
    Around,
    /// 逆时针 90 度。 / 90 degrees counterclockwise.
    Left,
}
/// 镜像，先于旋转。 / A mirror, applied before the turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mirror {
    /// 不镜像。 / None.
    #[default]
    None,
    /// 左右对调（南北）。 / Left and right (north and south).
    LeftRight,
    /// 前后对调（东西）。 / Front and back (east and west).
    FrontBack,
}
impl Direction {
    /// 全部方向，按原版编号。 / All of them in vanilla order.
    pub const ALL: [Self; 6] = [
        Self::Down,
        Self::Up,
        Self::North,
        Self::South,
        Self::West,
        Self::East,
    ];
    /// 四个水平方向，按 `yaw` 变大的次序。 / The four level directions, in the order yaw grows.
    pub const LEVEL: [Self; 4] = [Self::South, Self::West, Self::North, Self::East];

    /// 方块属性里的写法，例如 `north`。 / As block properties spell it, such as `north`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::North => "north",
            Self::South => "south",
            Self::West => "west",
            Self::East => "east",
        }
    }
    /// 朝这边一格的偏移。 / The offset of one block this way.
    pub const fn step(self) -> [i32; 3] {
        match self {
            Self::Down => [0, -1, 0],
            Self::Up => [0, 1, 0],
            Self::North => [0, 0, -1],
            Self::South => [0, 0, 1],
            Self::West => [-1, 0, 0],
            Self::East => [1, 0, 0],
        }
    }
    /// 反方向。 / The opposite.
    pub const fn opposite(self) -> Self {
        Self::ALL[self as usize ^ 1]
    }
    /// 水平方向绕竖直轴转，上下不变。 / Turns level directions; up and down stay.
    pub fn turned(self, turn: Turn) -> Self {
        match Self::LEVEL.iter().position(|way| *way == self) {
            Some(at) => Self::LEVEL[(at + turn as usize) % 4],
            None => self,
        }
    }
    /// 这个 `yaw` 面朝的水平方向。 / The level direction this yaw faces.
    pub fn facing(yaw: f32) -> Self {
        Self::LEVEL[((yaw / 90.).round() as i64).rem_euclid(4) as usize]
    }
}
impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
impl FromStr for Direction {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        let found = Self::ALL.into_iter().find(|way| way.name() == text);
        found.ok_or_else(|| Error::new(format!("没有这个方向 / no such direction: {text}")))
    }
}

/// 一种方块状态：名字和属性。属性没写全的，写进世界时按缺省补。
///
/// `Block` 是拆开的文字，改属性用它；只比较、只搬运用状态编号更快（[`Sight::state`]）。
///
/// A block state: a name with properties. Missing properties take their defaults when written.
/// `Block` is text made for changing properties; to compare or move blocks, state ids are faster
/// ([`Sight::state`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Block {
    name: String,
    properties: Vec<(String, String)>,
}
impl Block {
    /// 缺省状态，`minecraft:` 可以省略。 / The default state; `minecraft:` may be left out.
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            name: match name.contains(':') {
                true => name,
                false => format!("minecraft:{name}"),
            },
            properties: Vec::new(),
        }
    }
    /// 空气。 / Air.
    pub fn air() -> Self {
        Self::new("air")
    }
    /// 名字，带命名空间。 / The name with its namespace.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// 是不是这种方块，不看属性。 / Whether it is this block, whatever its properties.
    pub fn is(&self, name: &str) -> bool {
        self.name == name || self.name.strip_prefix("minecraft:") == Some(name)
    }
    /// 一项属性。 / A property.
    pub fn get(&self, property: &str) -> Option<&str> {
        let found = self.properties.iter().find(|(key, _)| key == property);
        found.map(|(_, value)| value.as_str())
    }
    /// 改一项属性。写错的属性到写进世界时报错。
    /// With a property changed. A wrong one is reported when the block is written.
    #[must_use = "返回改过的方块，原来的不变 / returns the changed block"]
    pub fn with(mut self, property: &str, value: impl fmt::Display) -> Self {
        let value = value.to_string();
        match self.properties.iter_mut().find(|(key, _)| key == property) {
            Some((_, old)) => *old = value,
            None => self.properties.push((property.into(), value)),
        }
        self
    }
    /// `facing` 属性。 / The `facing` property.
    pub fn facing(&self) -> Option<Direction> {
        self.get("facing")?.parse().ok()
    }
}
impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        for (i, (key, value)) in self.properties.iter().enumerate() {
            write!(f, "{}{key}={value}", if i == 0 { "[" } else { "," })?;
        }
        f.write_str(if self.properties.is_empty() { "" } else { "]" })
    }
}
impl FromStr for Block {
    type Err = Error;
    /// 和 `/setblock` 一样的写法：`minecraft:chest[facing=north]`。
    /// As `/setblock` takes it: `minecraft:chest[facing=north]`.
    fn from_str(text: &str) -> Result<Self> {
        let bad = || Error::new(format!("方块写错了 / not a block: {text}"));
        let (name, rest) = match text.split_once('[') {
            Some((name, rest)) => (name, rest.strip_suffix(']').ok_or_else(bad)?),
            None => (text, ""),
        };
        if name.is_empty() {
            return Err(bad());
        }
        let mut block = Self::new(name);
        for pair in rest.split(',').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').ok_or_else(bad)?;
            block = block.with(key.trim(), value.trim());
        }
        Ok(block)
    }
}

impl Server<'_> {
    /// 状态编号拆成名字和属性。 / The name and properties behind a state id.
    #[track_caller]
    pub fn block_of(self, state: abi::Handle) -> Result<Block> {
        blame!(self.core.api.format_state(state)?.parse())
    }
    /// 方块的状态编号，写很多格时只查一次。 / A block's state id, looked up once for many writes.
    #[track_caller]
    pub fn state_of(self, block: &Block) -> Result<abi::Handle> {
        blame!({
            let text = block.to_string();
            match self.core.api.parse_state(&text) {
                Err(Status::INVALID | Status::NOT_FOUND) => Err(Error::new(format!(
                    "没有这种方块或属性 / no such block or property: {text}"
                ))),
                state => Ok(state?),
            }
        })
    }
    /// 先镜像再旋转，朝向、连接这些属性一起变。
    /// Mirrors, then turns, carrying facings, connections and the like along.
    #[track_caller]
    pub fn turn(self, block: &Block, mirror: Mirror, turn: Turn) -> Result<Block> {
        blame!({
            let state = self.state_of(block)?;
            let (turn, mirror) = (turn as u8, mirror as u8);
            self.block_of(self.core.api.turn_state(state, turn, mirror)?)
        })
    }
}

impl Sight<'_> {
    /// 双箱的另一半在哪里；单箱、别的方块是 `None`。锁箱子、记商店时两半都要认。
    /// Where a double chest's other half is, `None` for single chests and other blocks. Locks and
    /// shops must recognise both halves.
    #[track_caller]
    pub fn other_half(self, dim: Dimension, pos: abi::BlockPos) -> Result<Option<abi::BlockPos>> {
        blame!({
            let block = self.block(dim, pos)?;
            let turn = match block.get("type") {
                Some("left") => Turn::Right,
                Some("right") => Turn::Left,
                _ => return Ok(None),
            };
            let Some(facing) = block.facing() else {
                return Ok(None);
            };
            Ok(Some(pos.toward(facing.turned(turn), 1)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_read_back_as_written() {
        let text = "minecraft:chest[facing=north,type=left]";
        let chest: Block = text.parse().unwrap();
        assert_eq!(chest.to_string(), text);
        assert_eq!(chest.facing(), Some(Direction::North));
        assert!(chest.is("chest") && chest.is("minecraft:chest") && !chest.is("trapped_chest"));
        let single = chest.with("type", "single").with("waterlogged", true);
        assert_eq!(
            single.to_string(),
            "minecraft:chest[facing=north,type=single,waterlogged=true]"
        );
        assert_eq!(
            "stone".parse::<Block>().unwrap(),
            Block::new("minecraft:stone")
        );
        for bad in ["", "[a=b]", "stone[a=b", "stone[a]"] {
            assert!(bad.parse::<Block>().is_err(), "{bad}");
        }
    }
    #[test]
    fn directions_turn_with_yaw() {
        use Direction::*;
        assert_eq!(
            [0., 90., -180., 269., 46.].map(Direction::facing),
            [South, West, North, East, West]
        );
        assert_eq!(North.turned(Turn::Right), East);
        assert_eq!(North.turned(Turn::Left), West);
        assert_eq!(
            (Up.turned(Turn::Around), Up.opposite(), East.opposite()),
            (Up, Down, West)
        );
        for way in Direction::ALL {
            assert_eq!(way.name().parse::<Direction>().unwrap(), way);
            assert_eq!(
                way.turned(Turn::Around),
                if way.step()[1] == 0 {
                    way.opposite()
                } else {
                    way
                }
            );
        }
    }
}
