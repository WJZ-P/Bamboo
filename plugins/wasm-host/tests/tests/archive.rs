//! 离线存档、方块变化、在后台读区块和重新生成，单岛和两座岛各跑一次。
//! Offline saves, block changes, reading chunks in the background and regenerating them, each on one
//! island and on two.
use bamboo_plugin_test::{Mode, Player, World};
use bamboo_wasm_host_tests::{Plugins, guest_stats, logs, one_world, run};

const MODES: [Mode; 2] = [Mode::Lockstep, Mode::ParallelIslands(2)];

fn each(test: impl Fn(&mut World)) {
    let _turn = one_world();
    logs();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins.guest("archive", None);
        test(&mut plugins.saved_world(mode));
    }
}

/// 进服，同一个名字就是同一个人。 / Join; the same name is the same person.
fn enter(w: &mut World, name: &str) -> Player {
    w.join_with(name, |join| join).unwrap()
}

/// 推进一刻。站着不动也要报落地，不然会当成浮空被踢。
/// Tick once, reporting the ground, or a player standing still is kicked for floating.
fn stand(w: &mut World, who: Player) {
    if let Some(at) = w.position(who) {
        w.move_player(who, at, true);
    }
    w.tick(1);
}

/// 发一条命令，等到一行以 `start` 开头的回话。 / Run a command and wait for an answer by its start.
fn ask(w: &mut World, who: Player, command: &str, start: &str) -> String {
    let mut seen = Vec::new();
    w.lines(who);
    assert!(w.command(who, &format!("archive {command}")), "{command}");
    for _ in 0..400 {
        stand(w, who);
        w.settle_background();
        seen.extend(w.lines(who));
        if let Some(line) = seen.iter().find(|line| line.starts_with(start)) {
            let line = line.clone();
            // 命令发得太快会被踢。 / Commands in quick succession get a player kicked.
            (0..18).for_each(|_| stand(w, who));
            return line;
        }
    }
    panic!("`{command}` brought no `{start}`: {seen:?} {:?}", logs());
}

fn stat(w: &World, name: &str) -> u64 {
    guest_stats(w, "archive")[name].as_u64().unwrap()
}

fn diamonds(w: &World, who: Player) -> i32 {
    let stacks = w.inventory(who).into_values();
    let held = stacks.filter(|stack| stack.name == "minecraft:diamond");
    held.map(|stack| stack.count).sum()
}

fn away(w: &mut World, name: &str) {
    let who = enter(w, name);
    w.tick(5);
    w.leave(who);
    w.tick(5);
}

#[test]
fn an_offline_save_is_edited_and_found_at_the_next_join() {
    each(|w| {
        let alice = enter(w, "Alice");
        away(w, "Bob");
        assert_eq!(ask(w, alice, "give Bob", "holds"), "holds 1 1");
        assert_eq!(ask(w, alice, "give Bob", "holds"), "holds 2 2");
        assert_eq!(ask(w, alice, "move Bob", "holds"), "holds 2 2");
        // 没来过的人。 / Someone who never played.
        assert_eq!(ask(w, alice, "give Nobody", "retired"), "retired 6");
        // 丢掉这次改的。 / Drop what was changed.
        assert_eq!(ask(w, alice, "keep Bob", "open"), "open 3 3");
        assert_eq!(stat(w, "open_saves"), 1);
        // 10 是 BUSY。 / 10 is BUSY.
        assert_eq!(ask(w, alice, "give Bob", "not"), "not opened 10");
        assert_eq!(ask(w, alice, "drop", "dropped"), "dropped");
        assert_eq!((stat(w, "open_saves"), stat(w, "faults")), (0, 0));

        let bob = enter(w, "Bob");
        w.tick(5);
        assert_eq!(diamonds(w, bob), 2);
        // 打开在线的人，指的就是他。 / Opening someone online means them.
        assert_eq!(ask(w, alice, "count Bob", "holds"), "holds 2 2");
        let at = w.position(bob).unwrap();
        assert_eq!((at[0], at[2]), (100.5, 100.5));

        // 开着的时候他进来了，改过的归他，句柄换成在线的他。
        // He joins while it is open: he gets the changes and the handle turns into him.
        w.leave(bob);
        w.tick(5);
        assert_eq!(ask(w, alice, "keep Bob", "open"), "open 3 3");
        let bob = enter(w, "Bob");
        w.tick(5);
        assert_eq!(diamonds(w, bob), 3);
        assert_eq!(ask(w, alice, "drop", "dropped"), "dropped");
        assert_eq!((diamonds(w, bob), stat(w, "open_saves")), (3, 0));
    });
}

/// 只有出事的实例知道的存档由宿主存好关掉：改过的不丢，别人又打得开。停用时也一样。
/// A save only the failed instance knew is kept and closed by the host: changes stay and others can
/// open it again. The same when the component is disabled.
#[test]
fn a_save_left_open_by_a_lost_instance_is_kept_and_closed() {
    each(|w| {
        let alice = enter(w, "Alice");
        away(w, "Bob");
        assert_eq!(ask(w, alice, "keep Bob", "open"), "open 1 1");
        assert_eq!(ask(w, alice, "more", "now"), "now 2 2");
        run(w, alice, "archive panic");
        assert_eq!((stat(w, "open_saves"), stat(w, "faults")), (0, 1));
        assert_eq!(ask(w, alice, "count Bob", "holds"), "holds 2 2");

        // 刚拿到句柄、还没来得及记下就出错。 / It fails right where the handle arrives.
        assert!(w.command(alice, "archive trap Bob"));
        w.wait_until("the save to arrive", 200, |w| stat(w, "faults") == 2);
        w.tick(5);
        assert_eq!(stat(w, "open_saves"), 0);
        assert_eq!(ask(w, alice, "count Bob", "holds"), "holds 3 3");

        // 在后台线程上出错，那里关不了存档，下一次叫到组件时关。
        // It fails on a background thread, where no save can be closed; the next callback does it.
        assert_eq!(ask(w, alice, "keep Bob", "open"), "open 4 4");
        assert!(w.command(alice, "archive read 0 0 0 13"));
        w.wait_until("the chunk to arrive", 200, |w| stat(w, "faults") == 3);
        assert_eq!(stat(w, "open_saves"), 1);
        assert_eq!(ask(w, alice, "count Bob", "holds"), "holds 4 4");
        assert_eq!(stat(w, "open_saves"), 0);

        assert_eq!(ask(w, alice, "keep Bob", "open"), "open 5 5");
        run(w, alice, "archive quit");
        assert_eq!(guest_stats(w, "archive")["state"], "disabled");
        assert_eq!(stat(w, "open_saves"), 0);
        w.tick(5);
        let bob = enter(w, "Bob");
        w.tick(5);
        assert_eq!(diamonds(w, bob), 5);
    });
}

/// 句柄只是个数，猜到别的组件的也用不了。
/// A handle is a mere number, but guessing another component's gets nowhere.
#[test]
fn another_component_cannot_use_an_open_save() {
    let _turn = one_world();
    logs();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins.guest("archive", None).guest("solo", None);
        let w = &mut plugins.saved_world(mode);
        let alice = enter(w, "Alice");
        away(w, "Bob");
        assert_eq!(ask(w, alice, "keep Bob", "open"), "open 1 1");
        let handle = ask(w, alice, "handle", "handle");
        let save = handle.strip_prefix("handle ").unwrap();
        // 4 是 NOT_FOUND。 / 4 is NOT_FOUND.
        let peeked = run(w, alice, &format!("solo peek {save}"));
        assert_eq!(peeked, ["peeked [4, 4, 4, 4]"]);
        assert_eq!(ask(w, alice, "more", "now"), "now 2 2");
        assert_eq!((stat(w, "open_saves"), stat(w, "faults")), (1, 0));
    }
}

#[test]
fn block_changes_name_the_cause_and_who_did_it() {
    each(|w| {
        let alice = enter(w, "Alice");
        w.op(alice, 4);
        w.tick(5);
        let [x, y, z] = w.position(alice).unwrap().map(|v| v.floor() as i32);
        let at = [x + 1, y, z];
        ask(w, alice, "changes", "");
        assert!(w.command(alice, &format!("setblock {} {y} {z} dirt", x + 1)));
        w.tick(3);
        assert!(w.break_block(alice, at));
        w.tick(3);
        let place = format!("{} {y} {z}", x + 1);
        assert_eq!(
            ask(w, alice, "changes", "1"),
            format!("11 true minecraft:dirt {place}; 1 true minecraft:air {place}")
        );
        // 换了实例照样收得到，停用以后不再叫它。
        // A new instance still receives them; once disabled the component is not called.
        run(w, alice, "archive panic");
        assert!(w.command(alice, &format!("setblock {} {y} {z} stone", x + 1)));
        w.tick(3);
        assert_eq!(
            ask(w, alice, "changes", "11"),
            format!("11 true minecraft:stone {place}")
        );
        run(w, alice, "archive quit");
        let calls = stat(w, "calls");
        assert!(w.break_block(alice, at));
        w.tick(3);
        assert_eq!((stat(w, "calls"), stat(w, "faults")), (calls, 1));
    });
}

#[test]
fn chunks_are_read_in_the_background_and_generated_anew() {
    each(|w| {
        let alice = enter(w, "Alice");
        w.tick(5);
        let [x, y, z] = w.position(alice).unwrap().map(|v| v.floor() as i32);
        let (cx, cz) = (x >> 4, z >> 4);
        let (gold, chest) = ([x, y + 3, z], [x + 1, y + 3, z]);
        assert!(w.set_block(gold, "minecraft:gold_block"));
        assert!(w.set_block(chest, "minecraft:chest"));
        let read = |w: &mut World, cx: i32, cz: i32, flags: u32, user: u64| {
            let start = if flags == 0 && user == 0 {
                "no chunk"
            } else {
                "chunk"
            };
            ask(w, alice, &format!("read {cx} {cz} {flags} {user}"), start)
        };
        let found = format!("gold [{x} {} {z}] chests 1 0", y + 3);
        let here = read(w, cx, cz, 0, 7);
        assert!(
            here.starts_with(&format!("chunk {cx} {cz} read 7 {found}")),
            "{here}"
        );
        assert!(here.ends_with("top true"), "{here}");
        // 没加载的，只有让它读盘、生成时才有。 / One not loaded needs disk or generation.
        let far = (cx + 400, cz + 400);
        assert_eq!(read(w, far.0, far.1, 0, 0), "no chunk");
        let made = read(w, far.0, far.1, 3, 8);
        let start = format!("chunk {} {} read 8 gold [] chests 0 0", far.0, far.1);
        assert!(made.starts_with(&start), "{made}");

        // 有人站着的丢不掉，没人的丢得掉。 / One with someone in it stays, an empty one goes.
        let discard = |w: &mut World, (cx, cz): (i32, i32), start: &str| {
            ask(w, alice, &format!("discard {cx} {cz}"), start)
        };
        assert_eq!(discard(w, (cx, cz), "retired"), "retired 3");
        assert_eq!(discard(w, far, "discarded"), "discarded");
        assert_eq!((stat(w, "faults"), stat(w, "pending_tasks")), (0, 0));
    });
}

/// 方块实体的数据超过 4 MiB 时，放不下的不交，组件不会因此出错。
/// Block entity data past 4 MiB is left out instead of breaking the component.
#[test]
fn a_chunk_too_large_for_a_component_is_handed_over_in_part() {
    each(|w| {
        let alice = enter(w, "Alice");
        w.tick(5);
        let [x, y, z] = w.position(alice).unwrap().map(|v| v.floor() as i32);
        let (cx, cz) = (x >> 4, z >> 4);
        for i in 0..9 {
            let at = [cx * 16 + 2 * (i % 5), y + 3, cz * 16 + 2 * (i / 5)];
            assert!(w.set_block(at, "minecraft:chest"));
            let [x, y, z] = at;
            ask(w, alice, &format!("stuff {x} {y} {z}"), "stuffed");
        }
        let line = ask(w, alice, &format!("read {cx} {cz} 0 1"), "chunk");
        assert!(line.contains("chests 8 1"), "{line}");
        assert_eq!(stat(w, "faults"), 0, "{:?}", logs());
    });
}
