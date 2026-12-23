use std::sync::mpsc::{Receiver, channel};

use super::*;
use crate::{inbound::Inbound, world::tests::Harness};

const INTERVAL: Duration = Duration::from_millis(50);

/// 一口假钟，按给定的长短推进主控的刻。 / A fake clock driving master ticks of given lengths.
struct Clock {
    watch: LagWatch,
    events: Receiver<LagEvent>,
    now: Instant,
    expected: Instant,
    scene: Scene,
}

fn quiet_scene() -> Scene {
    Scene {
        away: Vec::new(),
        generating: 0,
        online: Vec::new(),
        disks: Vec::new(),
        server_plugins: Vec::new(),
    }
}

impl Clock {
    /// 开服头一段已经过去。 / Already past the settling time.
    fn settled() -> Self {
        let mut clock = Self::fresh();
        clock.run(500, 5);
        clock.events.try_iter().for_each(drop);
        clock
    }

    fn fresh() -> Self {
        let (send, events) = channel();
        let now = Instant::now();
        Self {
            watch: LagWatch::new(Box::new(move |event| send.send(event).unwrap())),
            events,
            now,
            expected: now,
            scene: quiet_scene(),
        }
    }

    fn tick(&mut self, late: u64, work: u64) {
        self.tick_after(0, late, work);
    }

    /// 刻前先做 `between` 毫秒的请求。 / Requests take `between` ms before the tick.
    fn tick_after(&mut self, between: u64, late: u64, work: u64) {
        let started = (self.now + Duration::from_millis(between)).max(self.expected)
            + Duration::from_millis(late);
        let finished = started + Duration::from_millis(work);
        let tick = Tick {
            expected: self.expected,
            started,
            finished,
            waited: Duration::ZERO,
            between: Duration::from_millis(between),
            interval: INTERVAL,
        };
        // 落后太多就像真的世界一样把欠的刻丢掉。 / Drop overdue ticks like the real world.
        self.expected += INTERVAL;
        if finished > self.expected + INTERVAL * 8 {
            self.expected = finished;
        }
        self.now = finished;
        if self.watch.tick(&tick, PhaseTimes::default) {
            self.watch.close(finished, &self.scene, &|_| {
                LagPlace::area(DimId::Nether, Vec::new())
            });
        }
    }

    fn run(&mut self, ticks: usize, work: u64) {
        for _ in 0..ticks {
            self.tick(0, work);
        }
    }

    fn seen(&self) -> Vec<LagEvent> {
        self.events.try_iter().collect()
    }
}

#[test]
fn steady_ticks_only_say_that_all_is_well() {
    let mut clock = Clock::fresh();
    clock.run(90, 200);
    assert!(clock.seen().is_empty(), "开服头 20 秒不报");
    let mut clock = Clock::settled();
    // 40 毫秒一刻很满，但是跟得上。 / 40 ms ticks are full but keep up.
    clock.run(1200, 40);
    let seen = clock.seen();
    assert!((5..=7).contains(&seen.len()), "一分钟六次平安：{seen:?}");
    assert!(seen.iter().all(|event| matches!(event, LagEvent::Calm(_))));
}

#[test]
fn a_slow_master_is_reported_after_two_windows_and_ends_after_two_good_ones() {
    let mut clock = Clock::settled();
    clock.run(20, 100);
    let mut seen = clock.seen();
    assert!(
        !seen.iter().any(|e| matches!(e, LagEvent::Slow(_))),
        "两秒内还不算"
    );
    clock.run(60, 100);
    seen.extend(clock.seen());
    assert!(matches!(seen[0], LagEvent::Began), "{seen:?}");
    let LagEvent::Slow(evidence) = &seen[1] else {
        panic!("{seen:?}")
    };
    assert_eq!(evidence.place, LagPlace::Server);
    assert!((evidence.tps - 10.0).abs() < 0.6, "{evidence:?}");
    assert!((evidence.tick_ms - 100.0).abs() < 1.0, "{evidence:?}");
    clock.run(45, 5);
    assert!(
        !clock.seen().iter().any(|e| matches!(e, LagEvent::Calm(_))),
        "好了一个窗口还不算恢复"
    );
    clock.run(120, 5);
    let seen = clock.seen();
    assert!(matches!(seen[..], [LagEvent::Calm(_)]), "{seen:?}");
}

/// 报着的岛并走以后，报告和这个窗口里记下的都算到合成的岛上，旧编号不再出现。
/// Once the reported island is merged, the report and what this window noted go to the one it
/// joined, and the old number does not come up again.
#[test]
fn a_merged_island_takes_its_lag_along() {
    let mut clock = Clock::settled();
    clock.scene.away = vec![(3, Duration::from_secs(60))];
    clock.run(100, 5);
    let reported = |seen: &[LagEvent]| {
        let slow = seen.iter().filter_map(|event| match event {
            LagEvent::Slow(evidence) => Some(evidence.island),
            _ => None,
        });
        slow.collect::<Vec<_>>()
    };
    assert_eq!(reported(&clock.seen()).last(), Some(&Some(3)));

    clock.scene.away.clear();
    let areas = &mut clock.watch.window.as_mut().unwrap().areas;
    for (id, seconds) in [(1, 1), (3, 4)] {
        let runs = areas.entry(id).or_default();
        (runs.count, runs.wall) = (4, Duration::from_secs(seconds));
    }
    let place = || LagPlace::area(DimId::Nether, vec!["Steve".to_owned()]);
    clock.watch.merged(1, 3, place);
    assert!(clock.watch.reports(1) && !clock.watch.reports(3));
    assert!(matches!(
        &clock.seen()[..],
        [LagEvent::Merged { from: 3, into: 1, place: told }] if *told == place()
    ));
    clock.watch.merged(5, 4, || panic!("没在报它"));
    assert!(clock.seen().is_empty());
    clock.run(110, 5);
    assert_eq!(reported(&clock.seen()), [Some(1)]);
}

#[test]
fn one_long_tick_is_a_hitch_and_not_lag() {
    let mut clock = Clock::settled();
    clock.run(10, 5);
    // 两刻各 200 毫秒还不值得说，它们让后面的刻晚开始也不是机器的错。
    // Two ticks of 200 ms are not worth a word, nor is the machine to blame for the late ones
    // after them.
    clock.tick(0, 200);
    clock.tick(0, 200);
    clock.run(100, 5);
    clock.tick(0, 600);
    clock.run(100, 5);
    let hitches: Vec<_> = clock
        .seen()
        .into_iter()
        .filter(|event| !matches!(event, LagEvent::Calm(_)))
        .collect();
    let [LagEvent::Hitch(hitch)] = &hitches[..] else {
        panic!("{hitches:?}")
    };
    assert_eq!(hitch.ms, 600.0);
    assert_eq!(hitch.place, LagPlace::Server);
}

/// 控制台的一条大命令在两刻之间跑：是活重，不是机器没让它跑。
/// A heavy console command runs between two ticks: that is work, not a stalled machine.
#[test]
fn a_heavy_command_between_ticks_is_work() {
    let mut clock = Clock::settled();
    clock.tick_after(600, 0, 5);
    clock.run(100, 5);
    let seen = clock.seen();
    let hitch = seen.iter().find_map(|event| match event {
        LagEvent::Hitch(hitch) => Some(hitch),
        _ => None,
    });
    let hitch = hitch.expect("顿了一下");
    assert_eq!(hitch.place, LagPlace::Server);
    assert_eq!(hitch.costs[0].0, LagCost::Requests);
}

#[test]
fn ticks_that_start_late_blame_the_process() {
    let mut clock = Clock::settled();
    for _ in 0..80 {
        clock.tick(60, 5);
    }
    let seen = clock.seen();
    let Some(LagEvent::Slow(evidence)) = seen.last() else {
        panic!("{seen:?}")
    };
    assert_eq!(evidence.place, LagPlace::Process);

    let mut clock = Clock::settled();
    clock.tick(700, 5);
    clock.run(100, 5);
    let seen = clock.seen();
    let hitch = seen.iter().find_map(|event| match event {
        LagEvent::Hitch(hitch) => Some(hitch),
        _ => None,
    });
    let hitch = hitch.expect("顿了一下");
    assert_eq!(hitch.place, LagPlace::Process);
    assert!(hitch.costs.is_empty());
}

#[test]
fn an_area_that_never_returns_is_behind_while_the_master_keeps_up() {
    let mut clock = Clock::settled();
    clock.scene.away = vec![(3, Duration::from_secs(9))];
    clock.run(130, 5);
    let seen = clock.seen();
    let slow = seen.iter().find_map(|event| match event {
        LagEvent::Slow(evidence) => Some(evidence),
        _ => None,
    });
    let slow = slow.expect("岛卡住了");
    assert!(matches!(
        slow.place,
        LagPlace::Area {
            dimension: "minecraft:the_nether",
            ..
        }
    ));
    let asked = clock.watch.errand(3).expect("正在卡，岛要量自己");
    assert!(asked.survey, "最慢的岛要细看");
    assert!(!clock.watch.errand(4).unwrap().survey);
}

/// 历史曲线要的「最忙的岛」：取走之前一直留着最长的，不算等线程，取过就重新开始。
/// The busiest island for the history: the longest tick stays until it is taken, without the wait
/// for a thread, and then starts over.
#[test]
fn the_longest_island_tick_is_kept_until_it_is_taken() {
    let mut server = Harness::new(2);
    let region = server.region();
    let mut watch = Clock::fresh().watch;
    let ms = Duration::from_millis;
    assert_eq!(watch.take_peak(), None);
    watch.island_ran(1, ms(30), ms(12), None, region);
    watch.island_ran(2, ms(0), ms(7), None, region);
    assert_eq!(watch.take_peak(), Some(12.0));
    assert_eq!(watch.take_peak(), None);
    watch.island_ran(2, ms(0), ms(7), None, region);
    assert_eq!(watch.take_peak(), Some(7.0));
}

#[test]
fn a_dead_island_is_reported_at_the_middle_of_its_area() {
    let mut clock = Clock::fresh();
    let chunks = [ChunkPos::new(10, -20), ChunkPos::new(13, -18)];
    let report = Some("island-dead.txt".to_owned());
    clock
        .watch
        .island_dead(DimId::Nether, &chunks, vec!["Steve".to_owned()], report);
    let seen = clock.seen();
    let [LagEvent::IslandDead(island)] = &seen[..] else {
        panic!("{seen:?}")
    };
    assert_eq!(island.dimension, "minecraft:the_nether");
    assert_eq!((island.x, island.z), (192, -296));
    assert_eq!(island.players, ["Steve"]);
    assert_eq!(island.report.as_deref(), Some("island-dead.txt"));
}

#[test]
fn laggy_players_and_a_slow_disk_are_noted_without_lag() {
    let disk = |busy: u64, accesses: u64, waiting: usize| mc_bamboo_storage::chunk_io::DiskLoad {
        busy: Duration::from_millis(busy),
        accesses,
        current: Duration::ZERO,
        waiting,
    };
    let mut watch = Clock::fresh().watch;
    let mut scene = quiet_scene();
    scene.online = vec![
        ("Near".to_owned(), 40),
        ("Far".to_owned(), 320),
        ("Moon".to_owned(), 2600),
    ];
    scene.disks = vec![disk(100, 2, 9)];
    let health = watch.health(&scene);
    assert_eq!(health.online, 3);
    let names: Vec<&str> = health.laggy.iter().map(|(name, _)| &name[..]).collect();
    assert_eq!(names, ["Moon", "Far"]);
    assert!(health.disk.is_none(), "一次不算");
    scene.disks = vec![disk(900, 10, 7)];
    let slow = watch.health(&scene).disk.expect("连着两次都慢");
    assert_eq!((slow.ms, slow.waiting), (100.0, 7));
    // 没有东西在等就不算慢。 / Nothing waiting means nothing is held up.
    scene.disks = vec![disk(1900, 20, 0)];
    assert!(watch.health(&scene).disk.is_none());
}

#[test]
fn plugin_time_hidden_in_other_work_is_moved_to_plugins() {
    let mut costs = vec![
        (LagCost::Entities, 40.0),
        (LagCost::Requests, 10.0),
        (LagCost::Plugins, 5.0),
    ];
    move_to_plugins(&mut costs, 35.0);
    assert_eq!(
        costs,
        [
            (LagCost::Plugins, 35.0),
            (LagCost::Entities, 10.0),
            (LagCost::Requests, 10.0),
        ]
    );
    let before = costs.clone();
    move_to_plugins(&mut costs, 3.0);
    assert_eq!(costs, before, "单独量到的比估的多就用量到的");
}

fn console(server: &Harness, line: &str) {
    server
        .inbox_sender()
        .send(Inbound::ConsoleCommand(line.to_owned()))
        .unwrap();
}

/// 按便签细看一刻：数得出实体、量得到 CPU 时间，看完就关掉计时。
/// Surveying one tick as asked: entities counted, CPU time taken, and timing off afterwards.
#[test]
fn a_survey_counts_what_is_there_and_ends_with_the_tick() {
    let mut server = Harness::new_one_island(4);
    let _client = server.join_and_settle("Steve");
    server.tick();
    let feet = {
        let region = server.region();
        region.players.values().next().unwrap().position()
    };
    let (x, y, z) = (feet.x as i32 + 20, feet.y as i32, feet.z as i32);
    for _ in 0..60 {
        console(&server, &format!("summon cow {x} {y} {z}"));
    }
    server.tick();
    server.tick();
    let island = server.island();
    island.errand = Some(Box::new(Errand {
        survey: true,
        ..Errand::default()
    }));
    run_errand(island, |island| {
        for _ in 0..200 {
            std::hint::black_box(island.region.entities.iter_public().count());
        }
    });
    let errand = island.errand.take().expect("便签带回来了");
    let found = errand.found.expect("细看过");
    assert!(errand.cpu.is_some_and(|cpu| cpu > Duration::ZERO) || cfg!(windows));
    assert_eq!(found.entities, 60);
    assert!(
        island.region.profiler.end_survey().is_empty(),
        "只看一刻，看完就关"
    );
}

/// 按区块摊好以后怎么合成「一处」。 / How per-chunk costs become one spot.
#[test]
fn a_spot_names_the_heaviest_place_its_contents_and_who_is_near() {
    let cow = 11;
    let crowd = Pile {
        nanos: 60e6,
        entities: 300,
        sum: Vec3::new(300.0 * 100.0, 300.0 * 64.0, 300.0 * -30.0),
        kinds: HashMap::from([(cow, 300)]),
        blocks: Vec::new(),
    };
    let clock = Pile {
        nanos: 2e6,
        blocks: vec![(
            TriggerKind::Block(0),
            TriggerCost {
                nanos: 2_000_000,
                count: 9,
                at: mc_bamboo_core::BlockPos::new(90, 70, -40),
            },
        )],
        ..Pile::default()
    };
    let players = [
        ("Far", Vec3::new(4000.0, 64.0, 0.0)),
        ("Close", Vec3::new(101.0, 64.0, -30.0)),
        ("Nearby", Vec3::new(160.0, 64.0, -30.0)),
    ];
    let spot = spot_of(DimId::Overworld, vec![clock, crowd], &players);
    assert_eq!((spot.x, spot.y, spot.z), (100, 64, -30));
    assert_eq!(spot.ms, 62.0);
    assert_eq!(spot.players, ["Close", "Nearby"]);
    assert_eq!(spot.kinds.len(), 1);
    assert_eq!((spot.entities, spot.kinds[0].count), (300, 300));
    assert!(spot.blocks.is_empty(), "只是碰巧在旁边的方块不列");

    let hopper = Pile {
        nanos: 9e6,
        entities: 1,
        sum: Vec3::new(5.0, 5.0, 5.0),
        kinds: HashMap::from([(cow, 1)]),
        blocks: vec![(
            TriggerKind::Block(1),
            TriggerCost {
                nanos: 8_900_000,
                count: 500,
                at: mc_bamboo_core::BlockPos::new(-3, 12, 7),
            },
        )],
    };
    let spot = spot_of(DimId::End, vec![hopper], &[]);
    assert_eq!((spot.x, spot.y, spot.z), (-3, 12, 7), "方块重就指方块");
    assert_eq!(spot.blocks[0].count, 500);
    assert!(spot.entities == 0 && spot.kinds.is_empty(), "一头牛不算");
}
