use std::marker::PhantomData;

use super::{Entries, Status, abi};

/// 命令执行时同步拥有的世界范围。 / World scope owned during command execution.
#[derive(Clone, Copy, Debug, Default)]
#[repr(u8)]
pub enum CommandScope {
    /// 发起人的岛。 / Sender's island.
    #[default]
    Sender = abi::COMMAND_SENDER,
    /// 全部停放岛。 / Every parked island.
    World = abi::COMMAND_WORLD,
}

/// 命令节点类型。 / Command node type.
#[derive(Clone, Copy, Debug)]
pub enum ArgumentKind {
    /// 字面量。 / Literal.
    Literal,
    /// 布尔。 / Boolean.
    Bool,
    /// 有符号整数及闭区间。 / Signed integer and inclusive bounds.
    Integer(i32, i32),
    /// 长整数及闭区间。 / Long integer and inclusive bounds.
    Long(i64, i64),
    /// 单精度浮点及闭区间。 / Single precision and inclusive bounds.
    Float(f32, f32),
    /// 双精度浮点及闭区间。 / Double precision and inclusive bounds.
    Double(f64, f64),
    /// 单词。 / One word.
    Word,
    /// 单词或带引号字符串。 / Word or quoted string.
    Quoted,
    /// 吸收余下输入。 / Remaining input.
    Greedy,
    /// 方块位置，支持相对和局部坐标。 / Block position including relative and local coordinates.
    BlockPos,
    /// 实体选择器，布尔值限制为一个结果。 / Entity selector, with optional single-result limit.
    Entity(bool),
    /// 玩家选择器，布尔值限制为一个结果。 / Player selector, with optional single-result limit.
    Player(bool),
    /// 精确位置。 / Exact position.
    Vec3,
    /// 资源标识符。 / Resource identifier.
    Identifier,
}

/// 父节点在前，根节点的 parent 为 None。 / Parents precede children and the root has no parent.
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
    /// 执行回调的自有值。 / Execution callback cookie.
    pub execute: Option<u64>,
    /// 补全回调的自有值。 / Suggestion callback cookie.
    pub suggest: Option<u64>,
}

impl CommandNode<'_> {
    pub(crate) fn to_abi(self, entries: Entries) -> abi::CommandTreeNode {
        let (kind, flags, min, max) = match self.kind {
            ArgumentKind::Literal => (abi::ARG_LITERAL, 0, 0, 0),
            ArgumentKind::Bool => (abi::ARG_BOOL, 0, 0, 0),
            ArgumentKind::Integer(lo, hi) => (abi::ARG_INTEGER, 0, i64::from(lo), i64::from(hi)),
            ArgumentKind::Long(lo, hi) => (abi::ARG_LONG, 0, lo, hi),
            ArgumentKind::Float(lo, hi) => (
                abi::ARG_FLOAT,
                0,
                f64::from(lo).to_bits() as i64,
                f64::from(hi).to_bits() as i64,
            ),
            ArgumentKind::Double(lo, hi) => {
                (abi::ARG_DOUBLE, 0, lo.to_bits() as i64, hi.to_bits() as i64)
            }
            ArgumentKind::Word => (abi::ARG_WORD, 0, 0, 0),
            ArgumentKind::Quoted => (abi::ARG_QUOTED, 0, 0, 0),
            ArgumentKind::Greedy => (abi::ARG_GREEDY, 0, 0, 0),
            ArgumentKind::BlockPos => (abi::ARG_BLOCK_POS, 0, 0, 0),
            ArgumentKind::Entity(single) => (abi::ARG_ENTITY, u8::from(single), 0, 0),
            ArgumentKind::Player(single) => (abi::ARG_PLAYER, u8::from(single), 0, 0),
            ArgumentKind::Vec3 => (abi::ARG_VEC3, 0, 0, 0),
            ArgumentKind::Identifier => (abi::ARG_IDENTIFIER, 0, 0, 0),
        };
        abi::CommandTreeNode {
            parent: self.parent.unwrap_or(abi::COMMAND_ROOT),
            name: abi::Str::borrowed(self.name),
            kind,
            flags,
            min,
            max,
            level: self.level,
            execute: self.execute.map(|_| entries.parsed_command),
            suggest: self.suggest.map(|_| entries.suggestion),
            user: self.execute.unwrap_or_default(),
            suggest_user: self.suggest.unwrap_or_default(),
        }
    }
}

/// 本次回调已解析的参数。 / Parsed arguments for this callback.
#[derive(Clone, Copy)]
pub struct Arguments<'a>(&'a [abi::CommandArgument]);

unsafe fn view<'a, T>(ptr: *const T, len: usize) -> Result<&'a [T], Status> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || len > isize::MAX as usize / size_of::<T>() {
        return Err(Status::INVALID);
    }
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

impl<'a> Arguments<'a> {
    /// # Safety
    /// 数组和其中的视图在整个返回借用内有效。 / Array and nested views must remain valid for the returned borrow.
    #[doc(hidden)]
    pub unsafe fn from_abi(args: abi::CommandArguments) -> Result<Self, Status> {
        Ok(Self(unsafe { view(args.ptr, args.len) }?))
    }

    pub(crate) fn has(self, name: &str) -> bool {
        self.0
            .iter()
            .any(|value| unsafe { value.name.as_str() } == Some(name))
    }
    fn find(self, name: &str, kinds: &[u8]) -> Result<&'a abi::CommandArgument, Status> {
        let value = self
            .0
            .iter()
            .rev()
            .find(|value| unsafe { value.name.as_str() } == Some(name))
            .ok_or(Status::NOT_FOUND)?;
        kinds
            .contains(&value.kind)
            .then_some(value)
            .ok_or(Status::INVALID)
    }

    /// 取布尔参数。 / Read a boolean argument.
    pub fn boolean(self, name: &str) -> Result<bool, Status> {
        Ok(self.find(name, &[abi::ARG_BOOL])?.integer != 0)
    }
    /// 取整数参数。 / Read an integer argument.
    pub fn integer(self, name: &str) -> Result<i64, Status> {
        Ok(self.find(name, &[abi::ARG_INTEGER, abi::ARG_LONG])?.integer)
    }
    /// 取浮点参数。 / Read a floating-point argument.
    pub fn number(self, name: &str) -> Result<f64, Status> {
        Ok(self.find(name, &[abi::ARG_FLOAT, abi::ARG_DOUBLE])?.number)
    }
    /// 取字符串或资源标识符。 / Read a string or resource identifier.
    pub fn text(self, name: &str) -> Result<&'a str, Status> {
        let value = self.find(
            name,
            &[
                abi::ARG_WORD,
                abi::ARG_QUOTED,
                abi::ARG_GREEDY,
                abi::ARG_IDENTIFIER,
            ],
        )?;
        unsafe { value.text.as_str() }.ok_or(Status::INVALID)
    }
    /// 取含维度的解析位置。 / Read resolved coordinates with dimension.
    pub fn location(self, name: &str) -> Result<abi::Location, Status> {
        Ok(self
            .find(name, &[abi::ARG_BLOCK_POS, abi::ARG_VEC3])?
            .location)
    }
    /// 取已解析的方块坐标。 / Read resolved block coordinates.
    pub fn block_pos(self, name: &str) -> Result<abi::BlockPos, Status> {
        let pos = self.find(name, &[abi::ARG_BLOCK_POS])?.location;
        Ok(abi::BlockPos {
            x: pos.x as i32,
            y: pos.y as i32,
            z: pos.z as i32,
        })
    }
    /// 取实体选择器结果，含可能匹配的玩家。 / Read entity selector results, which may include players.
    pub fn entities(self, name: &str) -> Result<&'a [abi::CommandTarget], Status> {
        let value = self.find(name, &[abi::ARG_ENTITY, abi::ARG_PLAYER])?;
        unsafe { view(value.targets, value.target_count) }
    }
    /// 取只匹配在线玩家的选择器结果。 / Read results of an online-player selector.
    pub fn players(self, name: &str) -> Result<&'a [abi::CommandTarget], Status> {
        let value = self.find(name, &[abi::ARG_PLAYER])?;
        unsafe { view(value.targets, value.target_count) }
    }
}

/// 补全线程只读输入快照。 / Read-only input snapshot on a suggestion worker.
pub struct SuggestionRequest<'a> {
    /// 发起玩家名。 / Requester's player name.
    pub player: &'a str,
    /// 发起玩家 UUID。 / Requester's UUID.
    pub uuid: abi::Uuid,
    /// 发起玩家权限等级。 / Requester's permission level.
    pub level: u8,
    /// 完整输入，可能含斜杠。 / Whole input, possibly with the leading slash.
    pub input: &'a str,
    /// 光标 UTF-16 下标。 / Cursor in UTF-16 units.
    pub cursor: u32,
    /// 当前要替换的文本。 / The text being replaced.
    pub remaining: &'a str,
    /// 已解析的前序参数。 / Parsed preceding arguments.
    pub arguments: Arguments<'a>,
}

impl<'a> SuggestionRequest<'a> {
    /// # Safety
    /// 快照和所有嵌套视图在返回借用内有效。 / The snapshot and all nested views must remain valid for the returned borrow.
    #[doc(hidden)]
    pub unsafe fn from_abi(request: &'a abi::SuggestionRequest) -> Result<Self, Status> {
        Ok(Self {
            player: unsafe { request.player.as_str() }.ok_or(Status::INVALID)?,
            uuid: request.uuid,
            level: request.level,
            input: unsafe { request.input.as_str() }.ok_or(Status::INVALID)?,
            cursor: request.cursor,
            remaining: unsafe { request.remaining.as_str() }.ok_or(Status::INVALID)?,
            arguments: unsafe { Arguments::from_abi(request.arguments) }?,
        })
    }
}

/// 本次补全回调的输出。 / Output for one suggestion callback.
pub struct Suggestions<'a> {
    add: abi::SuggestionAddFn,
    output: *mut u8,
    scope: PhantomData<&'a mut ()>,
}

impl Suggestions<'_> {
    /// # Safety
    /// 输出地址和回调只在返回值的借用期内由当前线程持有。 / Output and callback must remain valid exclusively on this thread for the borrow.
    #[doc(hidden)]
    pub unsafe fn from_abi(add: abi::SuggestionAddFn, output: *mut u8) -> Self {
        Self {
            add,
            output,
            scope: PhantomData,
        }
    }

    /// 追加一个候选。 / Append a suggestion.
    pub fn add(&mut self, value: &str) -> Result<(), Status> {
        let status = unsafe { (self.add)(self.output, abi::Str::borrowed(value)) };
        if status == Status::OK {
            Ok(())
        } else {
            Err(status)
        }
    }
}
