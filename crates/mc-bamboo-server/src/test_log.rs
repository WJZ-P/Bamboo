//! 单元测试里收下这个线程写的日志。 / Collects the log lines of this thread in unit tests.

use std::{
    io,
    sync::{Arc, LazyLock, Mutex},
};

use tracing::{Dispatch, Level, subscriber::NoSubscriber};

/// 只有一个订阅者时，`tracing` 按第一次碰到日志的那个线程决定要不要记，别的测试线程先碰到就
/// 永远不记了。多登记一个，就按全部登记的来算。
///
/// With a single subscriber, `tracing` decides whether a log line is enabled from the thread that
/// reaches it first, and another test's thread would switch it off for good. A second registered
/// one makes it ask them all.
static SECOND: LazyLock<Dispatch> = LazyLock::new(|| Dispatch::new(NoSubscriber::new()));

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 跑一段代码，返回它的结果和 INFO 及以上的日志。
///
/// Run some code and return its result with the log lines at INFO and above.
pub(crate) fn captured<T>(run: impl FnOnce() -> T) -> (T, String) {
    LazyLock::force(&SECOND);
    let lines = Captured::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, run);
    let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    (result, text)
}
