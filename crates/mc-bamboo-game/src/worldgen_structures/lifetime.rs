//! 世界和可能晚于世界退出的后台工作共同持有共享缓存。
//! Worlds and background jobs that can outlive them own the shared caches.

use std::sync::{Arc, Mutex};

use mc_bamboo_core::DimId;
use mc_bamboo_worldgen::{Worldgen, dimension::Dimension};

use super::{SHARED_STRUCTURES, STRUCTURE_THREADS, ThreadKey, WorldGenConfig, thread_key};

type Keys = [ThreadKey; DimId::COUNT];

// 只在开关世界时改动，和最后一次移除缓存串行。热路径不查这张表。
// Serialize world registration with last-use eviction. Generation never reads this list.
static USERS: Mutex<Vec<Keys>> = Mutex::new(Vec::new());

/// 按存档最终选定的设置登记三个维度，放在世界的工作线程之后析构。
/// Register all dimensions with the resolved save settings. Drop after the worker pools.
pub(crate) struct WorldCaches(Arc<CacheOwner>);

/// 预热和地图查询可以在世界关闭后完成，最后一份引用负责回收。
/// Warm-up and map searches may finish after shutdown. The last owner evicts the entries.
///
/// 绑定了世界生成数据的世界不登记：它的缓存挂在自己的生成上下文上，随世界一起释放，
/// 也不能替别的世界回收进程表。
///
/// Worlds with bound generation data register nothing: their caches hang off their own
/// generation context, are freed with the world, and must not evict the process tables.
pub(crate) struct CacheOwner {
    keys: Option<Keys>,
}

impl WorldCaches {
    pub(crate) fn new(config: &WorldGenConfig) -> Self {
        if config.generation.is_some() {
            return Self(Arc::new(CacheOwner { keys: None }));
        }
        let keys = DimId::ALL.map(|dim| thread_key(&config.for_dimension(dim)));
        USERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(keys.clone());
        Self(Arc::new(CacheOwner { keys: Some(keys) }))
    }

    pub(crate) fn background(&self) -> Arc<CacheOwner> {
        Arc::clone(&self.0)
    }
}

fn terrain_key(key: &ThreadKey) -> (i64, &'static str) {
    (key.0, key.1.unwrap_or("minecraft:overworld"))
}

impl Drop for WorldCaches {
    fn drop(&mut self) {
        // 工作线程退出时会自动释放。嵌入的世界线程可以继续开下一个世界。
        // Worker locals die with their threads. The host thread can open another world.
        for key in self.0.keys.iter().flatten() {
            STRUCTURE_THREADS.with_borrow_mut(|local| local.remove(key));
            crate::worldgen::release_thread_generator(terrain_key(key));
        }
    }
}

impl Drop for CacheOwner {
    fn drop(&mut self) {
        let Some(keys) = &self.keys else {
            return;
        };
        let mut users = USERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(index) = users.iter().position(|other| other == keys) else {
            return;
        };
        users.swap_remove(index);
        for (key, dimension) in
            keys.iter()
                .zip([Dimension::Overworld, Dimension::Nether, Dimension::End])
        {
            if users.iter().any(|other| other.contains(key)) {
                continue;
            }
            if let Some(entries) = SHARED_STRUCTURES.get() {
                entries
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(key);
            }
            // 结构开关、平坦参数不同也能共用地形生成器。
            // The terrain generator can be shared across structure flags and flat settings.
            let terrain = terrain_key(key);
            if !users
                .iter()
                .flatten()
                .any(|other| terrain_key(other) == terrain)
            {
                Worldgen::release_shared_generator(dimension, terrain.1, terrain.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_options::LevelType;
    use crate::worldgen_structures::{shared_structure_if_ready, structure_names, warm_up};

    #[test]
    fn overlapping_worlds_and_detached_jobs_hold_all_three_generators() {
        let config = WorldGenConfig {
            seed: 693030121,
            level_type: LevelType::Normal,
            ..Default::default()
        };
        let first = WorldCaches::new(&config);
        let other = WorldCaches::new(&WorldGenConfig {
            generate_structures: false,
            ..config.clone()
        });
        let warm = first.background();
        let data = Worldgen::shared().unwrap();
        let refs = DimId::ALL.map(|dim| {
            let config = config.for_dimension(dim);
            let generator = data
                .shared_dimension_generator(config.worldgen_dimension(), config.seed)
                .unwrap();
            Arc::downgrade(&generator)
        });
        warm_up(&config).unwrap();
        let state = Arc::downgrade(&shared_structure_if_ready(&config).unwrap().state);
        drop(first);
        assert!(state.upgrade().is_some());
        drop(warm);
        assert!(state.upgrade().is_none());
        assert!(refs.iter().all(|weak| weak.upgrade().is_some()));
        drop(other);
        assert!(refs.iter().all(|weak| weak.upgrade().is_none()));
    }

    #[test]
    fn worlds_with_bound_generation_leave_the_process_tables_alone() {
        let config = WorldGenConfig {
            seed: 693030123,
            level_type: LevelType::Normal,
            ..Default::default()
        };
        let process = WorldCaches::new(&config);
        warm_up(&config).unwrap();
        let state = Arc::downgrade(&shared_structure_if_ready(&config).unwrap().state);
        let bound = WorldCaches::new(&WorldGenConfig {
            generation: Some(Arc::new(crate::worldgen::GenerationContext::new(
                Worldgen::load().unwrap(),
            ))),
            ..config.clone()
        });
        assert!(bound.0.keys.is_none());
        drop(bound);
        assert!(state.upgrade().is_some());
        drop(process);
        assert!(state.upgrade().is_none());
    }

    #[test]
    fn last_matching_flat_world_releases_only_its_own_cache() {
        let config = WorldGenConfig {
            seed: 693030122,
            ..Default::default()
        };
        let mut changed = config.clone();
        changed.flat.layers[1].1 += 1;
        let first = WorldCaches::new(&config);
        let second = WorldCaches::new(&config);
        let third = WorldCaches::new(&changed);
        let refs = [&config, &changed].map(|config| {
            assert!(!structure_names(config).is_empty());
            let shared = shared_structure_if_ready(config).unwrap();
            (
                Arc::downgrade(&shared.state),
                Arc::downgrade(&shared.preset),
            )
        });
        drop(first);
        assert!(refs[0].0.upgrade().is_some());
        assert!(refs[0].1.upgrade().is_some());
        drop(second);
        assert!(refs[0].0.upgrade().is_none());
        assert!(refs[0].1.upgrade().is_none());
        assert!(refs[1].0.upgrade().is_some());
        drop(third);
        assert!(refs[1].0.upgrade().is_none());
        assert!(refs[1].1.upgrade().is_none());
        let cache = SHARED_STRUCTURES.get().unwrap().lock().unwrap();
        assert!(!cache.contains_key(&thread_key(&config)));
        assert!(!cache.contains_key(&thread_key(&changed)));
    }
}
