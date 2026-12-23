//! 命令参数：怎么解析、补全什么、处理函数里是什么类型。
//! Command arguments: how they parse, what completes them and what the handler receives.
use super::{
    core::Core,
    error::{Error, Outcome, Result},
    id::{Dimension, PlayerId},
    island::{Entity, Island},
    server::Server,
    span::Span,
};
use crate::{Arguments, Status, abi};

/// 能从命令参数取出来的类型。 / Types that can be read from command arguments.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 不能从命令参数里取 / cannot be read from a command argument"
)]
pub trait FromArg: Sized + Send + 'static {
    /// 按声明的名字取值。 / Reads the argument declared under this name.
    fn from_arg(server: Server<'_>, args: Arguments<'_>, name: &str) -> Result<Self>;
}
macro_rules! from_arg {
    ($($ty:ty = |$args:ident, $name:ident| $take:expr;)*) => {$(
        impl FromArg for $ty {
            fn from_arg(_: Server<'_>, $args: Arguments<'_>, $name: &str) -> Result<Self> {
                Ok($take?)
            }
        }
    )*};
}
from_arg! {
    bool = |args, name| args.boolean(name);
    i32 = |args, name| args.integer(name).map(|v| v as i32);
    i64 = |args, name| args.integer(name);
    f64 = |args, name| args.number(name);
    String = |args, name| args.text(name).map(str::to_owned);
    abi::Location = |args, name| args.location(name);
    abi::BlockPos = |args, name| args.block_pos(name);
    Dimension = |args, name| Dimension::parse(args.text(name)?).ok_or(Status::INVALID);
}
/// 选中的玩家可能在别的岛上，给的是身份：要动他就 `server.with(id)` 投过去。
/// The player may be on another island, so this is an identity; reach them by `server.with(id)`.
impl FromArg for PlayerId {
    fn from_arg(server: Server<'_>, args: Arguments<'_>, name: &str) -> Result<Self> {
        match args.players(name) {
            Ok(all) => {
                let one = all.first().ok_or(Status::NOT_FOUND)?;
                let id = server.core.identify(one.handle);
                Ok(id.ok_or(Status::NOT_FOUND)?)
            }
            // 写的是名字，不在线的也认。 / Written as a name, which works offline too.
            Err(Status::INVALID) => {
                let known = server.known(args.text(name)?);
                Ok(known.ok_or(Status::NOT_FOUND)?)
            }
            Err(status) => Err(status.into()),
        }
    }
}
impl FromArg for Vec<PlayerId> {
    fn from_arg(server: Server<'_>, args: Arguments<'_>, name: &str) -> Result<Self> {
        let all = args.players(name)?.iter();
        // 刚好这时下线的就不算了。 / Whoever leaves at this very moment does not count.
        Ok(all
            .filter_map(|one| server.core.identify(one.handle))
            .collect())
    }
}
impl FromArg for Vec<Target> {
    fn from_arg(server: Server<'_>, args: Arguments<'_>, name: &str) -> Result<Self> {
        let all = args.entities(name)?.iter();
        let target = |one: &abi::CommandTarget| match one.flags & abi::TARGET_PLAYER {
            0 => Some(Target::Entity(Found(one.handle))),
            _ => server.core.identify(one.handle).map(Target::Player),
        };
        Ok(all.filter_map(target).collect())
    }
}
impl FromArg for Span {
    fn from_arg(_: Server<'_>, args: Arguments<'_>, name: &str) -> Result<Self> {
        args.text(name)?.parse().map_err(Error::new)
    }
}

/// 选择器选中的一个。 / One result of a selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// 玩家。 / A player.
    Player(PlayerId),
    /// 别的实体。 / Any other entity.
    Entity(Found),
}
/// 选择器选中的实体，只在这次回调里有效。 / An entity a selector found, valid for this callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found(abi::Handle);
impl Found {
    /// 在这座岛上就取出来；选到别的岛上的，用 [`Cmd::whole_world`](super::Cmd::whole_world) 才动得了。
    /// The entity if it is on this island. To touch those on others, declare the command with
    /// [`Cmd::whole_world`](super::Cmd::whole_world).
    pub fn on(self, island: Island<'_>) -> Option<Entity<'_>> {
        let here = island.api().entity_subject(self.0).is_ok();
        here.then(|| Entity::new(island, self.0))
    }
}

pub(super) type Hint =
    Box<dyn Fn(&'static Core, &Query<'_>, &mut Hints<'_, '_>) -> Result + Send + Sync>;
pub(super) type Take<T> = Box<dyn Fn(Server<'_>, Arguments<'_>, &str) -> Result<T> + Send + Sync>;
/// 一个参数的声明，用 [`arg`](crate::prelude::arg) 里的函数造。
/// One declared argument, made by the functions in [`arg`](crate::prelude::arg).
#[must_use = "交给 `.arg(..)` / pass it to `.arg(..)`"]
pub struct Arg<T> {
    pub(super) spec: Spec,
    pub(super) take: Take<T>,
}
pub(super) struct Spec {
    pub name: String,
    pub kind: u8,
    pub flags: u8,
    pub min: i64,
    pub max: i64,
    pub optional: bool,
    pub hint: Option<Hint>,
}
fn arg<T: FromArg>(name: impl Into<String>, kind: u8) -> Arg<T> {
    Arg {
        spec: Spec {
            name: name.into(),
            kind,
            flags: 0,
            min: 0,
            max: 0,
            optional: false,
            hint: None,
        },
        take: Box::new(T::from_arg),
    }
}
/// `true` / `false`。 / `true` or `false`.
pub fn flag(name: impl Into<String>) -> Arg<bool> {
    arg(name, abi::ARG_BOOL)
}
/// 整数，缺省不限范围。 / A whole number, of any size by default.
pub fn int(name: impl Into<String>) -> Arg<i32> {
    arg(name, abi::ARG_INTEGER).bounds(i32::MIN.into(), i32::MAX.into())
}
/// 长整数，金额这类用它。 / A 64-bit whole number, for amounts of money and the like.
pub fn long(name: impl Into<String>) -> Arg<i64> {
    arg(name, abi::ARG_LONG).bounds(i64::MIN, i64::MAX)
}
/// 小数。 / A decimal number.
pub fn number(name: impl Into<String>) -> Arg<f64> {
    arg(name, abi::ARG_DOUBLE).bounds(f64::MIN.to_bits() as i64, f64::MAX.to_bits() as i64)
}
/// 一个单词，不含空格。 / One word without spaces.
pub fn word(name: impl Into<String>) -> Arg<String> {
    arg(name, abi::ARG_WORD)
}
/// 单词或带引号的一段话。 / A word, or a phrase in quotes.
pub fn quoted(name: impl Into<String>) -> Arg<String> {
    arg(name, abi::ARG_QUOTED)
}
/// 余下的全部输入，只能放在最后。 / All the rest of the line; it comes last.
pub fn rest(name: impl Into<String>) -> Arg<String> {
    arg(name, abi::ARG_GREEDY)
}
/// 方块坐标，支持 `~` 和 `^`。 / A block position, with `~` and `^`.
pub fn block_pos(name: impl Into<String>) -> Arg<abi::BlockPos> {
    arg(name, abi::ARG_BLOCK_POS)
}
/// 精确坐标，带维度。 / An exact position with its dimension.
pub fn position(name: impl Into<String>) -> Arg<abi::Location> {
    arg(name, abi::ARG_VEC3)
}
/// 一名在线玩家，名字或选择器。 / One online player, by name or selector.
pub fn player(name: impl Into<String>) -> Arg<PlayerId> {
    let mut arg = arg(name, abi::ARG_PLAYER);
    arg.spec.flags = abi::SELECT_SINGLE;
    arg
}
/// 任意名在线玩家。 / Any number of online players.
pub fn players(name: impl Into<String>) -> Arg<Vec<PlayerId>> {
    arg(name, abi::ARG_PLAYER)
}
/// 任意个实体，玩家也算。 / Any number of entities, players included.
pub fn entities(name: impl Into<String>) -> Arg<Vec<Target>> {
    arg(name, abi::ARG_ENTITY)
}
/// 来过的人，在不在线都行，封禁、查余额用它。没来过就告诉执行的人。补全列在线的，隐身的不列。
/// Anyone who has been here, online or not, for bans and balances. An unknown name is told to
/// whoever ran it. Completion lists those online except hidden players.
pub fn anyone(name: impl Into<String>) -> Arg<PlayerId> {
    // 离线服和互通服的名字可能带空格和中文，所以认引号。
    // Offline and bridged servers have names with spaces or other letters, so quotes work too.
    let mut arg = arg(name, abi::ARG_QUOTED);
    arg.take = Box::new(|server, args, name| {
        PlayerId::from_arg(server, args, name).map_err(|error| match error.status() {
            Some(Status::NOT_FOUND) => {
                let written = args.text(name).unwrap_or_default();
                Error::say(server.answer("bamboo.unknown_player", &[("name", written.into())]))
            }
            _ => error,
        })
    });
    arg.spec.hint = Some(Box::new(|core, _, out| {
        let api = core.api;
        for row in api.online_players()?.iter().filter(|row| row.hidden == 0) {
            if let Ok(name) = api.known_name(row.uuid) {
                let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
                match plain {
                    true => out.add(&name),
                    false => out.add(format!("\"{name}\"")),
                }
            }
        }
        Ok(())
    }));
    arg
}
/// 时长：`1d12h`、`30m`、`perm`。写错了告诉执行的人该怎么写。
/// A length of time as `1d12h`, `30m` or `perm`. A mistake tells whoever ran it how to write one.
pub fn duration(name: impl Into<String>) -> Arg<Span> {
    let mut arg = arg(name, abi::ARG_WORD).one_of(["30m", "1h", "1d", "7d", "30d", "perm"]);
    arg.take = Box::new(|server, args, name| {
        let text = args.text(name)?;
        text.parse()
            .map_err(|_| Error::say(server.answer("bamboo.bad_duration", &[("text", text.into())])))
    });
    arg
}
/// 维度名，自带补全。 / A dimension, with completion.
pub fn dimension(name: impl Into<String>) -> Arg<Dimension> {
    arg(name, abi::ARG_IDENTIFIER).one_of(Dimension::ALL.map(Dimension::name))
}

impl<T> Arg<T> {
    fn bounds(mut self, min: i64, max: i64) -> Self {
        (self.spec.min, self.spec.max) = (min, max);
        self
    }
    /// 自己给候选。在专用线程上跑，读得到插件状态，碰不到世界。
    /// Your own completion. It runs on a thread of its own, with the plugin's state but no world.
    pub fn suggest<P: 'static, O: Outcome>(
        mut self,
        f: impl Fn(&P, &Query<'_>, &mut Hints<'_, '_>) -> O + Send + Sync + 'static,
    ) -> Self {
        self.spec.hint = Some(Box::new(move |core, query, out| {
            f(core.plugin()?, query, out).into_result()
        }));
        self
    }
    /// 固定的几个候选。只是提示，不限制输入。
    /// A fixed list to complete from. It only suggests and does not restrict the input.
    pub fn one_of<S: Into<String>>(mut self, all: impl IntoIterator<Item = S>) -> Self {
        let all: Vec<String> = all.into_iter().map(Into::into).collect();
        self.spec.hint = Some(Box::new(move |_, _, out| {
            all.iter().for_each(|one| out.add(one));
            Ok(())
        }));
        self
    }
    /// 可以不写。可选参数后面只能跟可选参数。
    /// May be left out. Only optional arguments can follow it.
    pub fn optional(mut self) -> Arg<Option<T>>
    where
        T: 'static,
    {
        self.spec.optional = true;
        let take = self.take;
        Arg {
            spec: self.spec,
            take: Box::new(move |server, args, name| match args.has(name) {
                true => take(server, args, name).map(Some),
                false => Ok(None),
            }),
        }
    }
    /// 可以不写，不写就是这个值。 / May be left out, and is then this value.
    pub fn or(self, value: T) -> Arg<T>
    where
        T: Clone + Send + Sync + 'static,
    {
        let Arg { spec, take } = self.optional();
        Arg {
            spec,
            take: Box::new(move |server, args, name| {
                Ok(take(server, args, name)?.unwrap_or_else(|| value.clone()))
            }),
        }
    }
}
impl Arg<i32> {
    /// 闭区间。范围外客户端就标红，不会进处理函数。
    /// Both ends included. The client marks anything outside in red and the handler never sees it.
    pub fn range(self, range: std::ops::RangeInclusive<i32>) -> Self {
        self.bounds((*range.start()).into(), (*range.end()).into())
    }
}
impl Arg<i64> {
    /// 闭区间。 / Both ends included.
    pub fn range(self, range: std::ops::RangeInclusive<i64>) -> Self {
        self.bounds(*range.start(), *range.end())
    }
}
impl Arg<f64> {
    /// 闭区间。 / Both ends included.
    pub fn range(self, range: std::ops::RangeInclusive<f64>) -> Self {
        self.bounds(range.start().to_bits() as i64, range.end().to_bits() as i64)
    }
}

/// 补全请求。 / A request for completion.
pub struct Query<'a> {
    pub(super) server: Server<'a>,
    pub(super) request: crate::SuggestionRequest<'a>,
}
impl<'a> Query<'a> {
    /// 谁在输入。 / Who is typing.
    pub fn player(&self) -> PlayerId {
        self.request.uuid.into()
    }
    /// 已经输入的那半截。 / What is typed of this argument so far.
    pub fn typed(&self) -> &str {
        self.request.remaining
    }
    /// 前面已经写好的参数。 / An argument already written before this one.
    pub fn get<T: FromArg>(&self, name: &str) -> Option<T> {
        T::from_arg(self.server, self.request.arguments, name).ok()
    }
    /// 服务端；这里没有世界，只能查名单和注册表。
    /// The server. There is no world here, only names and registries.
    pub fn server(&self) -> Server<'a> {
        self.server
    }
}
/// 候选列表。 / The list of suggestions.
pub struct Hints<'a, 'b> {
    pub(super) out: &'a mut crate::Suggestions<'b>,
    pub(super) typed: &'a str,
}
impl Hints<'_, '_> {
    /// 加一个候选；和已经输入的对不上就跳过，不分大小写。
    /// Adds a suggestion, skipping what does not start with the input so far; case is ignored.
    pub fn add(&mut self, value: impl AsRef<str>) {
        let value = value.as_ref();
        let bare = |text: &str| text.trim_start_matches('"').to_lowercase();
        if bare(value).starts_with(&bare(self.typed)) {
            let _ = self.out.add(value);
        }
    }
}
