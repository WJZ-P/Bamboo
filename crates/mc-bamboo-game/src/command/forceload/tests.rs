//! `/forceload` 的单元测试：反馈、返回值、上限、排序和 `chunk_tickets.dat`。
//!
//! `/forceload` unit tests: feedback, results, the limit, ordering and
//! `chunk_tickets.dat`.

use mc_bamboo_core::ChunkPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::director::TicketOp;

use crate::command::test_support::Scene;

fn forced(scene: &Scene) -> Vec<ChunkPos> {
    scene.global.forced_chunks.iter().copied().collect()
}

#[test]
fn add_and_remove_track_changed_chunks() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("forceload add 0 0"),
        (
            vec!["commands.forceload.added.single([0, 0], minecraft:overworld)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        std::mem::take(&mut scene.global.ticket_requests),
        [TicketOp::Forced {
            pos: ChunkPos::new(0, 0),
            forced: true
        }]
    );
    assert_eq!(
        scene.run("forceload add 5 5"),
        (vec!["commands.forceload.added.failure".to_owned()], None)
    );
    assert!(scene.global.ticket_requests.is_empty());
    // 已有的那个不算，只剩一个变化时按单个报。
    // The existing one does not count; a single change reports as single.
    assert_eq!(
        scene.run("forceload add 0 0 31 15"),
        (
            vec!["commands.forceload.added.single([1, 0], minecraft:overworld)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        scene.run("forceload add -16 -16 15 15"),
        (
            vec![
                "commands.forceload.added.multiple(3, minecraft:overworld, [-1, -1], [0, 0])"
                    .to_owned()
            ],
            Some(3)
        )
    );
    assert_eq!(forced(&scene).len(), 5);
    assert_eq!(
        scene.run("forceload remove -16 -16 15 15"),
        (
            vec![
                "commands.forceload.removed.multiple(4, minecraft:overworld, [-1, -1], [0, 0])"
                    .to_owned()
            ],
            Some(4)
        )
    );
    assert_eq!(forced(&scene), [ChunkPos::new(1, 0)]);
    assert_eq!(
        scene.run("forceload remove 0 0"),
        (vec!["commands.forceload.removed.failure".to_owned()], None)
    );
}

#[test]
fn too_many_chunks_and_coordinates_outside_the_world_fail() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    assert_eq!(
        scene.run("forceload add 0 0 1000 1000"),
        (
            vec!["commands.forceload.toobig(256, 3969)".to_owned()],
            None
        )
    );
    // 正好 16×16 个区块可以。
    // Exactly 16×16 chunks is allowed.
    assert_eq!(scene.run("forceload add 0 0 255 255").1, Some(256));
    assert_eq!(
        scene.run("forceload add 30000000 0"),
        (vec!["argument.pos.outofworld".to_owned()], None)
    );
    assert_eq!(
        scene.run("forceload add -30000001 0"),
        (vec!["argument.pos.outofworld".to_owned()], None)
    );
    assert!(scene.global.forced_chunks.len() == 256);
}

#[test]
fn query_lists_in_pack_order_and_checks_one_chunk() {
    let mut scene = Scene::new(&[("Kitten", 2)]);
    // 没有强制区块：红色的 `added.none`，不是报错，返回 0。
    // No forced chunks: the red `added.none`, not an error, returning 0.
    assert_eq!(
        scene.run("forceload query"),
        (
            vec!["commands.forceload.added.none(minecraft:overworld)".to_owned()],
            Some(0)
        )
    );
    scene.run("forceload add -16 -16 31 15");
    // `ChunkPos.pack()` 的 z 在高 32 位、x 按无符号排：z = -1 先，x = -1 排在 x = 1 后面。
    // `ChunkPos.pack()` keeps z in the high 32 bits and x unsigned: z = -1 first, and
    // x = -1 after x = 1.
    assert_eq!(
        scene.run("forceload query"),
        (
            vec!["commands.forceload.list.multiple(6, minecraft:overworld, [0, -1], [1, -1], [-1, -1], [0, 0], [1, 0], [-1, 0])"
                .to_owned()],
            Some(6)
        )
    );
    assert_eq!(
        scene.run("forceload query 5 5"),
        (
            vec!["commands.forceload.query.success([0, 0], minecraft:overworld)".to_owned()],
            Some(1)
        )
    );
    assert_eq!(
        scene.run("forceload query 100 100"),
        (
            vec!["commands.forceload.query.failure([6, 6], minecraft:overworld)".to_owned()],
            None
        )
    );
    scene.global.ticket_requests.clear();
    assert_eq!(
        scene.run("forceload remove all"),
        (
            vec!["commands.forceload.removed.all(minecraft:overworld)".to_owned()],
            Some(0)
        )
    );
    assert!(scene.global.forced_chunks.is_empty());
    assert_eq!(scene.global.ticket_requests.len(), 6);
    scene.run("forceload add 0 0");
    assert_eq!(
        scene.run("forceload query"),
        (
            vec!["commands.forceload.list.single(minecraft:overworld, [0, 0])".to_owned()],
            Some(1)
        )
    );
}

#[test]
fn chunk_tickets_round_trip_in_the_official_shape() {
    let mut chunks = mc_bamboo_world::ticket::TicketTable::new();
    assert_eq!(
        crate::save_data::chunk_tickets_tag(&chunks.tickets_for_save(false)),
        Tag::Compound(Vec::new())
    );
    chunks.set_forced(ChunkPos::new(3, -4), true);
    chunks.set_forced(ChunkPos::new(0, 0), true);
    let tag = crate::save_data::chunk_tickets_tag(&chunks.tickets_for_save(false));
    let entry = |x: i32, z: i32| {
        Tag::Compound(vec![
            ("chunk_pos".to_owned(), Tag::IntArray(vec![x, z])),
            ("level".to_owned(), Tag::Int(31)),
            (
                "type".to_owned(),
                Tag::String("minecraft:forced".to_owned()),
            ),
        ])
    };
    assert_eq!(
        tag,
        Tag::Compound(vec![(
            "tickets".to_owned(),
            Tag::List(vec![entry(0, 0), entry(3, -4)])
        )])
    );
    assert_eq!(
        crate::save_data::parse_forced_chunks(&tag),
        [ChunkPos::new(0, 0), ChunkPos::new(3, -4)]
    );
}

#[test]
fn forceload_needs_level_two() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("forceload query");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
}
