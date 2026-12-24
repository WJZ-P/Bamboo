//! 1.4 的命令、权限、公告、登录、聊天、隐身、名牌，和从别的线程回来。
//! 1.4 commands, permissions, announcements, login, chat, hiding, name tags and returning from
//! other threads.
use super::{
    COMMAND, Lease, NAMES, Scheduled,
    anywhere::anywhere,
    args::{self, Receipt, Result, act, check, counted, one, sized},
    fault::{early, no_context, traced},
    frame, remote,
};
use crate::abi::{self, Handle, Status};
use mc_bamboo_protocol::text::Component;

const NAME_TAG_1_4: usize = std::mem::offset_of!(abi::NameTag, reserved2) + 1;
/// 一条命令最长这么多字节，和聊天栏发上来的一样。 / Command length, as sent by a client.
const LINE: usize = 32_767;
/// 告示牌的行数。 / Lines on a sign.
const SIGN: u32 = 4;

/// 一层名牌，组件已经解析。空的一项就是不管。 / A parsed name tag layer; `None` leaves a part alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameTagLayer {
    /// 前缀。 / Prefix.
    pub prefix: Option<Component>,
    /// 后缀。 / Suffix.
    pub suffix: Option<Component>,
    /// 颜色 0–15。 / Color 0-15.
    pub color: Option<u8>,
    /// 名牌可见性，`NAME_TAG_*`。 / Visibility rule.
    pub visibility: Option<u8>,
    /// 碰撞规则，`NAME_TAG_*`。 / Collision rule.
    pub collision: Option<u8>,
    /// 看得见隐身队友。 / Sees invisible teammates.
    pub see_invisible: Option<bool>,
}

defaults! {
    /// 契约八，和一、五、十里归主控管的那几个。 / Section 8 and the master-owned part of 1, 5 and 10.
    pub trait ServerContext(&mut self) {
        /// `HIDE_*`，0 是现身。任何回调，主控应用。 / `HIDE_*`, zero to show. Any callback; the master applies it.
        fn set_hidden(plugin: usize, player: Handle, what: u32) -> ();
        /// 同上。 / Same.
        fn set_sees_hidden(plugin: usize, viewer: Handle, sees: bool) -> ();
        /// `None` 撤掉自己这一层。 / `None` removes this plugin's layer.
        fn set_name_tag(plugin: usize, player: Handle, tag: Option<NameTagLayer>) -> ();
        /// 列表里的次序，大的在前，原样写进 `UPDATE_LIST_ORDER`。
        /// Order in the tab list, higher first; sent as is in `UPDATE_LIST_ORDER`.
        fn set_tab_order(plugin: usize, player: Handle, order: i32) -> ();
        /// 发送者总收得到。由 [`Self::finish_server_edits`] 采纳。
        /// The sender always receives it. Settled by [`Self::finish_server_edits`].
        fn chat_recipients(players: &[Handle]) -> ();
        /// 只换显示的正文。采纳办法同上。 / Replaces the shown body only; settled the same way.
        fn chat_content(text: Component) -> ();
        /// 212。采纳办法同上。 / 212; settled the same way.
        fn set_event_text(text: Component) -> ();
        /// 11，恰好四行。采纳办法同上。 / 11, exactly four lines; settled the same way.
        fn set_event_sign_lines(lines: [Component; 4]) -> ();
        /// `PreLogin` 和 213，在没有世界的回调帧里。 / `PreLogin` and 213, in a frame without a world.
        fn deny_login_json(reason: Component) -> ();
        /// 只在命令回调里。 / In command callbacks only.
        fn reply(text: Component) -> ();
        /// 只在命令回调里。 / In command callbacks only.
        fn sender_info() -> abi::SenderInfo;
        /// 做完用 `HookTable::task(done, 结果值, false, …)` 回答。
        /// Answer with `HookTable::task(done, result, false, ..)` once it ran.
        fn run_command(plugin: usize, as_player: Handle, level: u8, line: &str, done: Option<Scheduled>) -> ();
        /// `None` 是所有人。 / `None` means everyone.
        fn refresh_commands(player: Option<Handle>) -> ();
    } then {
        /// 一个监听器返回了：`accept` 时采纳它刚才的修改，否则丢掉。只对本文件 `edits` 列的事件调。
        /// One listener returned: keep its edits when `accept`, else drop them. Called only for
        /// the events `edits` lists in this file.
        fn finish_server_edits(&mut self, _kind: u16, _accept: bool) {}
    }
}

defaults! {
    /// 任何线程都能问的权限节点。 / Permission nodes, readable on any thread.
    pub trait ServerAnywhere(&self): Send + Sync {
        /// 节点和缺省等级，越界 `NOT_FOUND`。 / A node and its default level; `NOT_FOUND` past the end.
        fn permission_node_at(index: u32) -> (String, u8);
    }
}

/// 有本组可改内容的事件。编译期就定下来，别的事件分发时一条指令都不多。
/// Events with edits of this group. Settled at compile time, so others pay nothing.
pub(super) const fn edits(kind: u16) -> bool {
    matches!(kind, abi::SIGN_EDIT | abi::PLAYER_CHAT | abi::ANNOUNCEMENT)
}

pub(crate) extern "C" fn set_hidden(player: Handle, what: u32) -> Status {
    act(|ctx, plugin| {
        let known = abi::HIDE_BODY | abi::HIDE_LISTED | abi::HIDE_PHYSICAL | abi::HIDE_ANNOUNCED;
        ctx.set_hidden(plugin, player, args::bits(what, known)?)
    })
}
pub(crate) extern "C" fn set_sees_hidden(viewer: Handle, sees: u8) -> Status {
    act(|ctx, plugin| ctx.set_sees_hidden(plugin, viewer, args::switch(sees)?))
}

/// 把 C 的一层名牌查过、解析好。 / Check and parse a C name tag layer.
unsafe fn name_tag(tag: *const abi::NameTag) -> Result<Option<NameTagLayer>> {
    if tag.is_null() {
        return Ok(None);
    }
    let tag = unsafe { args::sized_input(tag, NAME_TAG_1_4) }?;
    let rule = |value: u8, last: u8| match value {
        abi::NAME_TAG_KEEP => Ok(None),
        value => check(
            value <= last,
            Some(value),
            "a name tag rule is neither a NAME_TAG_* nor 0 or 1",
        ),
    };
    Ok(Some(NameTagLayer {
        prefix: unsafe { args::optional_component(tag.prefix) }?,
        suffix: unsafe { args::optional_component(tag.suffix) }?,
        color: match tag.color {
            -1 => None,
            color => check(
                (0..16).contains(&color),
                Some(color as u8),
                "the color is not between 0 and 15, nor -1 for none",
            )?,
        },
        visibility: rule(tag.visibility, abi::NAME_TAG_OWN_TEAM)?,
        collision: rule(tag.collision, abi::NAME_TAG_OWN_TEAM)?,
        see_invisible: rule(tag.see_invisible, 1)?.map(|sees| sees == 1),
    }))
}

pub(crate) unsafe extern "C" fn set_name_tag(player: Handle, tag: *const abi::NameTag) -> Status {
    act(|ctx, plugin| ctx.set_name_tag(plugin, player, unsafe { name_tag(tag) }?))
}
pub(crate) extern "C" fn set_tab_order(player: Handle, order: i32) -> Status {
    act(|ctx, plugin| ctx.set_tab_order(plugin, player, order))
}

pub(crate) unsafe extern "C" fn chat_recipients(players: *const Handle, count: u32) -> Status {
    act(|ctx, _| ctx.chat_recipients(unsafe { args::list(players, count, args::ROWS) }?))
}
pub(crate) unsafe extern "C" fn chat_content(json: abi::Str) -> Status {
    act(|ctx, _| ctx.chat_content(unsafe { args::component(json) }?))
}
pub(crate) unsafe extern "C" fn set_event_text(json: abi::Str) -> Status {
    act(|ctx, _| ctx.set_event_text(unsafe { args::component(json) }?))
}
pub(crate) unsafe extern "C" fn set_event_sign_lines(lines: *const abi::Str, count: u32) -> Status {
    act(|ctx, _| {
        check(count == SIGN, (), "a sign has exactly four lines")?;
        let lines = unsafe { args::components(args::list(lines, count, SIGN)?) }?;
        let lines = lines.try_into().map_err(|_| Status::INVALID)?;
        ctx.set_event_sign_lines(lines)
    })
}
pub(crate) unsafe extern "C" fn deny_login_json(json: abi::Str) -> Status {
    // 登录检查的帧没有世界，`borrow` 不认。补全和后台任务也没有世界，它们不是登录。
    // Login checks run without a world, which `borrow` refuses. Suggestions and background tasks
    // have none either and are no logins.
    traced!(args::status(frame(|f| {
        let f = f.ok_or(Status::NO_CONTEXT)?;
        let login = [abi::PRE_LOGIN, abi::LOGIN_VERDICT];
        if !login.iter().any(|&k| f.callback == NAMES[usize::from(k)]) {
            return Err(crate::fail!(
                NO_CONTEXT,
                "only a login that is still being decided can be denied"
            ));
        }
        if f.lease.is_some_and(Lease::revoked) {
            return Err(no_context(f));
        }
        let reason = unsafe { args::component(json) }?;
        f.context
            .try_borrow_mut()
            .map_err(|_| no_context(f))?
            .deny_login_json(reason)
    })))
}

pub(crate) unsafe extern "C" fn reply(text: abi::Str) -> Status {
    traced!(args::status(args::inside(COMMAND, |ctx, _| {
        ctx.reply(unsafe { args::component(text) }?)
    })))
}
pub(crate) unsafe extern "C" fn sender_info(out: *mut abi::SenderInfo, size: u32) -> Status {
    unsafe {
        sized(out, size, || {
            args::inside(COMMAND, |ctx, _| ctx.sender_info())
        })
    }
}
pub(crate) unsafe extern "C" fn run_command(
    as_player: Handle,
    level: u8,
    line: abi::Str,
    user: u64,
    done: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        let line = unsafe { args::text(line, LINE) }?;
        check(
            level <= 4 && !line.trim().is_empty(),
            (),
            "the command is empty, or the level is over 4",
        )?;
        let Some(done) = done else {
            return ctx.run_command(plugin, as_player, level, line, None);
        };
        counted(|| {
            let done = Receipt::answer(plugin, user, done);
            ctx.run_command(plugin, as_player, level, line, Some(done))
        })
    })
}
pub(crate) unsafe extern "C" fn permission_node_at(
    index: u32,
    name: *mut abi::TextBuffer,
    level: *mut u8,
) -> Status {
    if level.is_null() {
        return early!(INVALID, "the level pointer is null");
    }
    let mut default = 0;
    let status = unsafe {
        args::blob(name, || {
            let (name, level) = anywhere(|hooks, _| hooks.server().permission_node_at(index))?;
            default = level;
            Ok(name)
        })
    };
    if status == Status::OK {
        unsafe { level.write(default) };
    }
    status
}
pub(crate) extern "C" fn refresh_commands(player: Handle) -> Status {
    act(|ctx, _| ctx.refresh_commands((player != 0).then_some(player)))
}
pub(crate) unsafe extern "C" fn override_command(root: abi::Str) -> Status {
    traced!(args::status(args::loading(|frame| {
        let root = unsafe { args::name(root) }?;
        // 要先登记这条命令，才说得上短名归谁。 / The command must be registered before it can take over.
        let own = frame.commands.iter().any(|command| command.name == root)
            || frame.trees.iter().any(|tree| tree.nodes[0].name == root);
        check(
            own,
            (),
            "register the command before taking over its short name",
        )?;
        if frame.taken.iter().any(|known| known == root) {
            return Err(crate::fail!(
                REFUSED,
                "another plugin already took over /{root}"
            ));
        }
        if !frame.overrides.iter().any(|known| known == root) {
            frame.overrides.push(root.to_owned());
        }
        Ok(())
    })))
}

pub(crate) unsafe extern "C" fn remote(out: *mut Handle) -> Status {
    unsafe {
        one(out, || {
            anywhere(|hooks, plugin| Ok(remote::issue(hooks, plugin)))
        })
    }
}
pub(crate) extern "C" fn remote_schedule(
    remote: Handle,
    plan: abi::TaskPlan,
    task: abi::Task,
) -> Status {
    traced!(args::status(remote::schedule(remote, plan, task)))
}
pub(crate) unsafe extern "C" fn remote_log(remote: Handle, level: u8, text: abi::Str) -> Status {
    traced!(args::status(
        check(level <= abi::LOG_TRACE, (), "there is no such level")
            .and_then(|()| {
                unsafe { text.as_str() }
                    .ok_or_else(|| crate::fail!(INVALID, "the text is not valid UTF-8"))
            })
            .and_then(|text| remote::log(remote, level, text))
    ))
}
pub(crate) unsafe extern "C" fn last_error(out: *mut abi::TextBuffer) -> Status {
    // 只看不取：回调返回错误时，日志还要写它。 / Peek only: the log wants it when the callback fails.
    let said = frame(|f| {
        let f = f?;
        let fault = f.fault.take();
        let said = fault.as_ref().map(ToString::to_string);
        f.fault.set(fault);
        said
    });
    unsafe { args::blob(out, || said.as_deref().ok_or(Status::NOT_FOUND)) }
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            TASK,
            probe::{done, inside, judge, str},
        },
        *,
    };
    use std::ptr::{null, null_mut};

    #[test]
    fn arguments_are_checked_before_the_game_sees_them() {
        let tag = abi::NameTag {
            size: size_of::<abi::NameTag>() as u32,
            color: -1,
            visibility: abi::NAME_TAG_KEEP,
            collision: abi::NAME_TAG_NEVER,
            see_invisible: 1,
            ..Default::default()
        };
        let old = abi::NameTag { size: 4, ..tag };
        let colored = abi::NameTag { color: 16, ..tag };
        let hidden = abi::NameTag {
            visibility: 4,
            ..tag
        };
        let seeing = abi::NameTag {
            see_invisible: 2,
            ..tag
        };
        let lines = [str("\"a\""); 4];
        let bad = [str("a"); 4];
        let player = 1u64;
        let text = str("\"a\"");
        let mut level = 0u8;
        let level: *mut u8 = &mut level;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        judge!(Some(TASK), passes {
            set_hidden(1, 15);
            set_hidden(1, 0);
            set_sees_hidden(1, 1);
            set_name_tag(1, &tag);
            set_name_tag(1, null());
            set_tab_order(1, -5);
            chat_recipients(&player, 1);
            chat_recipients(null(), 0);
            chat_content(text);
            set_event_text(text);
            set_event_sign_lines(lines.as_ptr(), 4);
            run_command(0, 4, str("say hi"), 0, Some(done));
            run_command(1, 0, str("say hi"), 0, None);
            permission_node_at(0, buffer, level);
            refresh_commands(0);
        } fails {
            set_hidden(1, 16);
            set_sees_hidden(1, 2);
            set_name_tag(1, &old);
            set_name_tag(1, &colored);
            set_name_tag(1, &hidden);
            set_name_tag(1, &seeing);
            chat_recipients(null(), 1);
            chat_content(str("a"));
            set_event_text(str(""));
            set_event_sign_lines(lines.as_ptr(), 3);
            set_event_sign_lines(bad.as_ptr(), 4);
            run_command(0, 5, str("say hi"), 0, None);
            run_command(0, 0, str("  "), 0, None);
            run_command(0, 0, str(&"x".repeat(LINE + 1)), 0, None);
            permission_node_at(0, buffer, null_mut());
            permission_node_at(0, null_mut(), level);
            remote(null_mut());
            remote_log(1, 9, text);
        });
        let mut who = abi::SenderInfo::default();
        let who: *mut abi::SenderInfo = &mut who;
        judge!(Some(COMMAND), passes {
            reply(text);
            sender_info(who, 64);
        } fails {
            reply(str("a"));
            sender_info(who, 0);
        });
        inside(TASK, &mut (), || unsafe {
            assert_eq!(reply(text), Status::NO_CONTEXT);
            assert_eq!(sender_info(who, 64), Status::NO_CONTEXT);
            assert_eq!(deny_login_json(text), Status::NO_CONTEXT);
        });
    }

    #[test]
    fn a_login_is_denied_where_there_is_no_world() {
        for kind in [abi::PRE_LOGIN, abi::LOGIN_VERDICT] {
            judge!(Some(kind.into()), passes {
                deny_login_json(str("\"no\""));
            } fails {
                deny_login_json(str("no"));
            });
        }
    }

    #[test]
    fn work_outside_the_world_that_is_no_login_cannot_deny_one() {
        let deny = || {
            let status = unsafe { deny_login_json(str("\"no\"")) };
            assert_eq!(status, Status::NO_CONTEXT);
        };
        inside(super::super::ASYNC, &mut (), deny);
        super::super::probe::table().suggesting(0, || {
            deny();
            Status::OK
        });
    }

    #[test]
    fn only_registered_commands_may_take_over_a_name() {
        unsafe extern "C" fn run(_: Handle, _: abi::Str, _: u64) -> Status {
            Status::OK
        }
        super::super::probe::loading(|| unsafe {
            assert_eq!(override_command(str("home")), Status::INVALID);
            let registered = crate::command(str("home"), 0, Some(run), 0);
            assert_eq!(registered, Status::OK);
            assert_eq!(override_command(str("home")), Status::OK);
            assert_eq!(override_command(str("home")), Status::OK);
        });
        assert_eq!(unsafe { override_command(str("home")) }, Status::NO_CONTEXT);
    }

    #[test]
    fn the_first_plugin_keeps_a_name_it_took_over() {
        unsafe extern "C" fn load(h: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
            unsafe extern "C" fn run(_: Handle, _: abi::Str, _: u64) -> Status {
                Status::OK
            }
            let host = unsafe { &*h };
            unsafe {
                host.command.unwrap()(str("tpa"), 0, Some(run), 0);
                let status = host.override_command.unwrap()(str("tpa"));
                LAST.store(status.0, std::sync::atomic::Ordering::SeqCst);
            }
            Status::OK
        }
        extern "C" fn nothing() -> Status {
            Status::OK
        }
        static LAST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(99);
        let last = || Status(LAST.load(std::sync::atomic::Ordering::SeqCst));
        let descriptor = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load),
            on_enable: Some(nothing),
            on_disable: Some(nothing),
        };
        let mut loader = crate::Loader::default();
        for (id, expected) in [("first", Status::OK), ("second", Status::REFUSED)] {
            unsafe { loader.register(id, std::path::Path::new("."), &descriptor) }.unwrap();
            assert_eq!(last(), expected, "{id}");
        }
        let hooks = loader.freeze().unwrap();
        assert_eq!(hooks.overrides("tpa"), Some(0));
        assert_eq!(hooks.overrides("home"), None);
        assert_eq!(hooks.overridden().collect::<Vec<_>>(), [("tpa", 0)]);
    }

    #[test]
    fn a_remote_works_from_any_thread_until_its_plugin_stops() {
        let global = abi::TaskPlan {
            kind: abi::TASK_GLOBAL,
            ..Default::default()
        };
        let task = |user| abi::Task {
            call: Some(done),
            user,
            ..Default::default()
        };
        let take = |hooks: &crate::HookTable| {
            let mut handle = 0;
            hooks.callback(0, TASK, &mut (), None, || unsafe { remote(&mut handle) });
            handle
        };
        let hooks = super::super::probe::table();
        hooks.enable();
        let handle = take(&hooks);
        assert_ne!(handle, 0);
        assert_eq!(take(&hooks), handle, "one plugin has one handle");
        let elsewhere = |work: &(dyn Fn() -> Status + Sync)| {
            std::thread::scope(|scope| scope.spawn(work).join().unwrap())
        };
        assert_eq!(
            elsewhere(&|| remote_schedule(handle, global, task(1))),
            Status::OK
        );
        assert_eq!(
            elsewhere(&|| unsafe { remote_log(handle, abi::LOG_DEBUG, str("a")) }),
            Status::OK
        );
        // 到了世界里才归还名额。 / A slot is returned once the world had the task.
        let waiting = || {
            hooks.plugins()[0]
                .pending
                .load(std::sync::atomic::Ordering::SeqCst)
        };
        assert_eq!(waiting(), 1);
        let mut arrived = Vec::new();
        hooks.drain_async_tasks(|task| arrived.push(task));
        assert_eq!((arrived.len(), waiting()), (1, 1));
        hooks.task(arrived[0], 0, false, &mut (), None);
        assert_eq!(waiting(), 0);
        // 一个插件最多排这么多，满了只拒绝它自己的。
        // One plugin queues this much; beyond it only its own calls are refused.
        for _ in 0..super::super::PENDING_TASKS {
            assert_eq!(remote_schedule(handle, global, task(0)), Status::OK);
        }
        assert_eq!(remote_schedule(handle, global, task(0)), Status::REFUSED);
        hooks.drain_async_tasks(|task| hooks.task(task, 0, true, &mut (), None));
        assert_eq!(waiting(), 0);

        let other = super::super::probe::table();
        other.enable();
        let second = take(&other);
        assert_ne!(second, handle);
        // 关服以后、整张表没了以后，旧句柄都只是失效。
        // After shutdown and after the whole table is gone, old handles are merely dead.
        hooks.disable();
        assert_eq!(remote_schedule(handle, global, task(0)), Status::NO_CONTEXT);
        assert_eq!(
            unsafe { remote_log(handle, abi::LOG_INFO, str("a")) },
            Status::NO_CONTEXT
        );
        drop(hooks);
        assert_eq!(remote_schedule(handle, global, task(0)), Status::NO_CONTEXT);
        assert_eq!(remote_schedule(second, global, task(0)), Status::OK);
        other.plugins()[0].stop("test", "stopped".into());
        assert_eq!(remote_schedule(second, global, task(0)), Status::NO_CONTEXT);
        assert_eq!(
            remote_schedule(u64::MAX, global, task(0)),
            Status::NO_CONTEXT
        );
    }

    #[test]
    fn threads_without_a_callback_get_an_answer() {
        // 别的测试手里的是从 1 数起的真句柄。 / Other tests hold real handles, counted from 1.
        const NOBODY: Handle = Handle::MAX;
        let plan = abi::TaskPlan {
            kind: abi::TASK_GLOBAL,
            ..Default::default()
        };
        let task = abi::Task {
            call: Some(done),
            ..Default::default()
        };
        assert_eq!(remote_schedule(NOBODY, plan, task), Status::NO_CONTEXT);
        assert_eq!(
            remote_schedule(NOBODY, plan, abi::Task::default()),
            Status::INVALID
        );
        let odd = abi::TaskPlan { kind: 9, ..plan };
        assert_eq!(remote_schedule(NOBODY, odd, task), Status::INVALID);
        let mut buffer = abi::TextBuffer::default();
        unsafe {
            assert_eq!(
                remote_log(NOBODY, abi::LOG_INFO, str("a")),
                Status::NO_CONTEXT
            );
            assert_eq!(last_error(&mut buffer), Status::NOT_FOUND);
            assert_eq!(last_error(null_mut()), Status::INVALID);
        }
    }

    #[test]
    fn a_name_tag_layer_keeps_what_it_does_not_mention() {
        let parse = |tag: abi::NameTag| unsafe { name_tag(&tag) }.unwrap().unwrap();
        let tag = abi::NameTag {
            size: size_of::<abi::NameTag>() as u32,
            prefix: str(r#"{"text":"[A] "}"#),
            color: -1,
            visibility: abi::NAME_TAG_KEEP,
            collision: abi::NAME_TAG_KEEP,
            see_invisible: abi::NAME_TAG_KEEP,
            ..Default::default()
        };
        let layer = parse(tag);
        assert!(layer.prefix.is_some());
        let rest = NameTagLayer {
            prefix: None,
            ..layer
        };
        assert_eq!(rest, NameTagLayer::default());
        let layer = parse(abi::NameTag {
            color: 15,
            visibility: abi::NAME_TAG_OWN_TEAM,
            see_invisible: 0,
            ..tag
        });
        assert_eq!(
            (layer.color, layer.visibility, layer.see_invisible),
            (Some(15), Some(abi::NAME_TAG_OWN_TEAM), Some(false))
        );
    }
}
