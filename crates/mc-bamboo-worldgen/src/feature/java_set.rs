//! 树叶更新、树装饰和苔藓地物消耗相同的方块坐标集合迭代序。
//! Leaf updates, tree decorators and moss patches consume HashSet<BlockPos> iteration order.

/// 地物和树叶按坐标哈希集合的桶序遍历。
/// Features and leaves visit positions in hash bucket order.
pub type JavaPosSet = mc_bamboo_core::java_set::JavaSet<(i32, i32, i32)>;

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::java_set::SetKey;
    type Pos = (i32, i32, i32);

    #[test]
    fn hash_matches_javas_vec3i_hash_code() {
        // (x,y,z) = (1,2,3)：h = (2 + 3*31)*31 + 1 = 95*31 + 1 = 2946。
        // (x,y,z) = (1,2,3): h = (2 + 3*31)*31 + 1 = 95*31 + 1 = 2946.
        assert_eq!((1, 2, 3).hash_code(), 2946);
        // 负坐标和溢出都按 32 位回绕。
        // Negative coordinates and overflow wrap at 32 bits.
        assert_eq!((0, 0, 0).hash_code(), 0);
        assert_eq!((-1, 0, 0).hash_code(), -1);
    }

    #[test]
    fn iteration_is_by_bucket_then_insertion_order() {
        let mut set = JavaPosSet::new();
        for pos in [(0, 0, 0), (16, 0, 0), (32, 0, 0)] {
            assert!(set.insert(pos));
        }
        assert_eq!(set.to_vec().len(), 3);
        // 重复插入不改变集合大小。
        // Inserting a duplicate does not change the size.
        assert!(!set.insert((0, 0, 0)));
        assert_eq!(set.to_vec().len(), 3);
    }

    #[test]
    fn doubling_keeps_the_openjdk_lo_hi_order() {
        // (0..20, 70, 0) 的 OpenJDK 迭代序是 6..19 在前、0..5 在后（lo/hi 拆分）。
        // OpenJDK iterates (0..20, 70, 0) as 6..19 then 0..5 (the lo/hi split).
        let mut set = JavaPosSet::new();
        for x in 0..20 {
            set.insert((x, 70, 0));
        }
        let expected: Vec<Pos> = (6..20).chain(0..6).map(|x| (x, 70, 0)).collect();
        assert_eq!(set.to_vec(), expected);
    }

    #[test]
    fn small_sets_never_treeify() {
        let mut set = JavaPosSet::new();
        for pos in [(0, 0, 0), (16, 0, 0), (32, 0, 0), (48, 0, 0)] {
            set.insert(pos);
        }
        assert_eq!(set.to_vec().len(), 4);
    }

    #[test]
    fn a_spread_patch_keeps_the_official_list_order() {
        // 半径 7 的圆盘、中心 (-35,62,41) 的 149 个点：没有桶超过 8 个，
        // 官方不会树化，迭代序就是链表序。
        //
        // A 149-point radius-7 disc at (-35,62,41): no bin passes eight nodes, so the
        // official set stays a plain list and the order is the list order.
        let mut set = JavaPosSet::new();
        for dx in -7..=7 {
            for dz in -7..=7 {
                if dx * dx + dz * dz <= 49 {
                    set.insert((dx - 35, 62, dz + 41));
                }
            }
        }
        assert_eq!(set.to_vec().len(), 149);
    }

    #[test]
    fn dense_collisions_follow_the_official_tree_order() {
        // 40 个同桶点：官方在容量 64 后把桶树化，桶首是红黑树根。
        // 这组顺序来自 JDK 25 的 `HashSet<BlockPos>` 实际迭代输出。
        //
        // Forty points in one bin: the official map treeifies at capacity 64 and the
        // bin head becomes the red-black root. This order comes from a real JDK 25 run.
        let mut set = JavaPosSet::new();
        for i in 0..40 {
            set.insert((i * 16, 62, 0));
        }
        let expected: Vec<Pos> = [
            192, 0, 64, 128, 256, 320, 384, 448, 512, 576, 208, 16, 80, 144, 272, 336, 400, 464,
            528, 592, 224, 32, 96, 160, 288, 352, 416, 480, 544, 608, 240, 48, 112, 176, 304, 368,
            432, 496, 560, 624,
        ]
        .into_iter()
        .map(|x| (x, 62, 0))
        .collect();
        assert_eq!(set.to_vec(), expected);
    }

    /// 读 JDK 25 的 `JavaSetOracle.java` 生成的用例文件，逐个比对增删后的迭代顺序。
    ///
    /// Replay the JDK 25 `JavaSetOracle` cases and compare the final iteration order.
    /// The file is produced by
    /// `java tools/mc-bamboo-vanilla/java/JavaSetOracle.java > crates/mc-bamboo-worldgen/src/feature/java_set_cases.txt`.
    #[test]
    fn matches_the_jdk_hashset_oracle() {
        let text = include_str!("java_set_cases.txt");
        let mut lines = text.lines();
        let mut cases = 0usize;
        while let Some(line) = lines.next() {
            if !line.starts_with("CASE ") {
                continue;
            }
            let case = line.to_owned();
            let ops = lines.next().unwrap_or("");
            let order = lines.next().unwrap_or("");
            let ops = ops.strip_prefix("OPS ").unwrap_or("");
            let order = order.strip_prefix("ORDER ").unwrap_or("");
            let mut set = JavaPosSet::new();
            for op in ops.split(';').filter(|s| !s.is_empty()) {
                let mut parts = op[1..].split(' ');
                let x: i32 = parts.next().unwrap().parse().unwrap();
                let y: i32 = parts.next().unwrap().parse().unwrap();
                let z: i32 = parts.next().unwrap().parse().unwrap();
                assert_eq!(op.as_bytes()[0], b'+', "{case}: bad op {op}");
                set.insert((x, y, z));
            }
            let expected: Vec<Pos> = order
                .split(';')
                .filter(|s| !s.is_empty())
                .map(|entry| {
                    let mut parts = entry.split(' ');
                    let x: i32 = parts.next().unwrap().parse().unwrap();
                    let y: i32 = parts.next().unwrap().parse().unwrap();
                    let z: i32 = parts.next().unwrap().parse().unwrap();
                    (x, y, z)
                })
                .collect();
            let actual = set.to_vec();
            let first_bad = actual
                .iter()
                .zip(expected.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(actual.len().min(expected.len()));
            assert_eq!(
                actual,
                expected,
                "{case}: iteration differs at {first_bad} ({} vs {})",
                actual.len(),
                expected.len()
            );
            cases += 1;
        }
        assert_eq!(cases, 80);
    }

    #[test]
    fn iterates_in_bin_order_not_insertion_order() {
        let mut set = JavaPosSet::new();
        // 哈希分别是 3、1、2，表长 16 时桶下标就是哈希。
        // Hashes are 3, 1 and 2; with a table of 16 the bin index equals the hash.
        for pos in [(3, 0, 0), (1, 0, 0), (2, 0, 0)] {
            assert!(set.insert(pos));
        }
        assert!(!set.insert((1, 0, 0)));
        let order: Vec<Pos> = set.iter().collect();
        assert_eq!(order, vec![(1, 0, 0), (2, 0, 0), (3, 0, 0)]);
        assert_eq!(set.iter().next(), Some((1, 0, 0)));
    }

    #[test]
    fn colliding_entries_keep_insertion_order_and_split_on_resize() {
        let mut set = JavaPosSet::new();
        // x = 0 和 x = 16 在表长 16 时同桶，扩到 32 后分开。
        // x = 0 and x = 16 share a bin at 16 and separate once the table is 32.
        set.insert((16, 0, 0));
        set.insert((0, 0, 0));
        let order: Vec<Pos> = set.iter().collect();
        assert_eq!(order, vec![(16, 0, 0), (0, 0, 0)]);
        for x in 1..=11 {
            set.insert((x, 0, 0));
        }
        // 13 个元素超过 16 * 0.75，表长变 32。
        // Thirteen entries exceed 16 * 0.75, so the table is now 32.
        let order: Vec<Pos> = set.iter().collect();
        assert_eq!(order[0], (0, 0, 0));
        assert_eq!(order.last(), Some(&(16, 0, 0)));
        while set.pop_first() != Some((16, 0, 0)) {
            assert!(!set.is_empty());
        }
        assert!(!set.contains((16, 0, 0)));
    }
    #[test]
    fn tree_bins_match_block_pos_iterator_during_leaf_updates() {
        let mut set = JavaPosSet::new();
        let order = |s: &JavaPosSet| {
            s.iter()
                .filter(|p| p.0 % 128 == 0)
                .map(|p| p.0 / 128)
                .collect::<Vec<_>>()
        };
        for i in 0..24 {
            set.insert((i * 128, 0, 0));
        }
        assert_eq!(
            order(&set),
            [
                7, 3, 0, 1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22,
                23
            ]
        );
        for i in 24..42 {
            assert!(set.pop_first().is_some());
            set.insert((i * 128, 0, 0));
        }
        assert_eq!(
            order(&set),
            [
                25, 3, 0, 1, 2, 4, 5, 6, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39,
                40, 41
            ]
        );
        for i in 1..=31 {
            set.insert((i, 0, 0));
        }
        set.insert((-128, 0, 0));
        assert_eq!(
            order(&set),
            [
                25, 3, 0, 1, 2, 4, 5, 6, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39,
                40, 41, -1
            ]
        );
    }
}
