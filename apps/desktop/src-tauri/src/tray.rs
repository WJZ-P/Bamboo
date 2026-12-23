//! 关窗、托盘和退出。服务器和窗口在同一个进程里，所以关窗只是把窗口收起来，服务器接着开；真的要走时先
//! 停服存盘。
//!
//! 收起来就把网页整个关掉，省下约 100 MB 内存，再打开时重建；有没保存的设置就留着，只是藏起来。没有
//! 托盘的 Linux 桌面收起来就找不回来了，照旧问一句。
//!
//! Closing, the tray and leaving. The server lives in the window's process, so closing only puts the
//! window away and the server goes on; leaving stops and saves it first.
//!
//! Putting the window away closes the page, which frees about a hundred megabytes, and opening
//! it builds a new one. With unsaved settings it is only hidden. On a Linux desktop without a tray
//! nothing could bring the window back, so there the user is asked as before.

use std::sync::{Arc, atomic::Ordering};

use rfd::{AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use serde::Deserialize;
use tauri::{
    AppHandle, Emitter, Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};

use crate::{
    api::Context,
    backend::Backend,
    controller::State,
    host,
    text::{Text, text},
    window::{self, Desk, LABEL, lock},
};

/// 要网页出面问用户。 / The page has to ask the user.
const ASK_EVENT: &str = "bamboo://closing";

struct Tray {
    icon: TrayIcon,
    status: MenuItem<tauri::Wry>,
    open: MenuItem<tauri::Wry>,
    stop: MenuItem<tauri::Wry>,
    quit: MenuItem<tauri::Wry>,
}

/// 按了关窗以后怎么办。 / What follows a click on close.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// 存盘退出。 / Save and leave.
    Leave,
    /// 收起来，服务器接着开。 / Put the window away; the server goes on.
    PutAway,
    /// 头一次收起来，先说一声。 / The first time it is put away, say so.
    AskAway,
    /// 会停服，或者会丢掉没保存的设置，先问一句。
    /// This stops the server or loses unsaved settings, so ask.
    AskLeave,
}

fn next(busy: bool, tray: bool, told: bool, page: window::Page) -> Next {
    match (busy, tray) {
        (true, true) if told || !page.ready => Next::PutAway,
        (true, true) => Next::AskAway,
        (true, false) if page.ready => Next::AskLeave,
        (false, _) if page.ready && page.unsaved => Next::AskLeave,
        _ => Next::Leave,
    }
}

/// 用户按了关窗。 / The user closed the window.
pub fn close(app: &AppHandle) {
    let app = app.clone();
    host::spawn(async move {
        let desk = app.state::<Desk>();
        if desk.leaving.load(Ordering::Acquire) {
            return;
        }
        desk.note_place(&app);
        let busy = app.state::<Arc<Backend>>().server.state() != State::Stopped;
        let tray = app.try_state::<Tray>().is_some() && tray_is_visible();
        let page = *lock(&desk.page);
        match next(busy, tray, desk.told(), page) {
            Next::Leave => leave(&app),
            Next::PutAway => put_away(&app),
            Next::AskAway => ask(&app, "away"),
            Next::AskLeave => ask(&app, "leave"),
        }
    });
}

fn ask(app: &AppHandle, what: &str) {
    if let Err(error) = app.emit_to(LABEL, ASK_EVENT, what) {
        tracing::error!(%error, "cannot ask before closing");
    }
}

fn put_away(app: &AppHandle) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let unsaved = lock(&app.state::<Desk>().page).unsaved;
    let done = if unsaved {
        window.hide()
    } else {
        window.destroy()
    };
    if let Err(error) = done {
        tracing::error!(%error, "cannot put the window away");
    }
}

/// 停服存盘再退出，见 `main` 里的 `exit_handler`。 / Save and exit; see `exit_handler` in `main`.
fn leave(app: &AppHandle) {
    let desk = app.state::<Desk>();
    if desk.leaving.swap(true, Ordering::AcqRel) {
        return;
    }
    desk.note_place(app);
    refresh(app);
    app.exit(0);
}

/// Linux 注销、关机时发来的信号，和终端里的 Ctrl+C。窗口收起来以后服务器常常还开着，要先存盘。
/// `nohup` 打开的本来就不理会某个信号，那就照旧。
///
/// The signals a Linux session sends when it ends, and Ctrl+C in a terminal. With the window put
/// away the server is often still running then, and has to be saved. A signal that was ignored from
/// the start, as `nohup` does, stays ignored.
#[cfg(unix)]
pub fn leave_when_told(app: &AppHandle) {
    use tokio::signal::unix::{SignalKind, signal};
    for kind in [
        SignalKind::terminate(),
        SignalKind::hangup(),
        SignalKind::interrupt(),
    ] {
        if is_ignored(kind.as_raw_value()) {
            continue;
        }
        let app = app.clone();
        host::spawn(async move {
            if let Ok(mut told) = signal(kind) {
                told.recv().await;
                leave(&app);
            }
        });
    }
}

#[cfg(unix)]
fn is_ignored(signal: i32) -> bool {
    let mut now = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: without a new action this only writes the current one to `now`, which is read only
    // after it succeeded.
    unsafe {
        libc::sigaction(signal, std::ptr::null(), now.as_mut_ptr()) == 0
            && now.assume_init().sa_sigaction == libc::SIG_IGN
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloseHow {
    /// 收起来。 / Put the window away.
    Away,
    /// 停服存盘，退出整个程序。 / Stop the server, save and exit.
    Leave,
}

/// 用户在网页的对话框里选好了。 / The user has chosen in the page's dialog.
#[tauri::command]
pub fn close_window(app: AppHandle, how: CloseHow) {
    match how {
        CloseHow::Away => {
            app.state::<Desk>().set_told();
            put_away(&app);
        }
        CloseHow::Leave => leave(&app),
    }
}

/// 网页准备好了，或者有没有没保存的设置、用哪种语言变了。返回现在放大几倍。
/// The page is ready, or its unsaved settings or language changed. Returns the zoom.
#[tauri::command]
pub fn page_state(app: AppHandle, unsaved: bool, english: bool) -> f64 {
    let desk = app.state::<Desk>();
    *lock(&desk.page) = window::Page {
        ready: true,
        unsaved,
    };
    if desk.english() != english {
        desk.set_english(english);
        changed(&app);
    }
    desk.zoomed()
}

/// 放大缩小一档，0 是回到原样，返回现在几倍。 / One step in or out, 0 resets; returns the zoom.
#[tauri::command]
pub fn zoom(app: AppHandle, window: tauri::WebviewWindow, step: i32) -> Result<f64, Text> {
    let desk = app.state::<Desk>();
    desk.zoom(&window, step)
        .map_err(|error| error.to_string().into())
}

/// 在主线程上建托盘。建不了就没有，关窗时改成问一句。
/// Build the tray on the main thread. Without one, closing asks instead.
pub fn build(app: &AppHandle) {
    match can_load().then(|| try_build(app)) {
        Some(Ok(tray)) => {
            app.manage(tray);
            changed(app);
        }
        Some(Err(error)) => tracing::warn!(%error, "there is no tray icon"),
        None => tracing::info!("this desktop has no library for tray icons"),
    }
}

fn try_build(app: &AppHandle) -> tauri::Result<Tray> {
    let item = |id: &str, on| MenuItem::with_id(app, id, "", on, None::<&str>);
    let status = item("status", false)?;
    let open = item("open", true)?;
    let stop = item("stop", false)?;
    let quit = item("quit", true)?;
    let line = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(app, &[&status, &line()?, &open, &stop, &line()?, &quit])?;
    let mut builder = TrayIconBuilder::with_id(LABEL)
        .menu(&menu)
        // Mac 上点图标就是出菜单，别的系统左键打开窗口、右键出菜单。
        // A click shows the menu on a Mac; elsewhere the left button opens the window.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && !cfg!(target_os = "macos")
            {
                window::show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let icon = builder.build(app)?;
    Ok(Tray {
        icon,
        status,
        open,
        stop,
        quit,
    })
}

/// 托盘菜单，还有 Mac 屏幕顶上菜单里的「退出」。 / The tray's menu, and "Quit" in a Mac's menu bar.
pub fn chosen(app: &AppHandle, id: &str) {
    match id {
        "open" => window::show(app),
        "stop" | "quit" => {
            let (app, quit) = (app.clone(), id == "quit");
            host::spawn(async move {
                if quit && lock(&app.state::<Desk>().page).unsaved {
                    window::show(&app);
                    return ask(&app, "leave");
                }
                if !players_can_go(&app).await {
                    return;
                }
                if quit {
                    return leave(&app);
                }
                let backend = Arc::clone(&app.state::<Arc<Backend>>());
                let context = Context {
                    host: &app,
                    backend: &backend,
                };
                backend.server.stop(context, false).await;
            });
        }
        _ => {}
    }
}

/// 有人在玩就问一句，和界面里的停服按钮一样。 / Ask while people play, like the stop button does.
async fn players_can_go(app: &AppHandle) -> bool {
    let backend = app.state::<Arc<Backend>>();
    let online = backend.watchers.online();
    if online == 0 || !backend.server.is_running() {
        return true;
    }
    let question = text!(
        "还有 {online} 个人在玩。停服会先存好世界，再让他们断开。",
        "Players online: {online}. The world is saved first, then they are disconnected."
    );
    confirm(app, question, Text::new("停服", "Stop the server")).await
}

/// 弹系统的确认框，按了 `yes` 才是真。 / Ask with a system dialog; true once `yes` is pressed.
pub async fn confirm(app: &AppHandle, question: Text, yes: Text) -> bool {
    let english = app.state::<Desk>().english();
    let say = |text: Text| if english { text.en } else { text.zh }.into_owned();
    let yes = say(yes);
    let answer = AsyncMessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("Bamboo")
        .set_description(say(question))
        .set_buttons(MessageButtons::OkCancelCustom(
            yes.clone(),
            say(Text::new("取消", "Cancel")),
        ))
        .show()
        .await;
    match answer {
        MessageDialogResult::Ok | MessageDialogResult::Yes => true,
        MessageDialogResult::Custom(pressed) => pressed == yes,
        _ => false,
    }
}

/// 服务器状态、在线人数或语言变了。会在拿着状态锁的地方被调用，所以放到后台去看。
/// The server's state, who is online or the language changed. Callers may hold the lock on that
/// state, so look at it in the background.
///
/// 改菜单要等主线程，不能占着跑服务器的线程等：注销时主线程反过来在等存盘，等不到头。
/// Changing the menu waits for the main thread, so it must not hold a thread the server runs on: at
/// logout the main thread in turn waits for the save, and neither would end.
pub fn changed(app: &AppHandle) {
    if app.try_state::<Tray>().is_some() {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || refresh(&app));
    }
}

fn refresh(app: &AppHandle) {
    let (Some(tray), desk) = (app.try_state::<Tray>(), app.state::<Desk>()) else {
        return;
    };
    let backend = app.state::<Arc<Backend>>();
    let state = backend.server.state();
    let online = backend.watchers.online();
    let status = if desk.leaving.load(Ordering::Acquire) {
        text!("正在存盘退出…", "Saving before it exits…")
    } else {
        status(state, online)
    };
    let english = desk.english();
    let say = |text: Text| if english { text.en } else { text.zh };
    let status = say(status);
    let quit = if state == State::Stopped {
        Text::new("退出", "Quit")
    } else {
        Text::new("停服并退出", "Stop the server and quit")
    };
    let done = tray
        .icon
        .set_tooltip(Some(format!("Bamboo · {status}")))
        .and_then(|()| tray.status.set_text(&status))
        .and_then(|()| {
            tray.open
                .set_text(say(Text::new("打开窗口", "Open the window")))
        })
        .and_then(|()| {
            tray.stop
                .set_text(say(Text::new("停服", "Stop the server")))
        })
        .and_then(|()| tray.stop.set_enabled(state == State::Running))
        .and_then(|()| tray.quit.set_text(say(quit)));
    if let Err(error) = done {
        tracing::debug!(%error, "cannot update the tray");
    }
}

fn status(state: State, online: usize) -> Text {
    match state {
        State::Stopped => text!("没有开服", "The server is stopped"),
        State::Starting => text!("正在启动", "The server is starting"),
        State::Running => text!(
            "运行中，{online} 人在线",
            "Running, players online: {online}"
        ),
        State::Stopping => text!("正在存盘", "The server is saving"),
    }
}

/// Linux 上的托盘库是用到时才装进来的，没有的话那个库会直接崩掉，所以先试一下。
/// On Linux the tray library is loaded on demand, and the crate panics when there is none.
#[cfg(target_os = "linux")]
fn can_load() -> bool {
    [c"libayatana-appindicator3.so.1", c"libappindicator3.so.1"]
        .iter()
        .any(|name| {
            // SAFETY: the name is a valid C string. The library stays loaded, as the tray needs it.
            !unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY) }.is_null()
        })
}

#[cfg(not(target_os = "linux"))]
fn can_load() -> bool {
    true
}

/// 有的 Linux 桌面（比如默认的 GNOME）不显示托盘。问不出来就当没有，免得窗口收起来找不回来。
/// Some Linux desktops, plain GNOME among them, show no tray. No answer counts as none, so that the
/// window is never put where nothing can bring it back.
fn tray_is_visible() -> bool {
    !cfg!(target_os = "linux")
        || std::process::Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--reply-timeout=1000",
                "--dest=org.kde.StatusNotifierWatcher",
                "/StatusNotifierWatcher",
                "org.freedesktop.DBus.Properties.Get",
                "string:org.kde.StatusNotifierWatcher",
                "string:IsStatusNotifierHostRegistered",
            ])
            .output()
            .is_ok_and(|answer| String::from_utf8_lossy(&answer.stdout).contains("boolean true"))
}

/// Mac 菜单栏里的「退出」和 ⌘Q。系统自带的那一项直接结束进程，来不及存盘，换成自己的。
/// "Quit" and ⌘Q in a Mac's menu bar. The system's own item ends the process before anything is
/// saved, so ours replaces it.
#[cfg(target_os = "macos")]
pub fn menu_bar(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    if let Some(ours) = menu.items()?.first().and_then(|first| first.as_submenu()) {
        ours.remove_at(ours.items()?.len() - 1)?;
        ours.append(&MenuItem::with_id(
            app,
            "quit",
            "退出 Bamboo / Quit",
            true,
            Some("Cmd+Q"),
        )?)?;
    }
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use window::Page;

    #[test]
    fn closing_never_loses_the_server_or_a_draft() {
        let page = |ready, unsaved| Page { ready, unsaved };
        let clean = page(true, false);
        let draft = page(true, true);
        let gone = page(false, false);
        // 停着：直接走，有草稿先问。 / Stopped: just leave, unless there is a draft.
        assert_eq!(next(false, true, false, clean), Next::Leave);
        assert_eq!(next(false, true, true, draft), Next::AskLeave);
        assert_eq!(next(false, false, false, gone), Next::Leave);
        // 开着、有托盘：收起来，头一次说一声。 / Running with a tray: away, with a word at first.
        assert_eq!(next(true, true, false, clean), Next::AskAway);
        assert_eq!(next(true, true, true, draft), Next::PutAway);
        assert_eq!(next(true, true, false, gone), Next::PutAway);
        // 开着、没有托盘：问。 / Running without one: ask.
        assert_eq!(next(true, false, true, clean), Next::AskLeave);
        assert_eq!(next(true, false, true, gone), Next::Leave);
    }
}
