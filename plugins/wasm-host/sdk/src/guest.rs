//! 插件特征、清单和导出适配。 / The plugin trait, its manifest and the export adapter.
use crate::{
    Arguments, CommandNode, CommandScope, Event, Status, SuggestionRequest, Suggestions, bindings,
    priority,
};
use std::{any::Any, cell::RefCell, marker::PhantomData};

/// 插件清单。 / The plugin manifest.
#[derive(Clone, Copy, Debug)]
pub struct Manifest {
    id: &'static str,
    version: &'static str,
    name: &'static str,
    description: &'static str,
    single: Option<bool>,
}

impl Manifest {
    /// `id` 只用小写字母、数字和下划线，并且等于 `.wasm` 的文件名。
    /// `id` uses lowercase letters, digits and underscores and equals the `.wasm` file name.
    ///
    /// 后面要接 [`Self::pooled`] 或 [`Self::single`]，不写编译不过。
    /// Follow it with [`Self::pooled`] or [`Self::single`]; leaving both out fails to compile.
    pub const fn new(id: &'static str, version: &'static str) -> Self {
        Self {
            id,
            version,
            name: "",
            description: "",
            single: None,
        }
    }
    /// 显示名。 / Display name.
    pub const fn name(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }
    /// 一句话说明。 / One-line description.
    pub const fn description(mut self, description: &'static str) -> Self {
        self.description = description;
        self
    }
    /// 每条线程用自己的实例，各岛并行。实例的内存各是各的：`self` 里的字段、`static`、`Mutex` 都
    /// 不互通，全服共用的数据放 [`Shared`](crate::Shared)、[`Counter`](crate::Counter)。
    ///
    /// Threads use their own instances and islands run in parallel. Each instance has its own
    /// memory: fields of `self`, `static`s and a `Mutex` are not shared. Server-wide data belongs in
    /// [`Shared`](crate::Shared) and [`Counter`](crate::Counter).
    pub const fn pooled(mut self) -> Self {
        self.single = Some(false);
        self
    }
    /// 只用一个实例：回调共享同一份内存，同一时间只有一个回调在跑，其余的等待或被跳过。出错换实例
    /// 时内存从头来，要留住的照样放 [`Shared`](crate::Shared)。
    ///
    /// Use one instance: callbacks share one memory and run one at a time while the others wait or
    /// are skipped. A fault replaces the instance and its memory starts over, so what must last
    /// belongs in [`Shared`](crate::Shared) as well.
    pub const fn single(mut self) -> Self {
        self.single = Some(true);
        self
    }
    #[doc(hidden)]
    pub const fn decided(&self) -> bool {
        self.single.is_some()
    }

    fn render(&self) -> String {
        fn quoted(text: &str) -> String {
            let mut out = String::with_capacity(text.len() + 2);
            out.push('"');
            for c in text.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        format!(
            "id = {}\nversion = {}\nabi = \"1.4\"\ninstances = \"{}\"\nname = {}\ndescription = {}\n",
            quoted(self.id),
            quoted(self.version),
            if self.single == Some(true) {
                "single"
            } else {
                "pooled"
            },
            quoted(self.name),
            quoted(self.description),
        )
    }
}

/// 只在 `load` 里使用的登记入口。 / Registration, usable during `load` only.
pub struct Registrar(());

fn done(result: Result<(), i32>) -> Result<(), Status> {
    result.map_err(Status)
}

impl Registrar {
    /// Register a namespaced play channel for this component.
    pub fn channel(&self, name: &str) -> Result<(), Status> {
        done(bindings::register_channel(name))
    }
    /// Declare the default operator level for a permission.
    pub fn permission_node(&self, node: &str, level: u8) -> Result<(), Status> {
        done(bindings::permission_node(node, level))
    }
    /// Answer permission queries via [`Plugin::on_permission`] or [`Plugin::on_permission_query`].
    pub fn permission_provider(&self, user: u64) -> Result<(), Status> {
        done(bindings::permission_provider(user))
    }
    /// Register a command tree with one optional permission per node.
    pub fn command_tree_with_permissions(
        &self,
        scope: CommandScope,
        nodes: &[CommandNode<'_>],
        permissions: &[Option<&str>],
    ) -> Result<(), Status> {
        if nodes.len() != permissions.len() {
            return Err(Status::INVALID);
        }
        let nodes: Vec<_> = nodes.iter().map(|node| node.to_wit()).collect();
        let names: Vec<_> = permissions
            .iter()
            .map(|v| v.unwrap_or_default().to_owned())
            .collect();
        done(bindings::permission_tree(scope as u8, &nodes, &names))
    }

    /// 登记普通监听器。`user` 原样传回 [`Plugin::on_event`]。
    /// Register a listener; `user` comes back in [`Plugin::on_event`].
    pub fn event(
        &self,
        kind: u16,
        priority: u8,
        ignore_cancelled: bool,
        user: u64,
    ) -> Result<(), Status> {
        if priority >= priority::MONITOR {
            return Err(Status::INVALID);
        }
        done(bindings::listen(
            kind,
            priority,
            u8::from(ignore_cancelled),
            user,
        ))
    }
    /// 登记只读观察者：它对取消位和事件内容的修改都不采用。
    /// Register a read-only monitor whose flag changes and edits are dropped.
    pub fn monitor(&self, kind: u16, ignore_cancelled: bool, user: u64) -> Result<(), Status> {
        done(bindings::listen(
            kind,
            priority::MONITOR,
            u8::from(ignore_cancelled),
            user,
        ))
    }
    /// 同 [`Self::event`]，但只有发生在自己 [`watch_region`](crate::api::watch_region) 圈过的地方才来，
    /// 只能用在带坐标的事件上；圈外一点开销都没有。
    ///
    /// As [`Self::event`], but only for events with a position inside your
    /// [`watch_region`](crate::api::watch_region) boxes; it costs nothing outside them.
    pub fn listen_in(
        &self,
        kind: u16,
        priority: u8,
        ignore_cancelled: bool,
        user: u64,
    ) -> Result<(), Status> {
        done(bindings::listen_in(
            kind,
            priority,
            u8::from(ignore_cancelled),
            user,
        ))
    }
    /// 两座岛合并时，这个槽两边的值交给 [`Plugin::on_islands_merged`] 并成一个；没登记的槽留接收岛的。
    /// When islands merge, hand both values of this slot to [`Plugin::on_islands_merged`]; other
    /// slots keep the receiving island's value.
    pub fn on_islands_merged(&self, slot: u64, user: u64) -> Result<(), Status> {
        done(bindings::on_islands_merged(slot, user))
    }
    /// 让自己登记过的命令占住和原版重名的短名，原版那条改叫 `minecraft:<root>`。别的插件先占了是
    /// `REFUSED`。
    /// Let a command you registered take the short name of a vanilla one, which stays available as
    /// `minecraft:<root>`. `REFUSED` when another plugin took it first.
    pub fn override_command(&self, root: &str) -> Result<(), Status> {
        done(bindings::override_command(root))
    }
    /// 说好 `BlockChanges` 要哪些原因的变化，`causes` 是几个 `1 << CAUSE_*` 合起来，说几次就加在一起。
    /// 没说就一条都不来。事件本身照常用 [`Self::monitor`] 登记。
    ///
    /// Choose which causes `BlockChanges` reports, as `1 << CAUSE_*` bits that add up over calls.
    /// Without this none arrive. The event itself is registered as usual with [`Self::monitor`].
    ///
    /// ```no_run
    /// # use bamboo_wasm::{Registrar, Status, abi, kind};
    /// # fn load(registrar: &Registrar) -> Result<(), Status> {
    /// registrar.watch_blocks(1 << abi::CAUSE_PLAYER | 1 << abi::CAUSE_EXPLOSION)?;
    /// registrar.monitor(kind::BLOCK_CHANGES, false, 0)
    /// # }
    /// ```
    pub fn watch_blocks(&self, causes: u32) -> Result<(), Status> {
        done(bindings::watch_blocks(causes))
    }
    /// 登记带一段原文参数的根命令。 / Register a root command taking one raw argument.
    pub fn command(&self, name: &str, level: u8, user: u64) -> Result<(), Status> {
        done(bindings::command(name, level, user))
    }
    /// 登记父节点在前的一棵命令树。 / Register one parent-first command tree.
    pub fn command_tree(
        &self,
        scope: CommandScope,
        nodes: &[CommandNode<'_>],
    ) -> Result<(), Status> {
        let nodes: Vec<_> = nodes.iter().map(|node| node.to_wit()).collect();
        done(bindings::command_tree(scope as u8, &nodes))
    }
}

/// 一个组件插件。每个实例各有一份 `Self`。
/// A component plugin; every instance holds its own `Self`.
pub trait Plugin: Sized + 'static {
    /// 清单。 / The manifest.
    const MANIFEST: Manifest;

    /// Called after disable on a development restart only. At most 1 MiB per component.
    fn save_dev_state(&self) -> Vec<u8> {
        Vec::new()
    }
    /// Runs once on the initial instance, after load and before enable.
    fn restore_dev_state(&mut self, _state: &[u8]) {}

    /// 权限提供者只凭自己的数据回答，碰不到世界。`false` 就是不允许，原版命令
    /// （`minecraft.command.<名字>`）和选择器也来问，没见过的节点答 `false` 会把它们全关掉，所以平时写
    /// [`Self::on_permission_query`]。
    ///
    /// A permission provider must answer from local state. No world access is available. `false`
    /// denies, and vanilla commands (`minecraft.command.<name>`) and selectors are asked about too:
    /// answering `false` to nodes you do not know switches them all off, so prefer
    /// [`Self::on_permission_query`].
    fn on_permission(
        &mut self,
        _player: &crate::PermissionSubject,
        _node: &str,
        _user: u64,
    ) -> Result<bool, Status> {
        Ok(false)
    }
    /// 同 [`Self::on_permission`]，能答 `None` 表示没有意见，按登记的缺省等级算，没登记过的节点就是
    /// 不允许。写了它就不用再写上面那个。返回错误、实例都忙的时候也按缺省等级算，要拒绝就答
    /// `Some(false)`。
    ///
    /// As [`Self::on_permission`], but `None` abstains and leaves it to the registered default level,
    /// which denies nodes nobody registered. Implement this one instead of the above, not both. An
    /// error or a lack of free instances also falls back to the default level, so answer
    /// `Some(false)` to deny.
    ///
    /// 答案记在玩家身上，权限变了要 [`refresh_commands`](crate::api::refresh_commands)。
    /// Answers about commands are remembered per player; call
    /// [`refresh_commands`](crate::api::refresh_commands) when permissions change.
    ///
    /// ```
    /// # use bamboo_wasm::{PermissionSubject, Status};
    /// # fn staff(_: &str) -> bool { true }
    /// fn on_permission_query(who: &PermissionSubject, node: &str) -> Result<Option<bool>, Status> {
    ///     Ok(match node {
    ///         "minecraft.command.gamemode" => Some(staff(&who.name)),
    ///         _ => None, // 别的照旧 / leave everything else alone
    ///     })
    /// }
    /// ```
    fn on_permission_query(
        &mut self,
        player: &crate::PermissionSubject,
        node: &str,
        user: u64,
    ) -> Result<Option<bool>, Status> {
        self.on_permission(player, node, user).map(Some)
    }

    /// 读配置并登记监听器和命令。`config` 是 `plugins/wasm_host/plugins/<id>.toml` 的原文，
    /// 没有这个文件时为空。每个实例都会跑一次，登记的内容必须每次相同。这里只能登记和写日志。
    ///
    /// Read the configuration and register listeners and commands. `config` is the text of
    /// `plugins/wasm_host/plugins/<id>.toml`, empty when absent. It runs once per instance
    /// and must register the same things every time. Only registration and logging work here.
    fn load(config: &str, registrar: &Registrar) -> Result<Self, Status>;
    /// 世界打开后，在一个实例上跑一次。 / Runs once, on one instance, after the world opens.
    fn enable(&mut self) -> Result<(), Status> {
        Ok(())
    }
    /// 关服前，在一个实例上跑一次。 / Runs once, on one instance, before shutdown.
    fn disable(&mut self) -> Result<(), Status> {
        Ok(())
    }
    /// 监听的事件。返回错误只算这一次没做成：改过的数值和列表不提交，已经设好的取消照算。
    /// A subscribed event. An error fails this call only: edited amounts and lists are not
    /// committed, a veto already set stands.
    fn on_event(&mut self, _event: &mut Event, _user: u64) -> Result<(), Status> {
        Ok(())
    }
    /// [`Registrar::command`] 登记的命令。`sender` 为零表示控制台。
    /// A command from [`Registrar::command`]; a zero `sender` is the console.
    fn on_command(&mut self, _sender: u64, _arguments: &str, _user: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 命令树里带 `execute` 的节点。 / A command tree node with `execute`.
    fn on_parsed_command(
        &mut self,
        _sender: u64,
        _arguments: Arguments<'_>,
        _user: u64,
    ) -> Result<(), Status> {
        Ok(())
    }
    /// 命令树里带 `suggest` 的节点。 / A command tree node with `suggest`.
    fn on_suggestion(
        &mut self,
        _request: &SuggestionRequest,
        _out: &mut Suggestions,
        _user: u64,
    ) -> Result<(), Status> {
        Ok(())
    }
    /// 到期的任务。跟随玩家的任务带玩家句柄，[`run_command`](crate::api::run_command) 做完来的那次带
    /// 结果值，其余为零。
    /// A due task; player tasks carry the player handle, the one after
    /// [`run_command`](crate::api::run_command) its result, others zero.
    fn on_task(&mut self, _player: u64, _user: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 目标已经消失、不会再执行的任务。 / A task whose target is gone and will not run.
    fn on_retired(&mut self, _user: u64) -> Result<(), Status> {
        Ok(())
    }
    /// [`read_chunk`](crate::api::read_chunk) 要的那一块，没有就是 `None`。在后台线程上，碰不到世界，要改
    /// 方块就排 [`run_at`](crate::api::run_at)。预算 20 ms。
    ///
    /// The chunk [`read_chunk`](crate::api::read_chunk) asked for, `None` when there is none. Runs on
    /// a background thread without a world; schedule [`run_at`](crate::api::run_at) to change blocks.
    /// The budget is 20 ms.
    fn on_chunk(&mut self, _chunk: Option<crate::ChunkCopy>, _user: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 两座岛合并，把一个槽两边的值并成一个；`kept` 是接收岛的，缺省留它。要先
    /// [`Registrar::on_islands_merged`]。同样的两个值要得出同样的结果，宿主可能多问一次。
    ///
    /// Two islands merge: combine both values of a slot. `kept` is the receiving island's and the
    /// default. Register with [`Registrar::on_islands_merged`]. Equal inputs must give equal
    /// answers; the host may ask twice.
    fn on_islands_merged(
        &mut self,
        _slot: u64,
        kept: &str,
        _dropped: &str,
        _user: u64,
    ) -> Result<String, Status> {
        Ok(kept.to_owned())
    }
    /// 别的插件用 `call_service` 直接调过来，返回回信。参数是调用方的插件 ID、请求和
    /// [`provide_call`](crate::api::provide_call) 时给的数。
    ///
    /// Another plugin called directly with `call_service`; return the answer. The arguments are the
    /// caller's plugin ID, the request and the number given to
    /// [`provide_call`](crate::api::provide_call).
    fn on_service_call(
        &mut self,
        _caller: &str,
        _request: &str,
        _user: u64,
    ) -> Result<String, Status> {
        Err(Status::UNAVAILABLE)
    }
}

thread_local! {
    static STATE: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
}

fn code(result: Result<(), Status>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(Status(0)) => Status::INVALID.0,
        Err(Status(status)) => status,
    }
}

fn with<P: Plugin, R>(call: impl FnOnce(&mut P) -> Result<R, Status>) -> Result<R, Status> {
    STATE.with(|state| {
        // 宿主不会重入同一个实例；借不到说明契约被破坏。
        // The host never re-enters one instance; a failed borrow is a contract breach.
        let mut state = state.try_borrow_mut().map_err(|_| Status::INVALID)?;
        let plugin = state
            .as_mut()
            .and_then(|plugin| plugin.downcast_mut::<P>())
            .ok_or(Status::NO_CONTEXT)?;
        call(plugin)
    })
}

/// 把 [`Plugin`] 接到生成的导出上。 / Connects a [`Plugin`] to the generated exports.
#[doc(hidden)]
pub struct Adapter<P>(PhantomData<P>);

impl<P: Plugin> Adapter<P> {
    pub fn save_state() -> Vec<u8> {
        let mut state = Vec::new();
        let _ = with::<P, _>(|p| {
            state = p.save_dev_state();
            Ok(())
        });
        state
    }
    pub fn restore_state(data: &[u8]) -> i32 {
        code(with::<P, _>(|p| {
            p.restore_dev_state(data);
            Ok(())
        }))
    }
    pub fn permission(subject: &crate::PermissionSubject, node: &str, user: u64) -> i32 {
        let answer = with::<P, _>(|plugin| plugin.on_permission_query(subject, node, user));
        match answer {
            Ok(answer) => answer.map_or(i32::from(crate::abi::PERMISSION_DEFAULT), i32::from),
            Err(status) => -code(Err(status)).saturating_abs(),
        }
    }
    pub fn merged(slot: u64, kept: &str, dropped: &str, user: u64) -> Result<String, i32> {
        with::<P, _>(|p| p.on_islands_merged(slot, kept, dropped, user))
            .map_err(|status| code(Err(status)))
    }
    pub fn service(caller: &str, request: &str, user: u64) -> Result<String, i32> {
        with::<P, _>(|p| p.on_service_call(caller, request, user))
            .map_err(|status| code(Err(status)))
    }

    #[doc(hidden)]
    pub fn manifest() -> String {
        P::MANIFEST.render()
    }
    #[doc(hidden)]
    pub fn load(config: &str) -> i32 {
        // panic 的内容按错误写进日志，随后的 abort 让宿主换掉这个实例。
        // Log panics as errors; the abort that follows makes the host replace this instance.
        std::panic::set_hook(Box::new(|info| {
            let _ = bindings::log(crate::log::ERROR, &format!("{info}"));
        }));
        code(P::load(config, &Registrar(())).map(|plugin| {
            STATE.with(|state| *state.borrow_mut() = Some(Box::new(plugin)));
        }))
    }
    #[doc(hidden)]
    pub fn enable() -> i32 {
        code(with::<P, _>(P::enable))
    }
    #[doc(hidden)]
    pub fn disable() -> i32 {
        code(with::<P, _>(P::disable))
    }
    #[doc(hidden)]
    pub fn command(sender: u64, arguments: &str, user: u64) -> i32 {
        code(with::<P, _>(|p| p.on_command(sender, arguments, user)))
    }
    #[doc(hidden)]
    pub fn parsed_command(sender: u64, arguments: &[bindings::CommandArgument], user: u64) -> i32 {
        code(with::<P, _>(|p| {
            p.on_parsed_command(sender, Arguments::new(arguments), user)
        }))
    }
    #[doc(hidden)]
    pub fn suggestion(request: &SuggestionRequest, user: u64) -> i32 {
        code(with::<P, _>(|p| {
            p.on_suggestion(request, &mut Suggestions::new(), user)
        }))
    }
    #[doc(hidden)]
    pub fn task(player: u64, user: u64) -> i32 {
        code(with::<P, _>(|p| p.on_task(player, user)))
    }
    #[doc(hidden)]
    pub fn chunk(chunk: Option<bindings::ChunkCopy>, user: u64) -> i32 {
        let chunk = chunk.map(crate::ChunkCopy::new);
        code(with::<P, _>(|p| p.on_chunk(chunk, user)))
    }
    #[doc(hidden)]
    pub fn retired(user: u64) -> i32 {
        code(with::<P, _>(|p| p.on_retired(user)))
    }
    #[doc(hidden)]
    pub fn event(mut event: Event, user: u64) -> i32 {
        match with::<P, _>(|p| p.on_event(&mut event, user)) {
            Ok(()) => i32::from(event.flags()),
            // 出错之前设好的取消照算，和原生插件一样。 / A veto before the error stands, as for native plugins.
            Err(Status(status)) => {
                let status = if (1..0x100).contains(&status) {
                    status
                } else {
                    Status::INVALID.0
                };
                -(status | i32::from(event.cancelled()) << 8)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_renders_escaped_toml() {
        let text = Manifest::new("demo", "1.0.0")
            .name("A \"quoted\" name")
            .single()
            .render();
        assert!(text.contains("id = \"demo\"\n"));
        assert!(text.contains("abi = \"1.4\"\n"));
        assert!(text.contains("instances = \"single\"\n"));
        let undecided = Manifest::new("demo", "1.0.0");
        assert!(!undecided.decided() && undecided.pooled().decided());
        assert!(undecided.pooled().render().contains("\"pooled\""));
        assert!(text.contains("name = \"A \\\"quoted\\\" name\"\n"));
    }

    #[test]
    fn statuses_never_read_as_success() {
        assert_eq!(code(Ok(())), 0);
        assert_eq!(code(Err(Status::OK)), Status::INVALID.0);
        assert_eq!(code(Err(Status::REFUSED)), 8);
    }
}
