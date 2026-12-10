use mc_bamboo_plugin_abi as abi;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};
use tracing::{
    Callsite, Event, Level, Metadata, callsite, dispatcher, field, metadata, subscriber::Interest,
};

// 每个 (id, level) 对应一个永久调用点，过滤器按真实 target 工作。
// A permanent callsite per (id, level) lets filters match the actual target.
pub(crate) struct LogSites {
    target: &'static str,
    levels: [OnceLock<&'static Metadata<'static>>; 5],
}

struct Site(OnceLock<Metadata<'static>>);
impl Callsite for Site {
    fn set_interest(&self, _: Interest) {}
    fn metadata(&self) -> &Metadata<'_> {
        self.0.get().unwrap()
    }
}

impl LogSites {
    pub fn for_id(id: &str) -> &'static Self {
        static SITES: Mutex<BTreeMap<String, &'static LogSites>> = Mutex::new(BTreeMap::new());
        SITES
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_insert_with(|| {
                Box::leak(Box::new(Self {
                    target: format!("plugin::{id}").leak(),
                    levels: Default::default(),
                }))
            })
    }

    pub fn write(&self, level: u8, message: &str) {
        let severity = match level {
            abi::LOG_ERROR => Level::ERROR,
            abi::LOG_WARN => Level::WARN,
            abi::LOG_INFO => Level::INFO,
            abi::LOG_DEBUG => Level::DEBUG,
            abi::LOG_TRACE => Level::TRACE,
            _ => return,
        };
        let meta = self.levels[usize::from(level)].get_or_init(|| {
            let site: &'static Site = Box::leak(Box::new(Site(OnceLock::new())));
            let meta = site.0.get_or_init(|| {
                Metadata::new(
                    "plugin log",
                    self.target,
                    severity,
                    None,
                    None,
                    None,
                    field::FieldSet::new(&["message"], callsite::Identifier(site)),
                    metadata::Kind::EVENT,
                )
            });
            callsite::register(site);
            meta
        });
        dispatcher::get_default(|dispatch| {
            if dispatch.enabled(meta) {
                let values = [Some(&message as &dyn field::Value)];
                dispatch.event(&Event::new(meta, &meta.fields().value_set_all(&values)));
            }
        });
    }
}
