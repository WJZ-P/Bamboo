//! 1.4 里管理服务器的那些：拒绝登录、隐身、改聊天、运行命令、权限检查，每样一个用例，单岛和两座岛
//! 各跑一次。
//! The 1.4 calls for running a server: denying logins, hiding, editing chat, running commands and
//! permission checks, one test each on one island and on two.
use bamboo_plugin_test::{Click, Face, Mode, Player, SignSide, World};
use bamboo_wasm_host_tests::{Plugins, guest_stats, logs, one_world};

const MODES: [Mode; 2] = [Mode::Lockstep, Mode::ParallelIslands(2)];

/// 在每种模式下开一个装着 `guest` 的世界。 / A world with `guest` in each mode.
fn each(guest: &str, test: impl Fn(&mut World)) {
    let _turn = one_world();
    logs();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins.guest(guest, None);
        let mut world = plugins.world(mode);
        test(&mut world);
        let stats = guest_stats(&world, guest);
        assert_eq!(
            (&stats["state"], &stats["faults"]),
            (&"enabled".into(), &0.into()),
            "{mode:?} {stats} {:?}",
            logs()
        );
    }
}

/// 执行一条命令，返回聊天栏里多出来的行。 / Run a command and return the new chat lines.
fn say(w: &mut World, who: Player, command: &str) -> Vec<String> {
    w.lines(who);
    assert!(w.command(who, command), "{command}");
    w.tick(3);
    w.lines(who)
}

#[test]
fn logins_are_denied_and_let_through() {
    each("warden", |w| {
        w.console("ban Vip");
        w.console("ban Eve");
        w.console("ban Rogue");
        let denied = |w: &mut World, name: &str| w.try_login(name).expect_err(name);
        assert_eq!(w.try_login("Alice"), Ok(()));
        // 登录前就拒，查出错的那次也不放行。 / Turned away early; a failed check lets nobody in.
        assert!(denied(w, "Griefer").contains("Go away"));
        assert!(denied(w, "Broken").contains("wasm.warden"));
        // 原版放行的拒掉，纯文字和组件两种写法。 / Allowed by vanilla, refused in both forms.
        assert_eq!(denied(w, "Mallory"), "Not today");
        assert!(denied(w, "Trudy").contains("Go away"));
        // 原版拒掉的：没意见就还是原版的话，放行的真的进得来。
        // Refused by vanilla: it keeps its words without an opinion, and one let through gets in.
        assert!(denied(w, "Eve").contains("banned"));
        // 查出错的谁也不放行，监听器说过放行也一样。
        // A failed check lets nobody in, whatever the listener said before failing.
        assert!(denied(w, "Shaky").contains("wasm.warden"));
        denied(w, "Rogue");
        assert_eq!(w.try_login("Vip"), Ok(()));
        w.join_with("Vip", |join| join).unwrap();
        w.tick(2);
    });
}

#[test]
fn hidden_players_are_gone_until_they_show_themselves() {
    each("warden", |w| {
        let alice = w.join("Alice").unwrap();
        let bob = w.join_with("Bob", |join| join.beside(alice)).unwrap();
        let carol = w.join("Carol").unwrap();
        w.tick(10);
        let listed = |w: &World, who| w.listed(who).contains(&"Alice".to_owned());
        assert!(w.sees(bob, alice) && listed(w, bob) && listed(w, carol));
        assert_eq!(say(w, alice, "warden hide 15"), ["done"]);
        w.tick(5);
        assert!(!w.sees(bob, alice) && w.sees(alice, bob));
        assert!(!listed(w, bob) && !listed(w, carol) && listed(w, alice));
        // 管理员看得见。 / Staff see him.
        assert_eq!(say(w, bob, "warden sees 1"), ["done"]);
        w.tick(5);
        assert!(w.sees(bob, alice) && listed(w, bob) && !listed(w, carol));
        assert_eq!(say(w, alice, "warden hide 0"), ["done"]);
        w.tick(5);
        assert!(w.sees(bob, alice) && listed(w, carol));

        // 名牌合成一个队伍发给别人，撤掉就没了。 / A name tag reaches others as a team and goes again.
        let tagged = |w: &mut World| {
            w.received(carol);
            move |w: &mut World| {
                w.tick(5);
                format!("{:?}", w.received(carol))
            }
        };
        let after = tagged(w);
        assert_eq!(say(w, alice, "warden tag"), ["done"]);
        let packets = after(w);
        let team = bamboo_plugin_test::packets::SET_PLAYER_TEAM;
        assert!(packets.contains(&format!("Raw {{ id: {team}")), "{packets}");
        let after = tagged(w);
        assert_eq!(say(w, alice, "warden untag"), ["done"]);
        let packets = after(w);
        assert!(packets.contains(&format!("Raw {{ id: {team}")), "{packets}");
    });
}

#[test]
fn chat_announcements_and_signs_are_rewritten() {
    each("warden", |w| {
        let alice = w.join("Alice").unwrap();
        let bob = w.join("Bob").unwrap();
        w.tick(5);
        let heard = |w: &mut World, text: &str| {
            w.lines(alice);
            w.lines(bob);
            assert!(w.chat(alice, text));
            w.tick(3);
            (w.lines(alice), w.lines(bob))
        };
        let both = |line: &str| (vec![line.to_owned()], vec![line.to_owned()]);
        assert_eq!(heard(w, "hello"), both("<Alice> hello"));
        // 自己总收得到。 / The speaker always hears himself.
        let (own, others) = heard(w, "psst");
        assert_eq!((own.len(), others.len()), (1, 0), "{own:?} {others:?}");
        assert_eq!(heard(w, "shout"), both("<Alice> SHOUT"));
        assert_eq!(heard(w, "oops"), both("<Alice> oops"));

        w.join("Star").unwrap();
        w.join("Muted").unwrap();
        w.tick(5);
        let lines = w.lines(bob);
        assert_eq!(lines, ["a star arrives"]);

        let [x, y, z] = w.position(alice).unwrap().map(|v| v.floor() as i32);
        let sign = [x + 1, y, z];
        assert!(w.set_block(sign, "minecraft:oak_sign"));
        assert!(w.click_block(alice, sign, Face::Up, Click::Right));
        w.tick(2);
        assert!(w.submit_sign(alice, sign, SignSide::Front, ["a", "b", "c", "d"]));
        w.tick(2);
        let text = w.block_entity(sign).unwrap()["front_text"]["messages"].to_string();
        for part in ["for", "sale", "$5"] {
            assert!(text.contains(part), "{text}");
        }
    });
}

#[test]
fn commands_answer_and_run_for_others() {
    each("warden", |w| {
        let alice = w.join("Alice").unwrap();
        let bob = w.join("Bob").unwrap();
        w.tick(5);
        assert_eq!(say(w, alice, "warden who"), ["kind 1 player true level 0"]);
        assert!(w.lines(bob).iter().all(|line| !line.contains("kind")));
        // 测试世界的控制台要拿回话，算远程控制台；回话不是全服广播。
        // The test world's console collects answers and so counts as a remote one; an answer is
        // no broadcast.
        let answer = w.console("warden who");
        assert!(answer.contains("kind 3 player false level 4"), "{answer}");
        assert!(w.lines(bob).is_empty());
        // 短名归插件，原版的还叫得到。 / The short name is the plugin's, the vanilla one remains.
        assert_eq!(say(w, bob, "list"), ["our own list"]);
        let vanilla = say(w, bob, "minecraft:list");
        assert!(vanilla[0].contains("Alice"), "{vanilla:?}");

        // 以控制台的身份给别的岛上的人东西，结果值从任务里来。
        // As the console, giving to someone on another island; the result comes back in a task.
        assert!(w.command(alice, "warden run 4 give Bob minecraft:apple 3"));
        w.expect_line(alice, "ran 1");
        assert_eq!(w.inventory_slot(bob, 0).unwrap().count, 3);
        // 用自己的身份、等级不够就没做成。 / As herself without the level it fails.
        assert!(w.command(alice, "warden as 0 give Bob minecraft:apple 3"));
        w.expect_line(alice, "ran 0");
        assert!(w.command(alice, "warden as 2 give Bob minecraft:apple 1"));
        w.expect_line(alice, "ran 1");
        assert_eq!(w.inventory_slot(bob, 0).unwrap().count, 4);
        w.lines(alice);
        say(w, alice, "warden quietly give Bob minecraft:apple 1");
        w.tick(3);
        assert!(!w.heard(alice, "ran"));
        assert_eq!(w.inventory_slot(bob, 0).unwrap().count, 5);
        assert_eq!(guest_stats(w, "warden")["pending_tasks"], 0);

        // 对话框的自定义点击回到自己手里。 / Custom clicks of a dialog come back.
        say(w, alice, "warden ask");
        w.click_dialog(alice, "This", &[]);
        w.expect_line(alice, "picked wasm.warden:pick true");

        let why = say(w, alice, "warden why").concat();
        let [native, own, later]: [&str; 3] =
            why.split(" | ").collect::<Vec<_>>().try_into().unwrap();
        assert!(native.starts_with("reply returned INVALID: "), "{native}");
        assert_eq!(
            own,
            "the component host refused: more than 64 queries in one callback"
        );
        assert!(
            later.starts_with("set_hidden returned INVALID: "),
            "{later}"
        );
    });
}

/// 组件写的提供者也管原版命令；没有意见的照原来的等级。
/// A provider written as a component governs vanilla commands too; without an opinion the usual
/// level decides.
#[test]
fn a_component_decides_who_may_use_vanilla_commands() {
    each("warden", |w| {
        let alice = w.join("Alice").unwrap();
        let bob = w.join("Bob").unwrap();
        w.op(bob, 4);
        w.tick(5);
        assert_eq!(
            say(w, alice, "warden nodes"),
            ["minecraft.command.time 2 true"]
        );
        let sets = |w: &mut World, who| {
            let lines = say(w, who, "time set 1000");
            lines
                .iter()
                .any(|line| line.starts_with("Set minecraft:overworld to 1000"))
        };
        let gives = |w: &mut World, who| {
            let lines = say(w, who, "give @s minecraft:stick 1");
            lines.iter().any(|line| line.contains("Gave"))
        };
        // 提供者说不行，等级够也不行；没提到的照旧。
        // Denied whatever the level; what it does not mention stays as it was.
        assert!(!sets(w, alice) && !sets(w, bob));
        assert!(!gives(w, alice) && gives(w, bob));
        assert_eq!(say(w, alice, "warden grant"), ["done"]);
        assert!(sets(w, alice) && !sets(w, bob));
        assert_eq!(say(w, alice, "warden revoke"), ["done"]);
        assert!(!sets(w, alice));
    });
}

/// 1.3 的提供者答不出「没有意见」，不能因此把原版命令全关掉。
/// A provider of 1.3 cannot abstain, which must not switch every vanilla command off.
#[test]
fn an_older_provider_leaves_vanilla_commands_alone() {
    let _turn = one_world();
    for mode in MODES {
        let plugins = Plugins::new();
        plugins.sample("1.3.0", "keeper", "");
        let mut w = plugins.world(mode);
        let alice = w.join("Alice").unwrap();
        w.op(alice, 4);
        w.tick(5);
        let lines = say(&mut w, alice, "time set 1000");
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("Set minecraft:overworld to 1000")),
            "{lines:?}"
        );
        assert_eq!(say(&mut w, alice, "keeper"), ["yes true no false"]);
    }
}
