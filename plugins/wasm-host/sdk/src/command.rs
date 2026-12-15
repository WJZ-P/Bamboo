//! 命令树、已解析的参数和补全。 / Command trees, parsed arguments and suggestions.
use crate::{BlockPos, CommandArgument, CommandTarget, Location, Status, bindings};

/// 命令执行时同步拥有的世界范围。 / World scope owned while a command runs.
#[derive(Clone, Copy, Debug, Default)]
#[repr(u8)]
pub enum CommandScope {
    /// 发起人的岛。 / The sender's island.
    #[default]
    Sender = 0,
    /// 全部停放的岛。 / Every parked island.
    World = 1,
}

/// 命令节点类型。 / Command node type.
#[derive(Clone, Copy, Debug)]
pub enum ArgumentKind {
    /// 字面量。 / Literal.
    Literal,
    /// 布尔。 / Boolean.
    Bool,
    /// 整数及闭区间。 / Integer with inclusive bounds.
    Integer(i32, i32),
    /// 长整数及闭区间。 / Long integer with inclusive bounds.
    Long(i64, i64),
    /// 单精度浮点及闭区间。 / Single precision with inclusive bounds.
    Float(f32, f32),
    /// 双精度浮点及闭区间。 / Double precision with inclusive bounds.
    Double(f64, f64),
    /// 单词。 / One word.
    Word,
    /// 单词或带引号的字符串。 / A word or quoted string.
    Quoted,
    /// 吸收余下输入。 / The remaining input.
    Greedy,
    /// 方块位置。 / Block position.
    BlockPos,
    /// 实体选择器，真值限制为一个结果。 / Entity selector, optionally limited to one.
    Entity(bool),
    /// 玩家选择器，真值限制为一个结果。 / Player selector, optionally limited to one.
    Player(bool),
    /// 精确位置。 / Exact position.
    Vec3,
    /// 资源标识符。 / Resource identifier.
    Identifier,
}

mod arg {
    pub const BOOL: u8 = 1;
    pub const INTEGER: u8 = 2;
    pub const LONG: u8 = 3;
    pub const FLOAT: u8 = 4;
    pub const DOUBLE: u8 = 5;
    pub const WORD: u8 = 6;
    pub const QUOTED: u8 = 7;
    pub const GREEDY: u8 = 8;
    pub const BLOCK_POS: u8 = 9;
    pub const ENTITY: u8 = 10;
    pub const PLAYER: u8 = 11;
    pub const VEC3: u8 = 12;
    pub const IDENTIFIER: u8 = 13;
}

/// 父节点在前，根节点的 `parent` 为 `None`。 / Parents come first; the root has none.
#[derive(Clone, Copy, Debug)]
pub struct CommandNode<'a> {
    /// 父节点下标。 / Parent index.
    pub parent: Option<u32>,
    /// 字面量或参数名。 / Literal or parameter name.
    pub name: &'a str,
    /// 节点种类。 / Node kind.
    pub kind: ArgumentKind,
    /// 最低权限等级。 / Required permission level.
    pub level: u8,
    /// 执行回调的 `user`。 / `user` of the execute callback.
    pub execute: Option<u64>,
    /// 补全回调的 `user`。 / `user` of the suggestion callback.
    pub suggest: Option<u64>,
}

impl CommandNode<'_> {
    pub(crate) fn to_wit(&self) -> bindings::CommandTreeNode {
        let (kind, flags, min, max) = match self.kind {
            ArgumentKind::Literal => (0, 0, 0, 0),
            ArgumentKind::Bool => (arg::BOOL, 0, 0, 0),
            ArgumentKind::Integer(lo, hi) => (arg::INTEGER, 0, i64::from(lo), i64::from(hi)),
            ArgumentKind::Long(lo, hi) => (arg::LONG, 0, lo, hi),
            ArgumentKind::Float(lo, hi) => (
                arg::FLOAT,
                0,
                f64::from(lo).to_bits() as i64,
                f64::from(hi).to_bits() as i64,
            ),
            ArgumentKind::Double(lo, hi) => {
                (arg::DOUBLE, 0, lo.to_bits() as i64, hi.to_bits() as i64)
            }
            ArgumentKind::Word => (arg::WORD, 0, 0, 0),
            ArgumentKind::Quoted => (arg::QUOTED, 0, 0, 0),
            ArgumentKind::Greedy => (arg::GREEDY, 0, 0, 0),
            ArgumentKind::BlockPos => (arg::BLOCK_POS, 0, 0, 0),
            ArgumentKind::Entity(single) => (arg::ENTITY, u8::from(single), 0, 0),
            ArgumentKind::Player(single) => (arg::PLAYER, u8::from(single), 0, 0),
            ArgumentKind::Vec3 => (arg::VEC3, 0, 0, 0),
            ArgumentKind::Identifier => (arg::IDENTIFIER, 0, 0, 0),
        };
        bindings::CommandTreeNode {
            parent: self.parent.unwrap_or(u32::MAX),
            name: self.name.to_owned(),
            kind,
            level: self.level,
            flags,
            min,
            max,
            execute: self.execute,
            suggest: self.suggest,
        }
    }
}

/// 本次回调已解析的参数。 / Parsed arguments of this callback.
#[derive(Clone, Copy, Debug)]
pub struct Arguments<'a>(&'a [CommandArgument]);

impl<'a> Arguments<'a> {
    /// 包一组参数，用于 [`SuggestionRequest::arguments`](crate::SuggestionRequest)。
    /// Wrap arguments, as found in [`SuggestionRequest`](crate::SuggestionRequest).
    pub fn new(arguments: &'a [CommandArgument]) -> Self {
        Self(arguments)
    }

    fn find(self, name: &str, kinds: &[u8]) -> Result<&'a CommandArgument, Status> {
        let value = self
            .0
            .iter()
            .rev()
            .find(|value| value.name == name)
            .ok_or(Status::NOT_FOUND)?;
        kinds
            .contains(&value.kind)
            .then_some(value)
            .ok_or(Status::INVALID)
    }

    /// 取布尔参数。 / Read a boolean argument.
    pub fn boolean(self, name: &str) -> Result<bool, Status> {
        Ok(self.find(name, &[arg::BOOL])?.integer != 0)
    }
    /// 取整数参数。 / Read an integer argument.
    pub fn integer(self, name: &str) -> Result<i64, Status> {
        Ok(self.find(name, &[arg::INTEGER, arg::LONG])?.integer)
    }
    /// 取浮点参数。 / Read a floating-point argument.
    pub fn number(self, name: &str) -> Result<f64, Status> {
        Ok(self.find(name, &[arg::FLOAT, arg::DOUBLE])?.number)
    }
    /// 取字符串或资源标识符。 / Read a string or resource identifier.
    pub fn text(self, name: &str) -> Result<&'a str, Status> {
        let kinds = [arg::WORD, arg::QUOTED, arg::GREEDY, arg::IDENTIFIER];
        Ok(&self.find(name, &kinds)?.text)
    }
    /// 取含维度的解析位置。 / Read resolved coordinates with their dimension.
    pub fn location(self, name: &str) -> Result<Location, Status> {
        Ok(self.find(name, &[arg::BLOCK_POS, arg::VEC3])?.location)
    }
    /// 取已解析的方块坐标。 / Read resolved block coordinates.
    pub fn block_pos(self, name: &str) -> Result<BlockPos, Status> {
        let pos = self.find(name, &[arg::BLOCK_POS])?.location;
        Ok(BlockPos {
            x: pos.x as i32,
            y: pos.y as i32,
            z: pos.z as i32,
        })
    }
    /// 取实体选择器的结果，可能含玩家。 / Read entity selector results, players included.
    pub fn entities(self, name: &str) -> Result<&'a [CommandTarget], Status> {
        Ok(&self.find(name, &[arg::ENTITY, arg::PLAYER])?.targets)
    }
    /// 取只匹配在线玩家的选择器结果。 / Read the results of an online-player selector.
    pub fn players(self, name: &str) -> Result<&'a [CommandTarget], Status> {
        Ok(&self.find(name, &[arg::PLAYER])?.targets)
    }
}

/// 本次补全回调的输出。 / Output of one suggestion callback.
pub struct Suggestions(());

impl Suggestions {
    pub(crate) fn new() -> Self {
        Self(())
    }
    /// 追加一个候选。 / Append a suggestion.
    pub fn add(&mut self, value: &str) -> Result<(), Status> {
        bindings::add_suggestion(value).map_err(Status)
    }
}
