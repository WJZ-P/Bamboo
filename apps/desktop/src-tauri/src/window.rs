//! 桌面窗口：在哪、多大、放大几倍，下次打开照旧，保证整个在屏幕里。
//!
//! 记的是离那块屏幕左上角多远，按逻辑像素：屏幕换了排列、换了缩放比例，窗口还在原来那块屏幕的老位置；
//! 那块屏幕不在了就回到主屏幕中间。
//!
//! The desktop window: where it was, how large and how far zoomed in, kept for the next time and
//! always wholly on a screen.
//!
//! Positions are logical pixels from the corner of their screen. They survive screens that are
//! rearranged or scaled differently; when the screen is gone the window opens in the middle of the
//! main one.

use std::{
    path::PathBuf,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, DragDropEvent, Emitter, LogicalSize, Manager, Monitor, PhysicalPosition,
    WebviewWindow, WebviewWindowBuilder, utils::config::WindowConfig, webview::PageLoadEvent,
    window::Color,
};

use crate::{host, private_file};

pub const LABEL: &str = "main";
const FILE: &str = "desktop-window.json";
/// 停下来这么久才算挪完了。 / Moved or resized for good once it has been still for this long.
const SETTLED: Duration = Duration::from_millis(400);
/// 和浏览器一样的几档。 / The steps browsers use.
const ZOOMS: [f64; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Kept {
    place: Option<Place>,
    maximized: bool,
    zoom: f64,
    /// 说过「关窗是收起来」了。 / The user has been told that closing only puts the window away.
    told: bool,
    /// 界面上次用的是英文，托盘跟着它。 / The UI was last in English; the tray follows it.
    english: bool,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            place: None,
            maximized: false,
            zoom: 1.0,
            told: false,
            english: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Place {
    screen: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// 网页那边的情况。 / What the page has said about itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct Page {
    /// 在听关窗的询问，能弹出对话框。 / It listens and can show a dialog.
    pub ready: bool,
    /// 有没保存的设置。 / There are settings not saved yet.
    pub unsaved: bool,
}

pub struct Desk {
    file: PathBuf,
    config: WindowConfig,
    /// 便携版的网页数据放在解压目录里。 / Where a portable copy keeps the web view's data.
    web_data: Option<PathBuf>,
    kept: Mutex<Kept>,
    pub page: Mutex<Page>,
    /// 一次只建一个窗口。 / One window is built at a time.
    building: Mutex<()>,
    moved: AtomicU64,
    /// 拖进来过的文件。网页只知道名字，装的时候说要第几个，不能自己报一个路径。
    /// Files dropped so far. The page knows their names and asks by number; it cannot name a path.
    dropped: Mutex<Vec<PathBuf>>,
    pub leaving: AtomicBool,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Desk {
    pub fn new(directory: PathBuf, config: WindowConfig, web_data: Option<PathBuf>) -> Self {
        let file = directory.join(FILE);
        let kept = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            file,
            config,
            web_data,
            kept: Mutex::new(kept),
            page: Mutex::default(),
            building: Mutex::default(),
            moved: AtomicU64::new(0),
            dropped: Mutex::default(),
            leaving: AtomicBool::new(false),
        }
    }

    pub fn told(&self) -> bool {
        lock(&self.kept).told
    }

    pub fn english(&self) -> bool {
        lock(&self.kept).english
    }

    pub fn zoomed(&self) -> f64 {
        lock(&self.kept).zoom
    }

    pub fn set_told(&self) {
        self.keep(|kept| kept.told = true);
    }

    pub fn set_english(&self, english: bool) {
        self.keep(|kept| kept.english = english);
    }

    /// 变了才写盘。写不了就算了，只是下次不在原处。
    /// Written only when changed. A failure just means the window will not be where it was.
    fn keep(&self, change: impl FnOnce(&mut Kept)) {
        let mut kept = lock(&self.kept);
        let before = kept.clone();
        change(&mut kept);
        if *kept != before
            && let Err(error) = serde_json::to_vec(&*kept)
                .map_err(Into::into)
                .and_then(|bytes| private_file::replace(&self.file, &bytes))
        {
            tracing::debug!(%error, "cannot keep the window's place");
        }
    }

    /// 放大缩小一档，0 是回到原样。返回现在几倍。 / One step in or out, 0 resets; returns the zoom.
    pub fn zoom(&self, window: &WebviewWindow, step: i32) -> tauri::Result<f64> {
        let next = next_zoom(lock(&self.kept).zoom, step);
        window.set_zoom(next)?;
        self.keep(|kept| kept.zoom = next);
        Ok(next)
    }

    /// 窗口动过了，等它停稳再记。 / The window moved; note its place once it is still.
    pub fn moved(app: &AppHandle) {
        let turn = app.state::<Self>().moved.fetch_add(1, Ordering::Relaxed) + 1;
        let app = app.clone();
        host::spawn(async move {
            tokio::time::sleep(SETTLED).await;
            let desk = app.state::<Self>();
            if desk.moved.load(Ordering::Relaxed) == turn {
                desk.note_place(&app);
            }
        });
    }

    /// 有文件拖到窗口上、松手或者拖走了。 / Files are over the window, dropped or gone again.
    pub fn dragged(app: &AppHandle, event: &DragDropEvent) {
        #[derive(Clone, Serialize)]
        struct Dragged {
            over: bool,
            files: Vec<(usize, String)>,
        }
        let (over, paths) = match event {
            DragDropEvent::Enter { paths, .. } => (!paths.is_empty(), &[][..]),
            DragDropEvent::Drop { paths, .. } => (false, &paths[..]),
            DragDropEvent::Leave => (false, &[][..]),
            _ => return,
        };
        let desk = app.state::<Self>();
        let mut dropped = lock(&desk.dropped);
        let name = |path: &PathBuf| Some(path.file_name()?.to_string_lossy().into_owned());
        let files = (dropped.len()..)
            .zip(paths.iter().map(|path| name(path).unwrap_or_default()))
            .collect();
        dropped.extend_from_slice(paths);
        drop(dropped);
        let _ = app.emit("bamboo://dragged", Dragged { over, files });
    }

    pub fn dropped(&self, number: usize) -> Option<PathBuf> {
        lock(&self.dropped).get(number).cloned()
    }

    /// 最大化、最小化、全屏时，原来的大小留着不动。
    /// While maximized, minimized or in full screen, the ordinary size stays as it was.
    pub fn note_place(&self, app: &AppHandle) {
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        let is = |state: tauri::Result<bool>| state.unwrap_or(true);
        if !window.is_visible().unwrap_or(false)
            || is(window.is_minimized())
            || is(window.is_fullscreen())
        {
            return;
        }
        if is(window.is_maximized()) {
            return self.keep(|kept| kept.maximized = true);
        }
        if let Some(place) = here(&window) {
            self.keep(|kept| {
                kept.maximized = false;
                kept.place = Some(place);
            });
        }
    }
}

fn next_zoom(zoom: f64, step: i32) -> f64 {
    let near = |a: f64, b: f64| (a - b).abs() < 0.001;
    let next = match step {
        0 => None,
        1.. => ZOOMS.iter().find(|&&z| z > zoom && !near(z, zoom)),
        _ => ZOOMS.iter().rev().find(|&&z| z < zoom && !near(z, zoom)),
    };
    match (step, next) {
        (0, _) => 1.0,
        (_, Some(next)) => *next,
        (_, None) => zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]),
    }
}

fn here(window: &WebviewWindow) -> Option<Place> {
    let screen = window.current_monitor().ok()??;
    let at = window.outer_position().ok()?;
    let area = screen.work_area();
    let scale = screen.scale_factor();
    let size: LogicalSize<f64> = window.inner_size().ok()?.to_logical(scale);
    Some(Place {
        screen: screen.name()?.clone(),
        x: f64::from(at.x - area.position.x) / scale,
        y: f64::from(at.y - area.position.y) / scale,
        width: size.width,
        height: size.height,
    })
}

/// 在一块可用区域里放多大、放哪，都不超出去。没有原来的位置就放正中间。
/// The size and position within a screen's usable area, never past its edges. Without an earlier
/// position it goes in the middle.
fn fit(at: Option<(f64, f64)>, size: (f64, f64), area: (f64, f64)) -> [f64; 4] {
    let (width, height) = (size.0.min(area.0), size.1.min(area.1));
    let free = (area.0 - width, area.1 - height);
    let (x, y) = at.unwrap_or((free.0 / 2.0, free.1 / 2.0));
    [x.clamp(0.0, free.0), y.clamp(0.0, free.1), width, height]
}

/// 把窗口拿到前面，没有就建一个。Windows 上不能在主线程的回调里建，所以放到后台。
/// Bring the window to the front, or build one. Windows cannot build one inside a callback on the
/// main thread, so this happens in the background.
pub fn show(app: &AppHandle) {
    let app = app.clone();
    host::spawn(async move {
        if let Err(error) = open(&app) {
            tracing::error!(%error, "cannot open the window");
        }
    });
}

pub fn open(app: &AppHandle) -> tauri::Result<()> {
    let desk = app.state::<Desk>();
    let _turn = lock(&desk.building);
    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None => build(app, &desk)?,
    };
    window.unminimize()?;
    window.show()?;
    window.set_focus()
}

fn build(app: &AppHandle, desk: &Desk) -> tauri::Result<WebviewWindow> {
    let kept = lock(&desk.kept).clone();
    *lock(&desk.page) = Page::default();
    let config = &desk.config;
    let mut size = (config.width, config.height);
    let mut least = (
        config.min_width.unwrap_or(0.0),
        config.min_height.unwrap_or(0.0),
    );
    // 主屏幕另外问一次：屏幕睡着时 Mac 给的列表是空的。
    // The main screen is asked for as well: a Mac lists none while its displays sleep.
    let main = app.primary_monitor()?;
    let mut screens = app.available_monitors()?;
    screens.extend(main.clone());
    let known = kept.place.and_then(|place| {
        let named = |screen: &&Monitor| screen.name() == Some(&place.screen);
        Some((screens.iter().find(named)?.clone(), place))
    });
    let screen = match &known {
        Some((screen, _)) => Some(screen.clone()),
        None => main.or(screens.into_iter().next()),
    };
    let mut corner = None;
    if let Some(screen) = screen {
        let scale = screen.scale_factor();
        let area = screen.work_area();
        let usable: LogicalSize<f64> = area.size.to_logical(scale);
        let usable = (usable.width, usable.height);
        least = (least.0.min(usable.0), least.1.min(usable.1));
        let at = known.map(|(_, place)| {
            size = (place.width.max(least.0), place.height.max(least.1));
            (place.x, place.y)
        });
        let [x, y, width, height] = fit(at, size, usable);
        size = (width, height);
        corner = Some(PhysicalPosition::new(
            area.position.x + (x * scale).round() as i32,
            area.position.y + (y * scale).round() as i32,
        ));
    }

    let mut builder = WebviewWindowBuilder::from_config(app, config)?
        .visible(false)
        .inner_size(size.0, size.1)
        .min_inner_size(least.0, least.1)
        // 网页画出来之前先是这个颜色，不闪白。 / Shown until the page paints, instead of white.
        .background_color(Color(7, 8, 13, 255))
        .on_page_load(|window, load| {
            if load.event() == PageLoadEvent::Started {
                *lock(&window.state::<Desk>().page) = Page::default();
            }
        });
    if let Some(data) = &desk.web_data {
        builder = builder.data_directory(data.clone());
    }
    // 用系统自己的三个圆点，标题栏的底色和内容还是网页画的。
    // The system's own three buttons; the page still draws the title bar around them.
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .decorations(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .traffic_light_position(tauri::LogicalPosition::new(14.0, 21.0));
    }
    let window = builder.build()?;
    // 先到那块屏幕上再定大小，缩放比例才对。 / On the right screen first, so that its scale applies.
    if let Some(corner) = corner {
        window.set_position(corner)?;
        window.set_size(LogicalSize::new(size.0, size.1))?;
    }
    if kept.maximized {
        window.maximize()?;
    }
    if kept.zoom != 1.0 {
        window.set_zoom(kept.zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]))?;
    }
    Ok(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_never_leaves_its_screen() {
        let laptop = (1280.0, 672.0);
        // 头一次：正中间，放不下就缩。 / The first time: in the middle, smaller if it has to be.
        assert_eq!(
            fit(None, (1120.0, 720.0), laptop),
            [80.0, 0.0, 1120.0, 672.0]
        );
        let inside = Some((100.0, 50.0));
        assert_eq!(
            fit(inside, (900.0, 580.0), laptop),
            [100.0, 50.0, 900.0, 580.0]
        );
        // 原来的屏幕更大：推回来。 / From a larger screen: pushed back in.
        let outside = Some((2000.0, 900.0));
        assert_eq!(
            fit(outside, (900.0, 580.0), laptop),
            [380.0, 92.0, 900.0, 580.0]
        );
        let above = Some((-300.0, -40.0));
        assert_eq!(
            fit(above, (3000.0, 2000.0), laptop),
            [0.0, 0.0, 1280.0, 672.0]
        );
    }

    #[test]
    fn zoom_goes_in_steps_and_stops_at_the_ends() {
        assert_eq!([1, -1, 0].map(|step| next_zoom(1.0, step)), [1.1, 0.9, 1.0]);
        assert_eq!([1, -1].map(|step| next_zoom(1.13, step)), [1.25, 1.1]);
        assert_eq!((next_zoom(3.0, 1), next_zoom(0.5, -1)), (3.0, 0.5));
        assert_eq!(next_zoom(1000.0, 1), 3.0);
    }

    #[test]
    fn an_odd_file_counts_as_none() {
        let read = |text: &str| serde_json::from_str::<Kept>(text).unwrap_or_default();
        assert_eq!(read("{"), Kept::default());
        assert_eq!(read("{}"), Kept::default());
        assert!(read(r#"{"told":true}"#).told);
    }
}
