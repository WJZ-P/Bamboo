//! 任何线程都能问的维度资料、运行状况和世界目录。主控每秒换一次，问的人只拿锁抄一份。
//!
//! Dimension facts, metrics and the world directory for any thread. The master replaces them every
//! second; readers take a lock just long enough to copy.
use crate::world_options::WorldGenConfig;
use mc_bamboo_core::DimId;
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_plugin::{
    RegionsAnywhere,
    abi::{self, Handle, Status},
    fail,
};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

/// 换得没有这么勤就算旧了。 / Older than this counts as stale.
const STALE: Duration = Duration::from_millis(2500);

/// 主控公布的一份。 / What the master publishes.
#[derive(Clone, Copy, Default)]
pub(crate) struct Notice {
    pub(crate) metrics: abi::ServerMetrics,
    pub(crate) difficulty: i32,
    pub(crate) seed: i64,
}

pub(crate) struct Board {
    directory: Option<PathBuf>,
    notice: Mutex<Option<(Instant, Notice)>>,
    /// 海平面有人问才算：头一次要读完世界生成数据，开服时算会拖住第一个登录。
    /// Sea levels are worked out when asked for: the first one reads all worldgen data, which at
    /// startup would hold up the first login.
    generation: OnceLock<WorldGenConfig>,
}

fn dimension(dim: Handle) -> Result<DimId, Status> {
    let index = usize::try_from(dim).ok();
    index
        .and_then(DimId::from_index)
        .ok_or_else(|| fail!(NOT_FOUND, "there is no dimension {dim}"))
}

impl Board {
    pub(super) fn new(directory: Option<PathBuf>) -> Self {
        Self {
            directory,
            notice: Mutex::default(),
            generation: OnceLock::new(),
        }
    }

    /// 世界怎么生成，开服以后不变。 / How the world is generated; fixed once it runs.
    pub(crate) fn generated_by(&self, config: &WorldGenConfig) {
        self.generation.get_or_init(|| config.clone());
    }

    pub(crate) fn publish(&self, at: Instant, notice: Notice) {
        *self.notice.lock().unwrap() = Some((at, notice));
    }

    fn read(&self) -> Result<(Instant, Notice), Status> {
        let notice = *self.notice.lock().unwrap();
        notice.ok_or_else(|| fail!(UNAVAILABLE, "the server has not started yet"))
    }
}

impl RegionsAnywhere for Board {
    fn dimension_key(&self, dim: Handle) -> Result<String, Status> {
        dimension(dim).map(|dim| dim.key().to_owned())
    }

    fn find_dimension(&self, key: &str) -> Result<Handle, Status> {
        let known = |dim: &DimId| dim.key() == key || dim.path() == key;
        let dim = DimId::iter().find(known);
        dim.map(|dim| dim.index() as u64)
            .ok_or_else(|| fail!(NOT_FOUND, "there is no dimension {key:?}"))
    }

    fn dimensions(&self) -> Result<Vec<Handle>, Status> {
        Ok(DimId::ALL.iter().map(|dim| dim.index() as u64).collect())
    }

    fn dimension_info(&self, dim: Handle) -> Result<abi::DimensionInfo, Status> {
        let dim = dimension(dim)?;
        let (_, notice) = self.read()?;
        let facts = DimensionFacts::of(dim);
        let generation = self.generation.get().cloned().unwrap_or_default();
        Ok(abi::DimensionInfo {
            min_y: facts.min_y,
            height: facts.height,
            sea_level: generation.for_dimension(dim).sea_level(),
            has_ceiling: facts.has_ceiling.into(),
            has_skylight: facts.has_skylight.into(),
            coordinate_scale: facts.coordinate_scale,
            difficulty: notice.difficulty,
            seed: notice.seed,
            ..Default::default()
        })
    }

    fn server_metrics(&self) -> Result<abi::ServerMetrics, Status> {
        let (at, notice) = self.read()?;
        let mut metrics = notice.metrics;
        metrics.stale = (at.elapsed() > STALE).into();
        Ok(metrics)
    }

    fn world_directory(&self, plugin: &str) -> Result<String, Status> {
        let world = self.directory.as_deref();
        let world = world.ok_or_else(|| fail!(UNAVAILABLE, "this world is not saved"))?;
        let path = mc_bamboo_plugin::world_directory(world, plugin);
        if let Err(error) = std::fs::create_dir_all(&path) {
            tracing::warn!(plugin, path = %path.display(), %error, "cannot create a plugin's world directory");
            return Err(fail!(UNAVAILABLE, "cannot create the directory: {error}"));
        }
        path.into_os_string()
            .into_string()
            .map_err(|_| fail!(UNAVAILABLE, "the world directory is not UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_answer_by_handle_and_by_name() {
        let board = Board::new(None);
        for dim in board.dimensions().unwrap() {
            let key = board.dimension_key(dim).unwrap();
            assert_eq!(board.find_dimension(&key), Ok(dim));
        }
        assert_eq!(
            board.find_dimension("the_end"),
            Ok(DimId::End.index() as u64)
        );
        assert_eq!(
            board.find_dimension("other:the_end"),
            Err(Status::NOT_FOUND)
        );
        assert_eq!(board.dimension_key(9), Err(Status::NOT_FOUND));
        assert_eq!(board.dimension_info(0).err(), Some(Status::UNAVAILABLE));
        assert_eq!(board.world_directory("a").err(), Some(Status::UNAVAILABLE));
    }

    #[test]
    fn metrics_say_when_they_are_old() {
        let board = Board::new(None);
        assert_eq!(board.server_metrics().err(), Some(Status::UNAVAILABLE));
        let now = Instant::now();
        let mut notice = Notice::default();
        notice.metrics.players = 3;
        board.publish(now, notice);
        let read = board.server_metrics().unwrap();
        assert_eq!((read.players, read.stale), (3, 0));
        if let Some(before) = now.checked_sub(STALE * 2) {
            board.publish(before, notice);
            assert_eq!(board.server_metrics().unwrap().stale, 1);
        }
    }
}
