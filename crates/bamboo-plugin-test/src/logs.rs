//! 收下插件写的日志和宿主提到插件的日志，按插件分给各个世界，同时印进测试输出。
//!
//! Captures what plugins log and what the host logs about them, hands each line to the world the
//! plugin is in, and prints it into the test output.

use std::{
    collections::HashMap,
    fmt::{self, Write},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};
use tracing::{
    Event, Level, Metadata, Subscriber,
    field::{Field, Visit},
    span,
    subscriber::Interest,
};

/// 插件日志的目标前缀，见宿主的 `log`。 / Target prefix of what plugins log.
const PREFIX: &str = "plugin::";

/// 一行日志。 / One log line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    /// 哪个插件的。 / The plugin it belongs to.
    pub plugin: String,
    /// 级别，如 `INFO`。 / Level, such as `INFO`.
    pub level: &'static str,
    /// 内容；宿主写的行后面跟着各个字段。 / Text; lines from the host end with their fields.
    pub text: String,
    /// 插件自己写的，不是宿主提到它。 / Written by the plugin, not by the host about it.
    pub own: bool,
}

impl fmt::Display for Log {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{} {}] {}", self.plugin, self.level, self.text)
    }
}

/// 一个世界收到的日志。 / The lines one world received.
pub(crate) type Sink = Arc<Mutex<Vec<Log>>>;

static SINKS: Mutex<Option<HashMap<String, Sink>>> = Mutex::new(None);

/// 装上收集器；进程里已经有别人的收集器时返回假。
/// Install the collector. False when the process already has someone else's.
pub(crate) fn install() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| tracing::subscriber::set_global_default(Collector::default()).is_ok())
}

/// 从现在起把这些插件的日志送进 `sink`。 / Send these plugins' lines to `sink` from now on.
pub(crate) fn attach<'a>(plugins: impl Iterator<Item = &'a str>, sink: &Sink) {
    let mut sinks = SINKS.lock().unwrap_or_else(PoisonError::into_inner);
    let sinks = sinks.get_or_insert_default();
    for plugin in plugins {
        sinks.insert(plugin.to_owned(), sink.clone());
    }
}

/// 世界关了，不再收。 / The world is closed; stop collecting for it.
pub(crate) fn detach(sink: &Sink) {
    let mut sinks = SINKS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(sinks) = sinks.as_mut() {
        sinks.retain(|_, other| !Arc::ptr_eq(other, sink));
    }
}

#[derive(Default)]
struct Collector(AtomicU64);

#[derive(Default)]
struct Line {
    plugin: Option<String>,
    message: String,
    fields: String,
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message.push_str(value),
            "plugin" => self.plugin = Some(value.to_owned()),
            name => _ = write!(self.fields, " {name}={value}"),
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        match field.name() {
            "message" => _ = write!(self.message, "{value:?}"),
            "plugin" => self.plugin = Some(format!("{value:?}").trim_matches('"').to_owned()),
            name => _ = write!(self.fields, " {name}={value:?}"),
        }
    }
}

fn wanted(metadata: &Metadata<'_>) -> bool {
    metadata.is_event()
        && (metadata.target().starts_with(PREFIX)
            || *metadata.level() <= Level::WARN
            || *metadata.level() == Level::INFO && metadata.fields().field("plugin").is_some())
}

impl Subscriber for Collector {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if wanted(metadata) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        wanted(metadata)
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::TRACE)
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(self.0.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let metadata = event.metadata();
        let mut line = Line::default();
        event.record(&mut line);
        let own = metadata.target().strip_prefix(PREFIX);
        let level = metadata.level().as_str();
        let Some(plugin) = own.map(str::to_owned).or(line.plugin) else {
            println!("[server {level}] {}{}", line.message, line.fields);
            return;
        };
        let log = Log {
            plugin,
            level,
            text: line.message + &line.fields,
            own: own.is_some(),
        };
        println!("{log}");
        let sink = {
            let sinks = SINKS.lock().unwrap_or_else(PoisonError::into_inner);
            sinks
                .as_ref()
                .and_then(|sinks| sinks.get(&log.plugin).cloned())
        };
        if let Some(sink) = sink {
            sink.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(log);
        }
    }

    fn enter(&self, _: &span::Id) {}

    fn exit(&self, _: &span::Id) {}
}
