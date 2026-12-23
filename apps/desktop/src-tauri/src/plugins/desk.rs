//! 动插件要用的东西：收到了还没说要装的包，和每个插件最近一分钟的耗时。
//! What changing plugins needs: packages received but not installed, and what each plugin cost over
//! the last minute.

use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use mc_bamboo_server::shelf::{Draft, KEEP_INCOMING, Shelf, ShelfError};
use tokio::task;
use uuid::Uuid;

use super::said;
use crate::text::{Answer, text};

/// 一个插件包最大这么多。 / The largest accepted package.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// 等着装的最多这么多个，再来就丢掉最早的：半小时里一直传也写不满磁盘。
/// The most packages waiting; past this the oldest goes, so uploads cannot fill the disk.
const MAX_HELD: usize = 8;

#[derive(Default)]
pub struct Desk {
    /// 装、删、开关、改配置一次一件。面板会排队，桌面窗口不会。
    /// Installing, removing, switching and editing happen one at a time. The panel queues requests;
    /// the desktop window does not.
    pub turn: tokio::sync::Mutex<()>,
    /// 看一个包要把库读进内存，一次看一个。 / Looking reads a library into memory, so one at a time.
    looking: tokio::sync::Mutex<()>,
    held: Mutex<Vec<Held>>,
    clock: Mutex<Clock>,
}

/// 收到的一个包，丢掉它就删文件。 / A received package; dropping it deletes the file.
pub struct Package {
    pub path: PathBuf,
    token: String,
    /// 是要放进哪个插件目录的。 / The plugin directory it is meant for.
    plugins: PathBuf,
}

impl Drop for Package {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Package {
    /// 给要收的包找个地方。 / A place for a package about to be received.
    pub async fn expect(plugins: PathBuf) -> Answer<Self> {
        task::spawn_blocking(move || {
            let folder = Shelf::new(&plugins)
                .incoming()
                .map_err(|error| said(error.into()))?;
            // 244 位随机数，猜不到。 / 244 random bits, not to be guessed.
            let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            Ok(Self {
                path: folder.join(format!("{token}.zip")),
                token,
                plugins,
            })
        })
        .await
        .unwrap_or_else(|error| Err(interrupted(error)))
    }
}

struct Held {
    package: Package,
    draft: Draft,
    until: Instant,
}

pub fn interrupted(error: task::JoinError) -> crate::text::Text {
    text!(
        "做到一半中断了：{error}",
        "This was interrupted halfway: {error}"
    )
}

impl Desk {
    fn held(&self) -> MutexGuard<'_, Vec<Held>> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        held.retain(|held| held.until > now);
        held
    }

    /// 收完了，看一遍，留着等用户说装不装。返回装它用的凭证。
    /// It has arrived: look at it and keep it until the user decides. Returns the token to install
    /// it with.
    pub async fn look(&self, package: Package) -> Answer<(String, Draft)> {
        let _one = self.looking.lock().await;
        let (package, draft) = task::spawn_blocking(move || {
            let draft = Shelf::new(&package.plugins).inspect(&package.path);
            (package, draft)
        })
        .await
        .map_err(interrupted)?;
        let draft = draft.map_err(said)?;
        let token = package.token.clone();
        // 装不了的不用留。 / There is no use in keeping what cannot be installed.
        if draft.installable() {
            let mut held = self.held();
            if held.len() >= MAX_HELD {
                held.remove(0);
            }
            held.push(Held {
                package,
                draft: draft.clone(),
                until: Instant::now() + KEEP_INCOMING,
            });
        }
        Ok((token, draft))
    }

    pub fn draft(&self, token: &str) -> Option<Draft> {
        let held = self.held();
        let held = held.iter().find(|held| held.package.token == token)?;
        Some(held.draft.clone())
    }

    /// 取出来装。插件目录换过了的不算。 / Take it out to install, unless the plugin folder changed.
    pub fn take(&self, token: &str, plugins: &Path) -> Option<(Package, Draft)> {
        let mut held = self.held();
        let at = held
            .iter()
            .position(|held| held.package.token == token && held.package.plugins == plugins)?;
        let held = held.remove(at);
        Some((held.package, held.draft))
    }

    /// 没装成，放回去还能再试。 / It was not installed; put it back for another try.
    pub fn put_back(&self, package: Package, draft: Draft) {
        self.held().push(Held {
            package,
            draft,
            until: Instant::now() + KEEP_INCOMING,
        });
    }

    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 过了一秒：这一秒的刻率，要的时候再去读每个插件累计用了多久。没开服时是空的。
    /// Another second: its tick rate, and what plugins used in total, read only when needed. Empty
    /// while no server runs.
    pub fn second(&self, server: Option<(f64, impl FnOnce() -> Vec<(String, u64)>)>) {
        let mut clock = self.clock();
        match server {
            Some((ticks, nanos)) => clock.second(ticks, nanos),
            None => *clock = Clock::default(),
        }
    }

    /// 这个插件最近一分钟里每刻占多少毫秒。 / Milliseconds per tick of a plugin over the last minute.
    pub fn ms_per_tick(&self, id: &str) -> f64 {
        self.clock().ms_per_tick(id)
    }
}

/// 每五秒记一次各插件累计用了多久，留一分钟。
/// Every five seconds the plugins' totals are noted, for a minute.
#[derive(Default)]
struct Clock {
    seconds: u32,
    ticks: f64,
    samples: VecDeque<(f64, Vec<(String, u64)>)>,
}

impl Clock {
    const STEP: u32 = 5;
    const KEPT: usize = 13;

    fn second(&mut self, ticks: f64, nanos: impl FnOnce() -> Vec<(String, u64)>) {
        self.ticks += ticks;
        self.seconds += 1;
        if !self.seconds.is_multiple_of(Self::STEP) && !self.samples.is_empty() {
            return;
        }
        let nanos = nanos();
        // 累计的变少了，是换了一代插件。 / A smaller total means that the plugins were reloaded.
        let reloaded = self.samples.back().is_some_and(|(_, last)| {
            last.len() != nanos.len()
                || last
                    .iter()
                    .zip(&nanos)
                    .any(|(a, b)| a.0 != b.0 || a.1 > b.1)
        });
        if reloaded {
            self.samples.clear();
        }
        if self.samples.len() == Self::KEPT {
            self.samples.pop_front();
        }
        self.samples.push_back((self.ticks, nanos));
    }

    fn ms_per_tick(&self, id: &str) -> f64 {
        let (Some((from, first)), Some((to, last))) = (self.samples.front(), self.samples.back())
        else {
            return 0.0;
        };
        let total = |nanos: &[(String, u64)]| nanos.iter().find(|(other, _)| other == id)?.1.into();
        let (Some(first), Some(last)): (Option<u64>, Option<u64>) = (total(first), total(last))
        else {
            return 0.0;
        };
        let ticks = to - from;
        if ticks < 1.0 {
            return 0.0;
        }
        (last - first) as f64 / 1e6 / ticks
    }
}

/// 没做成时说给用户听的话。 / What to tell the user when it did not work.
pub fn explain(error: ShelfError) -> crate::text::Text {
    use crate::text::Text;
    match error {
        ShelfError::Io(error) => {
            let why = Text::from(error);
            Text::new(
                format!("动不了插件目录：{}", why.zh),
                format!("Cannot change the plugin folder: {}", why.en),
            )
        }
        ShelfError::NotFound => text!(
            "没有找到，可能刚被删掉或改了名字。刷新一下再看。",
            "It was not found; it may just have been removed or renamed. Refresh and look again."
        ),
        ShelfError::Loose => text!(
            "这个插件是散装在文件夹里的，不能直接换。先在这里删掉它（数据可以留着），再装新的。",
            "This plugin is installed as a loose folder and cannot be replaced directly. Remove it \
             here first (its data can stay), then install the new one."
        ),
        ShelfError::NameTaken(name) => text!(
            "插件目录里的 {name} 是别的插件，装不进去。先给它改个名字。",
            "{name} in the plugin folder belongs to another plugin. Rename it first."
        ),
        ShelfError::PackageChanged => text!(
            "这个包和刚才看的不一样了，没有装。重新选一次。",
            "The package is no longer the one you looked at, so it was not installed. Choose it \
             again."
        ),
        ShelfError::NotEditable => text!(
            "这个文件不能在这里看或者改。",
            "This file cannot be shown or edited here."
        ),
        ShelfError::TooLarge => text!(
            "这个文件太大了，这里只能改 256 KB 以内的。",
            "This file is too large; only files up to 256 KB can be edited here."
        ),
        ShelfError::Changed => text!(
            "这个文件刚被别的地方改过，没有保存。先重新读取再改。",
            "This file was changed elsewhere, so nothing was saved. Reload it first."
        ),
        ShelfError::Invalid { line, message } => match line {
            Some(line) => text!(
                "第 {line} 行写错了，没有保存：{message}",
                "Line {line} is not valid, so nothing was saved: {message}"
            ),
            None => text!(
                "内容写错了，没有保存：{message}",
                "The content is not valid, so nothing was saved: {message}"
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cost_per_tick_covers_the_last_minute_and_starts_over_with_new_plugins() {
        let mut clock = Clock::default();
        let mut nanos = 0;
        let mut run = |clock: &mut Clock, seconds: u32, ms_per_tick: u64| {
            for _ in 0..seconds {
                nanos += 20 * ms_per_tick * 1_000_000;
                clock.second(20.0, || vec![("shop".into(), nanos)]);
            }
        };
        assert_eq!(clock.ms_per_tick("shop"), 0.0);
        run(&mut clock, 30, 2);
        assert!((clock.ms_per_tick("shop") - 2.0).abs() < 1e-9);
        // 一分钟以前的不算了。 / What was more than a minute ago no longer counts.
        run(&mut clock, 70, 1);
        assert!((clock.ms_per_tick("shop") - 1.0).abs() < 1e-9);
        assert_eq!(clock.ms_per_tick("other"), 0.0);
        // 没人在，世界不走，也不除以零。 / An empty paused world has no ticks to divide by.
        for _ in 0..70 {
            clock.second(0.0, || vec![("shop".into(), u64::MAX)]);
        }
        assert_eq!(clock.ms_per_tick("shop"), 0.0);
        for _ in 0..5 {
            clock.second(20.0, || vec![("shop".into(), 5)]);
        }
        assert_eq!(clock.ms_per_tick("shop"), 0.0);
    }
}
