//! 插件状态按所属岛和装载身份隔离。 / Island-owned, plugin-specific state.
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct IslandState {
    seed: u64,
    streams: BTreeMap<usize, u64>,
    pub(super) slots: BTreeMap<(usize, u64), String>,
}
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}
impl IslandState {
    pub(super) fn set_identity(&mut self, seed: i64, island: u32) {
        self.seed = mix(seed as u64) ^ mix(u64::from(island));
    }
    pub(super) fn random(&mut self, plugin: usize, name: &str) -> u64 {
        let state = self.streams.entry(plugin).or_insert_with(|| {
            let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, b| {
                (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            });
            mix(self.seed ^ hash)
        });
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(*state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_stream_is_independent_of_load_order_and_other_consumers() {
        let mut a = IslandState::default();
        let mut b = IslandState::default();
        a.set_identity(-123, 77);
        b.set_identity(-123, 77);
        for _ in 0..32 {
            let expected = a.random(0, "count");
            b.random(0, "other");
            assert_eq!(expected, b.random(1, "count"));
        }
    }
}
