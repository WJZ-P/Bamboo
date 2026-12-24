use super::*;

fn area(players: &[&str]) -> LagPlace {
    LagPlace::Area {
        dimension: "minecraft:overworld",
        players: players.iter().map(|name| (*name).to_owned()).collect(),
        player_count: players.len(),
    }
}

/// 一片每刻 120 毫秒、实体占大头的地方。 / An area at 120 ms per tick, mostly entities.
fn crowded() -> LagEvidence {
    LagEvidence {
        tps: 20.0,
        target_tps: 20.0,
        place: area(&["Steve"]),
        island: Some(3),
        tick_ms: 120.0,
        on_cpu: Some(0.97),
        costs: vec![(LagCost::Entities, 100.0), (LagCost::Redstone, 12.0)],
        spots: vec![LagSpot {
            dimension: "minecraft:overworld",
            x: 100,
            y: 64,
            z: -30,
            ms: 96.0,
            entities: 812,
            kinds: vec![
                Counted {
                    id: "minecraft:cow",
                    count: 790,
                },
                Counted {
                    id: "minecraft:item",
                    count: 22,
                },
            ],
            blocks: Vec::new(),
            players: vec!["Steve".to_owned()],
        }],
        entities: 900,
        functions: Vec::new(),
        plugins: Vec::new(),
        generating: 0,
        health: Health::default(),
    }
}

fn load(system: f32, server: f32, top: Option<(&str, f32)>) -> MachineLoad {
    MachineLoad {
        system,
        server,
        top: top.map(|(name, percent)| (name.to_owned(), percent)),
    }
}

#[test]
fn heavy_work_is_named_even_on_a_busy_machine() {
    let mut evidence = crowded();
    let entities = LagCause::Work {
        cost: LagCost::Entities,
    };
    let busy = load(99.0, 10.0, Some(("ffmpeg", 80.0)));
    let only_work = std::slice::from_ref(&entities);
    assert_eq!(judge(&evidence, Some(&busy)), only_work);
    assert_eq!(judge(&evidence, None), only_work);

    // 一半时间没轮到跑，但单是活就装不下一刻：两条都说，活在前。
    // Off the CPU half the time, yet the work alone overfills a tick: name both, work first.
    evidence.on_cpu = Some(0.5);
    let causes = judge(&evidence, Some(&busy));
    assert_eq!(causes[0], entities);
    assert!(
        matches!(&causes[1], LagCause::CpuElsewhere { program: Some(name), .. } if name == "ffmpeg")
    );
}

#[test]
fn work_that_would_fit_is_blamed_on_what_keeps_it_from_running() {
    let mut evidence = crowded();
    evidence.on_cpu = Some(0.3);
    let other = judge(&evidence, Some(&load(100.0, 12.0, Some(("ffmpeg", 80.0)))));
    let [
        LagCause::CpuElsewhere {
            percent,
            program_percent,
            ..
        },
    ] = other[..]
    else {
        panic!("{other:?}")
    };
    assert_eq!((percent, program_percent), (88.0, 80.0));

    // 机器闲着却轮不到跑：被限了 CPU。 / Kept off an idle machine: a CPU limit.
    let limited = judge(&evidence, Some(&load(20.0, 12.0, None)));
    assert_eq!(limited, [LagCause::Starved]);

    // 整机满了，是服务端自己在生成地形。 / The machine is full of our own terrain generation.
    evidence.generating = 400;
    let own = judge(&evidence, Some(&load(100.0, 95.0, None)));
    assert_eq!(own, [LagCause::Generating { chunks: 400 }]);

    evidence.generating = 0;
    evidence.health.disk = Some(SlowDisk {
        ms: 300.0,
        waiting: 5,
    });
    let disk = judge(&evidence, Some(&load(20.0, 12.0, None)));
    assert_eq!(disk, [LagCause::DiskSlow]);
}

/// 插件在回调里等数据库：线程没在跑，机器却没有错。
/// A plugin waiting for a database in its callback: the thread is idle, but not the machine's fault.
#[test]
fn a_plugin_that_waits_is_blamed_instead_of_the_machine() {
    let mut evidence = crowded();
    evidence.on_cpu = Some(0.1);
    evidence.costs = vec![(LagCost::Plugins, 110.0), (LagCost::Entities, 8.0)];
    let quiet = load(20.0, 12.0, None);
    let some = LagCause::Work {
        cost: LagCost::Plugins,
    };
    assert_eq!(judge(&evidence, Some(&quiet)), [some]);
    evidence.plugins = vec![Named {
        name: "shop".to_owned(),
        ms: 110.0,
    }];
    let shop = LagCause::Plugin {
        name: "shop".to_owned(),
    };
    assert_eq!(judge(&evidence, Some(&quiet)), [shop]);

    // 插件只占一小块，别的活也跑不动：还是机器。 / A small part of it: still the machine.
    evidence.costs = vec![(LagCost::Entities, 90.0), (LagCost::Plugins, 20.0)];
    evidence.plugins[0].ms = 20.0;
    assert_eq!(judge(&evidence, Some(&quiet)), [LagCause::Starved]);
}

#[test]
fn an_idle_server_that_runs_late_never_blames_its_work() {
    let mut evidence = crowded();
    evidence.place = LagPlace::Process;
    evidence.costs = vec![(LagCost::Entities, 2.0)];
    assert_eq!(judge(&evidence, None), [LagCause::Starved]);
}

#[test]
fn more_areas_than_threads_is_a_queue_and_not_a_cpu_limit() {
    let mut evidence = crowded();
    evidence.costs = vec![(LagCost::Queue, 80.0), (LagCost::Entities, 40.0)];
    let causes = judge(&evidence, Some(&load(100.0, 98.0, None)));
    assert_eq!(
        causes,
        [LagCause::Work {
            cost: LagCost::Queue
        }]
    );
}

#[test]
fn plugins_and_functions_are_named_once_they_take_a_good_part() {
    let mut evidence = crowded();
    evidence.plugins = vec![Named {
        name: "shop".to_owned(),
        ms: 50.0,
    }];
    let shop = LagCause::Plugin {
        name: "shop".to_owned(),
    };
    assert_eq!(judge(&evidence, None), [shop]);
    evidence.plugins[0].ms = 10.0;
    assert!(matches!(
        judge(&evidence, None)[..],
        [LagCause::Work { .. }]
    ));

    evidence.costs = vec![(LagCost::Functions, 60.0), (LagCost::Entities, 50.0)];
    evidence.functions = vec![Named {
        name: "arena:loop".to_owned(),
        ms: 55.0,
    }];
    assert_eq!(
        judge(&evidence, None),
        [LagCause::Function {
            name: Some("arena:loop".to_owned())
        }]
    );
}

#[test]
fn the_report_keeps_the_last_spell_and_the_log_stays_short() {
    let latest = Latest::default();
    let mut desk = Desk::new(latest.clone());
    let logged = |desk: &Desk| desk.logged.as_ref().map(|(when, _)| *when);
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    desk.take(LagEvent::Calm(Health::default()), at(0));
    assert!(latest.snapshot().unwrap().now.is_none());

    desk.slow(crowded(), None, at(10));
    assert_eq!(logged(&desk), Some(at(10)));
    let since = desk.report.now.as_ref().unwrap().since_ms;
    desk.slow(crowded(), None, at(15));
    assert_eq!(logged(&desk), Some(at(10)), "一分钟内不重复");
    desk.slow(crowded(), None, at(70));
    assert_eq!(logged(&desk), Some(at(70)));
    // 点得出插件的名字了：不等满一分钟。 / Now the plugin has a name: do not wait the minute out.
    let mut named = crowded();
    named.plugins = vec![Named {
        name: "shop".to_owned(),
        ms: 90.0,
    }];
    desk.slow(named.clone(), None, at(75));
    assert_eq!(logged(&desk), Some(at(70)));
    desk.slow(named, None, at(86));
    assert_eq!(logged(&desk), Some(at(86)));
    let now = desk.report.now.clone().unwrap();
    assert_eq!(now.since_ms, since, "还是同一段");
    assert!(
        (now.tps - 1000.0 / 120.0).abs() < 1e-9,
        "按这一片自己的刻长算"
    );

    desk.take(LagEvent::Calm(Health::default()), at(90));
    let report = latest.snapshot().unwrap();
    assert!(report.now.is_none());
    assert!(report.last.as_ref().unwrap().until_ms.is_some());
    // 刚说过恢复又卡：先不写。 / Lagging again right after saying it was over: hold the line.
    desk.slow(crowded(), None, at(100));
    assert_eq!(logged(&desk), None);
}

/// 报着的岛并进别的岛：报告跟过去，别的岛合并和它无关。
/// The report follows its island into another one and ignores the merges of others.
#[test]
fn the_report_follows_a_merged_island() {
    let latest = Latest::default();
    let mut desk = Desk::new(latest.clone());
    let now = Instant::now();
    let merged = |from, into| LagEvent::Merged {
        from,
        into,
        place: area(&["Steve", "Alex"]),
    };
    desk.take(merged(3, 1), now);
    desk.take(LagEvent::Slow(Box::new(crowded())), now);
    let reported = || latest.snapshot().unwrap().now.clone().unwrap();
    desk.take(merged(4, 1), now);
    assert_eq!(reported().island, Some(3));
    let since = reported().since_ms;
    desk.take(merged(3, 1), now);
    let detail = reported();
    assert_eq!((detail.island, detail.since_ms), (Some(1), since));
    assert_eq!(detail.place, area(&["Steve", "Alex"]));
}

#[test]
fn the_line_reads_as_a_sentence() {
    let mut desk = Desk::new(Latest::default());
    desk.slow(crowded(), None, Instant::now());
    let mut detail = desk.report.now.clone().unwrap();
    assert_eq!(
        describe(&detail, None),
        "Lagging: the area of Steve in minecraft:overworld runs at 8.3 of 20 ticks per second. \
         Cause: mobs and other entities. Time goes to: mobs and other entities 83%, \
         redstone and other block updates 10%. Heaviest spot: 100 64 -30 in minecraft:overworld, \
         about 96 ms per tick, 812 entities (cow x790, item x22), near Steve"
    );
    detail.place = LagPlace::Process;
    detail.causes = vec![LagCause::CpuElsewhere {
        percent: 88.2,
        program: Some("ffmpeg".to_owned()),
        program_percent: 79.6,
    }];
    assert_eq!(
        describe(&detail, None),
        "Lagging: the whole server runs at 8.3 of 20 ticks per second. \
         Cause: other programs use 88% of this machine's CPU (ffmpeg 80%)"
    );
}

/// 面板照这些名字读，改名会让界面空白。 / The panel reads these names; renaming blanks it.
#[test]
fn the_panel_gets_stable_names() {
    let mut desk = Desk::new(Latest::default());
    let mut evidence = crowded();
    evidence.health.laggy = vec![("Far".to_owned(), 420)];
    evidence.health.online = 2;
    desk.slow(evidence, Some(load(50.0, 20.0, None)), Instant::now());
    let json = serde_json::to_value(&desk.report).unwrap();
    let now = &json["now"];
    assert_eq!(now["causes"][0]["kind"], "work");
    assert_eq!(now["causes"][0]["cost"], "entities");
    assert_eq!(now["place"]["kind"], "area");
    assert_eq!(now["place"]["playerCount"], 1);
    assert_eq!(now["costs"][0]["kind"], "entities");
    assert_eq!(now["spots"][0]["kinds"][0]["id"], "minecraft:cow");
    assert_eq!(now["targetTps"], 20.0);
    assert_eq!(json["laggy"][0]["ms"], 420);
}

#[test]
fn the_meter_sees_a_busy_process_by_name() {
    let mut meter = Meter::new().expect("测试机器上应该读得到系统信息");
    let busy = Instant::now();
    let mut spin = 0_u64;
    while busy.elapsed() < Duration::from_millis(500) {
        spin = std::hint::black_box(spin.wrapping_add(1));
    }
    let load = meter.read();
    assert!(load.server > 0.0, "{load:?}");
    assert!((0.0..=100.5).contains(&load.system), "{load:?}");
}
