//! `/spreadplayers` 的单元测试。
//!
//! Unit tests for `/spreadplayers`.

use mc_bamboo_world::flat;

use crate::command::test_support::Scene;

fn positions(scene: &Scene) -> Vec<(f64, f64, f64)> {
    scene
        .players
        .iter()
        .map(|(id, _)| {
            let position = scene.region.players[id].position();
            (position.x, position.y, position.z)
        })
        .collect()
}

#[test]
fn targets_land_on_block_centres_inside_the_square_and_apart() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0), ("Latte", 0)]);
    super::pin_random_seed(12345);
    let (messages, result) = scene.run("spreadplayers 0 0 4 20 false @a");
    assert_eq!(result, Some(3));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("commands.spreadplayers.success.entities(3, 0.5, 0.5, "),
        "{messages:?}"
    );
    let landed = positions(&scene);
    for &(x, y, z) in &landed {
        assert_eq!(x.fract().abs(), 0.5, "{x}");
        assert_eq!(z.fract().abs(), 0.5, "{z}");
        assert!((-20.5..=20.5).contains(&x) && (-20.5..=20.5).contains(&z));
        // 站在超平坦的草方块上（`surface_y` 是草上面那格）。
        // Standing on the flat grass (`surface_y` is the block above it).
        assert_eq!(y, f64::from(flat::surface_y()));
    }
    for (index, a) in landed.iter().enumerate() {
        for b in &landed[index + 1..] {
            let distance = ((a.0 - b.0).powi(2) + (a.2 - b.2).powi(2)).sqrt();
            assert!(distance >= 3.0, "{a:?} {b:?}");
        }
    }
    // 同一个固定种子跑两次，落点一样。
    // The same pinned seed lands the same way twice.
    super::pin_random_seed(12345);
    scene.run("spreadplayers 0 0 4 20 false @a");
    assert_eq!(positions(&scene), landed);
}

#[test]
fn teams_share_one_point() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0), ("Latte", 0)]);
    scene.run("team add red");
    scene.run("team join red Kitten");
    scene.run("team join red Mochi");
    super::pin_random_seed(7);
    let (messages, result) = scene.run("spreadplayers 100 -50 2 10 true @a");
    assert_eq!(result, Some(2));
    assert!(
        messages[0].starts_with("commands.spreadplayers.success.teams(2, 100.5, -49.5, "),
        "{messages:?}"
    );
    let landed = positions(&scene);
    assert_eq!(landed[0], landed[1]);
    assert_ne!(landed[0], landed[2]);
}

#[test]
fn an_impossible_spread_and_a_low_height_fail() {
    let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0), ("Latte", 0)]);
    assert_eq!(
        scene.run("spreadplayers 0 0 1 1 under -100 false @a"),
        (
            vec!["commands.spreadplayers.failed.invalid.height(-100, -64)".to_owned()],
            None
        )
    );
    // 三个点挤在 3×3 的方块里，互相至少隔 50 格：10000 轮也放不下。
    // Three points in a 3×3 square at least 50 blocks apart never fit in 10000 rounds.
    super::pin_random_seed(1);
    let (messages, result) = scene.run("spreadplayers 0 0 50 1 false @a");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("commands.spreadplayers.failed.entities(3, 0.5, 0.5, "),
        "{messages:?}"
    );
    // 落脚高度在地面以下：地面那格高于 maxHeight，站不住。
    // A landing height below the surface: the surface block is above maxHeight, so unsafe.
    super::pin_random_seed(1);
    let (messages, _) = scene.run(&format!(
        "spreadplayers 0 0 1 5 under {} false @s",
        flat::surface_y() - 1
    ));
    assert!(
        messages[0].starts_with("commands.spreadplayers.failed.entities(1, "),
        "{messages:?}"
    );
}

#[test]
fn spreadplayers_needs_level_two() {
    let mut scene = Scene::new(&[("Mochi", 0)]);
    let (messages, result) = scene.run("spreadplayers 0 0 1 1 false @s");
    assert_eq!(result, None);
    assert!(
        messages[0].starts_with("command.unknown.command"),
        "{messages:?}"
    );
}

#[test]
fn initial_positions_match_create_initial_positions() {
    // JVM 里实测：`createInitialPositions(new SingleThreadedRandomSource(0x5eed), 2, -9.5, -9.5,
    // 10.5, 10.5)` 的两个点，和之后的一个 `nextDouble()`。
    // Measured in the JVM: the two points of `createInitialPositions(new
    // SingleThreadedRandomSource(0x5eed), 2, -9.5, -9.5, 10.5, 10.5)` and the next
    // `nextDouble()`.
    super::pin_random_seed(0x5eed);
    let mut random = super::thread_local_random();
    let mut points = [super::Position::default(); 2];
    for point in &mut points {
        point.randomize(&mut random, -9.5, -9.5, 10.5, 10.5);
    }
    assert_eq!(
        [(points[0].x, points[0].z), (points[1].x, points[1].z)],
        [
            (4.055_200_947_291_482, 1.980_068_884_890_498),
            (2.984_035_438_573_331, 6.836_998_573_675_356)
        ]
    );
    assert_eq!(random.next_double(), 0.163_843_116_830_425_4);
}
