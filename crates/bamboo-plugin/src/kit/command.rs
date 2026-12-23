//! 命令：声明一次参数，解析、范围检查、客户端补全、用法和处理函数的参数类型全从这一处来。
//! Commands: declare each argument once, and parsing, ranges, completion, usage and the types the
//! handler receives all come from it.
use super::{
    app::Record,
    arg::{Arg, Hint, Hints, Query, Spec},
    core::{Core, check, guard},
    error::{Error, Outcome, Result, blame},
    island::World,
    player::Player,
    server::Server,
    text::{Text, text},
};
use crate::{Arguments, Status, abi};
use std::{fmt::Write, marker::PhantomData, sync::Arc, sync::atomic::AtomicU32};

/// 一次命令调用。 / One run of a command.
#[derive(Clone, Copy)]
pub struct Call<'a> {
    server: Server<'a>,
    sender: abi::Handle,
    usage: &'a str,
    /// 就在这条命令的回调里，能走宿主的回话。 / Within the command itself, so the host can answer.
    direct: bool,
}
impl<'a> Call<'a> {
    /// 发命令的玩家；不是玩家时告诉执行的人「只能由玩家执行」。
    /// The player who ran it, or a line telling whoever did that only players can.
    #[track_caller]
    pub fn player(self) -> Result<Player<'a>> {
        blame!({
            match self.try_player() {
                Some(player) => Ok(player),
                None => Err(Error::say(self.phrase("bamboo.players_only", &[]))),
            }
        })
    }
    /// 发命令的玩家；控制台、命令方块这些是空。
    /// The player who ran it, `None` for the console, command blocks and the like.
    pub fn try_player(self) -> Option<Player<'a>> {
        (self.sender != 0).then(|| Player::new(self.server, self.sender))
    }
    /// 回给执行的人：玩家看聊天，控制台看日志。命令方块、RCON 靠 1.4 的 `reply` 才收得到，服务端没接上
    /// 时这些来源的回话写进日志。
    ///
    /// Answers whoever ran it: players in chat, the console in its log. Command blocks and RCON
    /// only hear it through 1.4 `reply`; where the server does not provide it, answers to them go
    /// to the log.
    #[track_caller]
    pub fn reply(self, text: impl Into<Text>) -> Result {
        blame!({
            let (core, text) = (self.server.core, text.into());
            if self.direct {
                match core.api.reply_json(&text.json()) {
                    Err(Status::TOO_OLD | Status::UNAVAILABLE | Status::NO_CONTEXT) => {}
                    other => return Ok(other?),
                }
            }
            match self.sender {
                0 => {
                    self.server.info(text.plain());
                    Ok(())
                }
                player => Ok(core.tell(player, &text)?),
            }
        })
    }
    /// 用执行的人的语言写的一句，见 [`Messages`](super::Messages)。
    /// A phrase in the language of whoever ran it, see [`Messages`](super::Messages).
    pub fn phrase(self, key: &str, args: &[(&str, Text)]) -> Text {
        self.server.core.phrase(self.sender, key, args)
    }
    /// 用执行的人的语言回一句。 / Answers with a phrase in their language.
    #[track_caller]
    pub fn tell(self, key: &str, args: &[(&str, Text)]) -> Result {
        blame!(self.reply(self.phrase(key, args)))
    }
    /// 一长串分页回：`lines` 的第 `page` 页，一页 `size` 行，底下是能点的「上一页 / 下一页」，点了执行
    /// `turn` 加页码，例如 `/home list`。页码从 1 数，超出时告诉他一共几页。
    ///
    /// Answers with one page of many lines, `size` to a page, and clickable previous and next
    /// below that run `turn` with a page number, such as `/home list`. Pages count from 1; one out
    /// of range tells how many there are.
    #[track_caller]
    pub fn pages<L: Into<Text>>(
        self,
        turn: &str,
        page: i32,
        size: usize,
        lines: impl IntoIterator<Item = L>,
    ) -> Result {
        blame!({
            let (lines, size) = (Vec::from_iter(lines), size.max(1));
            let pages = lines.len().div_ceil(size).max(1);
            let at = usize::try_from(page).unwrap_or(0);
            if !(1..=pages).contains(&at) {
                return self.tell("bamboo.no_page", &[("pages", pages.into())]);
            }
            let shown = lines.into_iter().skip((at - 1) * size).take(size);
            let mut all: Vec<Text> = shown.map(Into::into).collect();
            if pages > 1 {
                let args = [("page", at.into()), ("pages", pages.into())];
                let mut foot = Text::default().gray();
                if at > 1 {
                    let back = self.phrase("bamboo.previous", &[]).yellow();
                    foot = foot
                        .child(back.run(format!("{turn} {}", at - 1)))
                        .child("  ");
                }
                foot = foot.child(self.phrase("bamboo.page", &args));
                if at < pages {
                    let on = self.phrase("bamboo.next", &[]).yellow();
                    foot = foot.child("  ").child(on.run(format!("{turn} {}", at + 1)));
                }
                all.push(foot);
            }
            self.reply(Text::join(all, "\n"))
        })
    }
    /// 执行的人的名字，不是玩家时是 `Console`。 / Their name, `Console` when not a player.
    pub fn name(self) -> String {
        self.try_player()
            .map_or_else(|| "Console".into(), Player::name)
    }
    /// 这条命令的用法，例如 `/rules [page]`。 / How this command is written, such as `/rules [page]`.
    pub fn usage(self) -> &'a str {
        self.usage
    }
    /// 服务端。 / The server.
    pub fn server(self) -> Server<'a> {
        self.server
    }
}
impl Server<'_> {
    /// 正在执行命令的人的语言；不在命令里就是控制台的。
    /// In the language of whoever is running a command, the console's elsewhere.
    pub(super) fn answer(self, key: &str, args: &[(&str, Text)]) -> Text {
        self.core.phrase(SENDER.get(), key, args)
    }
}
thread_local! {
    /// 参数取值时只有名字和值，出错的话要用执行人的语言说。
    /// Arguments are read without the call, yet their mistakes speak the sender's language.
    static SENDER: std::cell::Cell<abi::Handle> = const { std::cell::Cell::new(0) };
}

/// 回给一名玩家，和他自己发了命令一样。 / Answers a player as if they had run a command.
impl<'a> From<Player<'a>> for Call<'a> {
    fn from(player: Player<'a>) -> Self {
        Self {
            server: player.server,
            sender: player.handle(),
            usage: "",
            direct: false,
        }
    }
}

/// 参数元组后面接一个。 / An argument tuple with one more.
pub trait Push<T> {
    /// 接好的元组。 / The longer tuple.
    type Out;
    #[doc(hidden)]
    fn push(self, value: T) -> Self::Out;
}
/// 处理函数。参数个数和类型必须和 `.arg(..)` 声明的一致；第一个参数写 `Player` 就自动只许玩家执行。
/// A handler. Its parameters must match the `.arg(..)` declared; a first parameter of `Player`
/// makes the command players-only.
#[diagnostic::on_unimplemented(
    message = "处理函数的参数和命令声明的不一致 / the handler's parameters do not match the command",
    label = "这里应该是 `fn(&Self, Call 或 Player, 每个 .arg(..) 各一个参数)` / expected `fn(&Self, Call or Player, one parameter per .arg(..))`",
    note = "`.optional()` 对应 `Option<T>`，`.or(值)` 对应 `T` / `.optional()` gives `Option<T>`, `.or(value)` gives `T`",
    note = "写了 `.whole_world()` 的多一个 `World`：`fn(&Self, World, Call, ..)` / `.whole_world()` adds a `World`: `fn(&Self, World, Call, ..)`"
)]
pub trait Handler<P, A, W, By>: Send + Sync + 'static {
    #[doc(hidden)]
    fn call(&self, plugin: &P, call: Call<'_>, args: A) -> Result;
}
/// 任何人都能执行。 / Anyone can run it.
pub struct Anyone;
/// 只许玩家执行。 / Only players can run it.
pub struct Players;
/// 借执行人所在的岛。 / Borrows the sender's island.
pub struct Near;
/// 借整个世界。 / Borrows the whole world.
pub struct Wide;

macro_rules! arity {
    ($($name:ident)*) => {
        impl<$($name,)* Last> Push<Last> for ($($name,)*) {
            type Out = ($($name,)* Last,);
            #[allow(non_snake_case)]
            fn push(self, last: Last) -> Self::Out {
                let ($($name,)*) = self;
                ($($name,)* last,)
            }
        }
        arity!(@handler Near Anyone |call| [call] [Call<'_>] $($name)*);
        arity!(@handler Near Players |call| [call.player()?] [Player<'_>] $($name)*);
        arity!(@handler Wide Anyone |call| [World::new(call.server), call] [World<'_>, Call<'_>] $($name)*);
    };
    (@handler $width:ident $by:ident |$call:ident| [$($pass:expr),*] [$($head:ty),*] $($name:ident)*) => {
        impl<P, F, O: Outcome, $($name),*> Handler<P, ($($name,)*), $width, ($by, O)> for F
        where
            F: Fn(&P, $($head,)* $($name),*) -> O + Send + Sync + 'static,
        {
            #[allow(non_snake_case)]
            fn call(&self, plugin: &P, $call: Call<'_>, ($($name,)*): ($($name,)*)) -> Result {
                self(plugin, $($pass,)* $($name),*).into_result()
            }
        }
    };
}
arity!();
arity!(A);
arity!(A B);
arity!(A B C);
arity!(A B C D);
arity!(A B C D E);

type Run = Box<dyn Fn(Call<'_>, Arguments<'_>) -> Result + Send + Sync>;
struct Exec {
    run: Run,
    strikes: AtomicU32,
}

type TakeAll<A> = Box<dyn Fn(Server<'_>, Arguments<'_>) -> Result<A> + Send + Sync>;
/// 正在声明的命令。`A` 是到目前为止的参数元组。
/// A command being declared. `A` is the tuple of its arguments so far.
#[must_use = "还要 `.run(处理函数)`，再交给 `app.command(..)` / add `.run(handler)` and pass it to `app.command(..)`"]
pub struct Cmd<A, W = Near> {
    head: Head,
    args: Vec<Spec>,
    take: TakeAll<A>,
    width: PhantomData<fn() -> W>,
}
struct Head {
    name: String,
    about: String,
    level: u8,
    permission: Option<(String, u8)>,
    world: bool,
    replace: bool,
}
/// 声明完的命令。 / A complete command.
#[must_use = "交给 `app.command(..)` 才会登记 / pass it to `app.command(..)` to register it"]
pub struct Command<P> {
    head: Head,
    args: Vec<Spec>,
    run: Option<Run>,
    subs: Vec<Command<P>>,
    plugin: PhantomData<fn(&P)>,
}
/// 能登记的命令。 / What can be registered as a command.
#[diagnostic::on_unimplemented(
    message = "这条命令还没有处理函数，或者处理函数是给别的插件写的 / this command has no handler yet, or one for another plugin",
    label = "先接上 `.run(处理函数)` 或 `.sub(..)` / finish it with `.run(handler)` or `.sub(..)`"
)]
pub trait IntoCommand<P> {
    #[doc(hidden)]
    fn into_command(self) -> Command<P>;
}
impl<P> IntoCommand<P> for Command<P> {
    fn into_command(self) -> Self {
        self
    }
}

/// 开始声明一条命令，名字不带斜杠，中文也行。 / Starts a command, named without its slash.
pub fn cmd(name: impl Into<String>) -> Cmd<()> {
    Cmd {
        head: Head {
            name: name.into(),
            about: String::new(),
            level: 0,
            permission: None,
            world: false,
            replace: false,
        },
        args: Vec::new(),
        take: Box::new(|_, _| Ok(())),
        width: PhantomData,
    }
}
impl<A: 'static, W: 'static> Cmd<A, W> {
    /// 一句话说明，出现在自动帮助里。写 [`Messages`](super::Messages) 里的键就按语言显示。
    /// A line for the automatic help. A key of your [`Messages`](super::Messages) shows it in each
    /// reader's language.
    pub fn about(mut self, about: impl Into<String>) -> Self {
        self.head.about = about.into();
        self
    }
    /// 最低 OP 等级，0–4，缺省 0 谁都行。 / The lowest OP level, 0-4; 0 for anyone by default.
    pub fn level(mut self, level: u8) -> Self {
        self.head.level = level;
        self
    }
    /// 命名权限和它的缺省等级。节点顺带登记。
    /// A named permission and its default level. This declares the node too.
    pub fn permission(mut self, node: impl Into<String>, level: u8) -> Self {
        self.head.permission = Some((node.into(), level));
        self
    }
    /// 占住和原版重名的短名，原版那条改叫 `/minecraft:<名字>`。1.4 的 `override_command`，服务端没
    /// 接上时插件装不上。只写在最上面那条。
    ///
    /// Takes the short name from a vanilla command, which stays as `/minecraft:<name>`. Uses 1.4
    /// `override_command`; where the server does not provide it the plugin fails to load. Only on
    /// the topmost command.
    pub fn replace_vanilla(mut self) -> Self {
        self.head.replace = true;
        self
    }
    /// 加一个参数，处理函数按同样的顺序多一个参数。
    /// Adds an argument; the handler gains a parameter in the same place.
    pub fn arg<T: 'static>(mut self, arg: Arg<T>) -> Cmd<A::Out, W>
    where
        A: Push<T>,
    {
        let (before, name, take) = (self.take, arg.spec.name.clone(), arg.take);
        self.args.push(arg.spec);
        Cmd {
            head: self.head,
            args: self.args,
            take: Box::new(move |server, args| {
                Ok(before(server, args)?.push(take(server, args, &name)?))
            }),
            width: PhantomData,
        }
    }
    /// 处理函数。 / The handler.
    pub fn run<P: 'static, By>(self, handler: impl Handler<P, A, W, By>) -> Command<P> {
        let take = self.take;
        let run: Run = Box::new(move |call, args| {
            let plugin = call.server.core.plugin()?;
            handler.call(plugin, call, take(call.server, args)?)
        });
        Command {
            head: self.head,
            args: self.args,
            run: Some(run),
            subs: Vec::new(),
            plugin: PhantomData,
        }
    }
}
impl<A: 'static> Cmd<A> {
    /// 执行时借走整个世界，所有岛停下来等；给统计、清理这类管理命令用。处理函数多一个 `World`：
    /// `fn(&self, world: World, call: Call, ..)`。只写在最上面那条命令上。
    ///
    /// Borrows the whole world while every island waits, for statistics and cleanups. The handler
    /// gains a `World`: `fn(&self, world: World, call: Call, ..)`. Only on the topmost command.
    pub fn whole_world(mut self) -> Cmd<A, Wide> {
        self.head.world = true;
        Cmd {
            head: self.head,
            args: self.args,
            take: self.take,
            width: PhantomData,
        }
    }
}
impl Cmd<()> {
    /// 变成命令组，只写组名时显示自动生成的帮助。
    /// Makes this a group; on its own it shows a help page made from its parts.
    #[allow(
        clippy::should_implement_trait,
        reason = "a subcommand, not a subtraction"
    )]
    pub fn sub<P: 'static>(self, command: impl IntoCommand<P>) -> Command<P> {
        Command {
            head: self.head,
            args: Vec::new(),
            run: None,
            subs: vec![command.into_command()],
            plugin: PhantomData,
        }
    }
}
/// 自动帮助里的一行。 / One line of the automatic help.
struct Entry {
    usage: String,
    about: String,
    permission: Option<String>,
}
impl<P: 'static> Command<P> {
    /// 再挂一个子命令。命令本身也可以有处理函数。
    /// Adds a subcommand. The command itself may have a handler too.
    #[allow(
        clippy::should_implement_trait,
        reason = "a subcommand, not a subtraction"
    )]
    pub fn sub(mut self, command: impl IntoCommand<P>) -> Self {
        self.subs.push(command.into_command());
        self
    }
    pub(super) fn name(&self) -> &str {
        &self.head.name
    }
    fn usage(&self, path: &str) -> String {
        let mut usage = path.to_owned();
        for arg in &self.args {
            let _ = match arg.optional {
                true => write!(usage, " [{}]", arg.name),
                false => write!(usage, " <{}>", arg.name),
            };
        }
        usage
    }
    fn help(&self, path: &str, out: &mut Vec<Entry>) {
        if self.run.is_some() {
            out.push(Entry {
                usage: self.usage(path),
                about: self.head.about.clone(),
                permission: self.head.permission.as_ref().map(|p| p.0.clone()),
            });
        }
        for sub in &self.subs {
            sub.help(&format!("{path} {}", sub.head.name), out);
        }
    }

    /// 展开成宿主要的节点表并登记，返回要一直留着的回调记录。
    /// Expands into the host's node table, registers it and returns the records to keep.
    pub(super) fn register(self, core: &'static Core) -> Result<Vec<Record>> {
        let mut tree = Tree {
            core,
            nodes: Vec::new(),
            names: Vec::new(),
            permissions: Vec::new(),
            keep: Vec::new(),
        };
        let (world, replace) = (self.head.world, self.head.replace);
        let name = self.head.name.clone();
        tree.add(self, abi::COMMAND_ROOT, format!("/{name}"))?;
        let nodes: Vec<_> = tree
            .nodes
            .iter()
            .zip(&tree.names)
            .map(|(node, name)| abi::CommandTreeNode {
                name: abi::Str::borrowed(name),
                ..*node
            })
            .collect();
        let permissions: Vec<_> = tree
            .permissions
            .iter()
            .map(|node| abi::Str::borrowed(node.as_deref().unwrap_or("")))
            .collect();
        let register = core.host().permission_tree.ok_or(Status::TOO_OLD)?;
        check(unsafe {
            let (nodes, count) = (nodes.as_ptr(), nodes.len());
            register(world.into(), nodes, permissions.as_ptr(), count)
        })?;
        if replace {
            core.registrar.override_command(&name)?;
        }
        Ok(tree.keep)
    }
}
struct Tree {
    core: &'static Core,
    nodes: Vec<abi::CommandTreeNode>,
    names: Vec<String>,
    permissions: Vec<Option<String>>,
    keep: Vec<Record>,
}
/// 命令回调的 `user` 指向它。 / What `user` of a command callback points at.
struct Runs {
    core: &'static Core,
    path: String,
    usage: String,
    exec: Arc<Exec>,
}
struct Asks {
    core: &'static Core,
    path: String,
    hint: Hint,
    strikes: AtomicU32,
}

fn help(lines: &[Entry], call: Call<'_>) -> Result {
    let may = |entry: &&Entry| match (&entry.permission, call.try_player()) {
        (Some(node), Some(player)) => player.has(node),
        _ => true,
    };
    let lines = lines.iter().filter(may).map(|entry| {
        let usage = &entry.usage;
        let line = text(usage).yellow().suggest(usage.clone());
        match entry.about.as_str() {
            "" => line,
            about => line + text("  ") + call.phrase(about, &[]).gray(),
        }
    });
    call.reply(Text::join(lines, "\n"))
}
impl Tree {
    fn add<P: 'static>(&mut self, command: Command<P>, parent: u32, path: String) -> Result {
        let usage = command.usage(&path);
        let mut entries = Vec::new();
        command.help(&path, &mut entries);
        let Command {
            head,
            args,
            run,
            subs,
            ..
        } = command;
        if parent != abi::COMMAND_ROOT && (head.world || head.replace) {
            return Err(Error::new(format!(
                "{path}: `whole_world` 和 `replace_vanilla` 只能写在最上面那条命令上 / only go on the topmost command"
            )));
        }
        if let Some((node, level)) = &head.permission {
            self.core.registrar.permission_node(node, *level)?;
        }
        let run = run.unwrap_or_else(|| Box::new(move |call, _| help(&entries, call)));
        let exec = Arc::new(Exec {
            run,
            strikes: AtomicU32::new(0),
        });
        // 参数写不全时停在最后一个能执行的节点；必填参数没写完由客户端标红。
        // A line may end at any node from the last required argument on; the client marks one that
        // stops earlier.
        let first = args.iter().take_while(|arg| !arg.optional).count();
        if args[first..].iter().any(|arg| !arg.optional) {
            return Err(Error::new(format!(
                "{usage}: 可选参数后面不能再有必填参数 / a required argument cannot follow an optional one"
            )));
        }
        let entry = |tree: &mut Self| {
            let runs = Arc::new(Runs {
                core: tree.core,
                path: path.clone(),
                usage: usage.clone(),
                exec: exec.clone(),
            });
            let user = Arc::as_ptr(&runs) as u64;
            tree.keep.push(runs);
            user
        };
        // 写了命名权限的节点归权限系统管，宿主不许再带 OP 等级。
        // Nodes with a named permission belong to the permission system and carry no OP level.
        let level = match head.permission {
            Some(_) => 0,
            None => head.level,
        };
        let literal = abi::CommandTreeNode {
            parent,
            kind: abi::ARG_LITERAL,
            level,
            ..Default::default()
        };
        let top = self.push(literal, head.name, head.permission.map(|p| p.0));
        let mut last = top;
        if first == 0 {
            let user = entry(self);
            self.nodes[last as usize].execute = Some(execute);
            self.nodes[last as usize].user = user;
        }
        for (at, arg) in args.into_iter().enumerate() {
            let mut node = abi::CommandTreeNode {
                parent: last,
                kind: arg.kind,
                flags: arg.flags,
                min: arg.min,
                max: arg.max,
                level,
                ..Default::default()
            };
            if at + 1 >= first {
                node.execute = Some(execute);
                node.user = entry(self);
            }
            if let Some(hint) = arg.hint {
                let asks = Arc::new(Asks {
                    core: self.core,
                    path: usage.clone(),
                    hint,
                    strikes: AtomicU32::new(0),
                });
                node.suggest = Some(suggest);
                node.suggest_user = Arc::as_ptr(&asks) as u64;
                self.keep.push(asks);
            }
            last = self.push(node, arg.name, None);
        }
        for sub in subs {
            let path = format!("{path} {}", sub.head.name);
            self.add(sub, top, path)?;
        }
        Ok(())
    }
    fn push(&mut self, node: abi::CommandTreeNode, name: String, node_of: Option<String>) -> u32 {
        self.nodes.push(node);
        self.names.push(name);
        self.permissions.push(node_of);
        self.nodes.len() as u32 - 1
    }
}

unsafe extern "C" fn execute(
    sender: abi::Handle,
    args: abi::CommandArguments,
    user: u64,
) -> Status {
    let runs = unsafe { &*(user as *const Runs) };
    let core = runs.core;
    let call = Call {
        server: Server::new(core),
        sender,
        usage: &runs.usage,
        direct: true,
    };
    let run = || {
        let args = unsafe { Arguments::from_abi(args) }?;
        // 命令里可以再触发命令，用完放回原来的人。 / Commands may nest, so the sender is put back.
        let before = SENDER.replace(sender);
        let result = (runs.exec.run)(call, args);
        SENDER.set(before);
        // `say` 的话走命令自己的回话，RCON 和命令方块也听得到。
        // A spoken line goes through the command's own answer, which RCON and command blocks hear.
        match &result {
            Err(error) if let Some(line) = error.spoken() => call.reply(line),
            _ => result,
        }
    };
    guard(core, &runs.path, &runs.exec.strikes, run, || sender)
}
unsafe extern "C" fn suggest(
    request: *const abi::SuggestionRequest,
    add: abi::SuggestionAddFn,
    output: *mut u8,
    user: u64,
) -> Status {
    let asks = unsafe { &*(user as *const Asks) };
    let core = asks.core;
    let run = || {
        let request = unsafe { request.as_ref() }.ok_or(Status::INVALID)?;
        let request = unsafe { crate::SuggestionRequest::from_abi(request) }?;
        let typed = request.remaining;
        let mut out = unsafe { crate::Suggestions::from_abi(add, output) };
        let mut hints = Hints {
            out: &mut out,
            typed,
        };
        let server = Server::new(core);
        (asks.hint)(core, &Query { server, request }, &mut hints)
    };
    guard(core, &asks.path, &asks.strikes, run, || 0)
}
