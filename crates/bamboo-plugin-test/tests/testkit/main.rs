//! 测试工具自己的测试：每个公开行为在单岛和多岛下各跑一遍。
//! Tests of the test kit: every public behaviour, on a single island and on several.
mod actions;
mod failures;
mod isolation;
mod probe;
mod scene;
mod screen;
mod sessions;

use bamboo_plugin_test::World;

/// 装上探针，两种模式各跑一遍。 / Run in both modes with the probe installed.
#[track_caller]
fn probed(test: impl FnMut(&mut World)) {
    World::both_modes("probe", probe::bamboo_plugin_v1, test);
}
