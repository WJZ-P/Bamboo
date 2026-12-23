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
    single: bool,
}

impl Manifest {
    /// `id` 只用小写字母、数字和下划线，并且等于 `.wasm` 的文件名。
    /// `id` uses lowercase letters, digits and underscores and equals the `.wasm` file name.
    pub const fn new(id: &'static str, version: &'static str) -> Self {
        Self {
            id,
            version,
            name: "",
            description: "",
            single: false,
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
    /// 只用一个实例：回调共享同一份内存，同一时间只有一个回调在跑，其余的等待或被跳过。
    /// Use one instance: callbacks share one memory and run one at a time while the
    /// others wait or are skipped.
    pub const fn single(mut self) -> Self {
        self.single = true;
        self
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
            "id = {}\nversion = {}\nabi = \"1.3\"\ninstances = \"{}\"\nname = {}\ndescription = {}\n",
            quoted(self.id),
            quoted(self.version),
            if self.single { "single" } else { "pooled" },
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
    /// Answer permission queries via Plugin::on_permission.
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

    /// A permission provider must answer from local state. No world access is available.
    fn on_permission(
        &mut self,
        _player: &bindings::PermissionSubject,
        _node: &str,
        _user: u64,
    ) -> Result<bool, Status> {
        Ok(false)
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
    /// 到期的任务。跟随玩家的任务带玩家句柄，其余为零。
    /// A due task; player tasks carry the player handle, others zero.
    fn on_task(&mut self, _player: u64, _user: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 目标已经消失、不会再执行的任务。 / A task whose target is gone and will not run.
    fn on_retired(&mut self, _user: u64) -> Result<(), Status> {
        Ok(())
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

fn with<P: Plugin>(call: impl FnOnce(&mut P) -> Result<(), Status>) -> Result<(), Status> {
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
        let _ = with::<P>(|p| {
            state = p.save_dev_state();
            Ok(())
        });
        state
    }
    pub fn restore_state(data: &[u8]) -> i32 {
        code(with::<P>(|p| {
            p.restore_dev_state(data);
            Ok(())
        }))
    }
    pub fn permission(subject: &bindings::PermissionSubject, node: &str, user: u64) -> i32 {
        let mut answer = false;
        let result = with::<P>(|plugin| {
            answer = plugin.on_permission(subject, node, user)?;
            Ok(())
        });
        if result.is_ok() {
            i32::from(answer)
        } else {
            -code(result).saturating_abs()
        }
    }

    #[doc(hidden)]
    pub fn manifest() -> String {
        P::MANIFEST.render()
    }
    #[doc(hidden)]
    pub fn load(config: &str) -> i32 {
        // 没有标准输出，panic 的内容经宿主日志报告，随后的 abort 让宿主停用这个插件。
        // There is no stdout: report panics through the host log; the abort that follows
        // disables this plugin.
        std::panic::set_hook(Box::new(|info| {
            let _ = bindings::log(crate::log::ERROR, &format!("{info}"));
        }));
        code(P::load(config, &Registrar(())).map(|plugin| {
            STATE.with(|state| *state.borrow_mut() = Some(Box::new(plugin)));
        }))
    }
    #[doc(hidden)]
    pub fn enable() -> i32 {
        code(with::<P>(P::enable))
    }
    #[doc(hidden)]
    pub fn disable() -> i32 {
        code(with::<P>(P::disable))
    }
    #[doc(hidden)]
    pub fn command(sender: u64, arguments: &str, user: u64) -> i32 {
        code(with::<P>(|p| p.on_command(sender, arguments, user)))
    }
    #[doc(hidden)]
    pub fn parsed_command(sender: u64, arguments: &[bindings::CommandArgument], user: u64) -> i32 {
        code(with::<P>(|p| {
            p.on_parsed_command(sender, Arguments::new(arguments), user)
        }))
    }
    #[doc(hidden)]
    pub fn suggestion(request: &SuggestionRequest, user: u64) -> i32 {
        code(with::<P>(|p| {
            p.on_suggestion(request, &mut Suggestions::new(), user)
        }))
    }
    #[doc(hidden)]
    pub fn task(player: u64, user: u64) -> i32 {
        code(with::<P>(|p| p.on_task(player, user)))
    }
    #[doc(hidden)]
    pub fn retired(user: u64) -> i32 {
        code(with::<P>(|p| p.on_retired(user)))
    }
    #[doc(hidden)]
    pub fn event(mut event: Event, user: u64) -> i32 {
        match with::<P>(|p| p.on_event(&mut event, user)) {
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
        assert!(text.contains("abi = \"1.3\"\n"));
        assert!(text.contains("instances = \"single\"\n"));
        assert!(text.contains("name = \"A \\\"quoted\\\" name\"\n"));
    }

    #[test]
    fn statuses_never_read_as_success() {
        assert_eq!(code(Ok(())), 0);
        assert_eq!(code(Err(Status::OK)), Status::INVALID.0);
        assert_eq!(code(Err(Status::REFUSED)), 8);
    }
}
