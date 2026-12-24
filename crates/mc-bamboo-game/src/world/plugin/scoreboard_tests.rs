use super::{super::tests::Harness, *};
use bamboo_plugin::{Api, Plugin, Registrar, ScoreboardEdit, Status, abi};
use mc_bamboo_data::packets::play::clientbound::{
    RESET_SCORE, SET_DISPLAY_OBJECTIVE, SET_OBJECTIVE, SET_PLAYER_TEAM, SET_SCORE, SYSTEM_CHAT,
    WAYPOINT,
};
use mc_bamboo_protocol::codec::Reader;

const COMMANDS: &[&str] = &[
    "scoreboard objectives add kills dummy",
    "scoreboard players set Bob kills 3",
    "scoreboard objectives setdisplay sidebar kills",
    "scoreboard objectives modify kills displayname {text:'Kills'}",
    "scoreboard players reset Bob kills",
    "scoreboard objectives setdisplay sidebar",
    "scoreboard objectives remove kills",
    "team add blue",
    "team join blue Bob",
    "team modify blue prefix {text:'[B] '}",
    "team modify blue suffix {text:'!'}",
    "team modify blue displayName {text:'Blue'}",
    "team modify blue color blue",
    "team modify blue friendlyFire false",
    "team modify blue nametagVisibility never",
    "team leave Bob",
    "team join blue Bob",
    "team modify blue collisionRule pushOtherTeams",
    "team modify blue seeFriendlyInvisibles false",
    "team remove blue",
];

struct ScorePlugin(Api);

impl Plugin for ScorePlugin {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.command("edits", 0, 0)?;
        Ok(Self(registrar.api()))
    }

    fn on_enable(&self) -> Status {
        assert_eq!(self.0.team_of("Bob"), Ok(None));
        Status::OK
    }

    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_command(&self, player: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
        let step = args.trim().parse().map_err(|_| Status::INVALID)?;
        self.0.run_on_player(self.0.player(player)?.uuid, 1, step)
    }

    fn on_task(&self, _: abi::Handle, step: u64) -> Result<(), Status> {
        use ScoreboardEdit::*;
        let edit = match step {
            0 => AddObjective("kills", "dummy", None),
            1 => SetScore("kills", "Bob", 3),
            2 => Display(1, Some("kills")),
            3 => ObjectiveTitle("kills", r#""Kills""#),
            4 => ResetScore("kills", "Bob"),
            5 => Display(1, None),
            6 => RemoveObjective("kills"),
            7 => AddTeam("blue", None),
            8 | 16 => Join("blue", "Bob"),
            9 => Prefix("blue", r#""[B] ""#),
            10 => Suffix("blue", r#""!""#),
            11 => TeamTitle("blue", r#""Blue""#),
            12 => Color("blue", Some(9)),
            13 => FriendlyFire("blue", false),
            14 => Visibility("blue", 1),
            15 => Leave("Bob"),
            17 => Collision("blue", 2),
            18 => SeeInvisible("blue", false),
            19 => RemoveTeam("blue"),
            _ => return Err(Status::INVALID),
        };
        self.0.edit_scoreboard(edit)?;
        assert_eq!(
            self.0.edit_scoreboard(Collision("blue", 4)),
            Err(Status::INVALID)
        );
        match step {
            0 => assert_eq!(self.0.objective("kills"), Err(Status::NOT_FOUND)),
            1 => {
                assert_eq!(self.0.objective("kills")?.criterion, "dummy");
                assert_eq!(self.0.score("kills", "Bob"), Err(Status::NOT_FOUND));
            }
            2 => {
                assert_eq!(self.0.score("kills", "Bob"), Ok(3));
                assert_eq!(self.0.score_display(1), Ok(None));
            }
            3 => assert_eq!(self.0.score_display(1), Ok(Some("kills".into()))),
            9 => {
                assert_eq!(self.0.team("blue")?.members, ["Bob"]);
                assert_eq!(self.0.team_of("Bob"), Ok(Some("blue".into())));
            }
            15 => {
                let team = self.0.team("blue")?;
                assert_eq!(team.title, "Blue");
                assert_eq!(team.prefix, "[B] ");
                assert_eq!(team.suffix, "!");
                assert_eq!(team.color, Some(9));
                assert!(!team.friendly_fire);
                assert_eq!(team.visibility, 1);
            }
            _ => {}
        }
        Ok(())
    }
}

mod lockstep {
    use super::ScorePlugin;
    bamboo_plugin::export_plugin!(ScorePlugin, static_when = test);
}
mod mixed {
    use super::ScorePlugin;
    bamboo_plugin::export_plugin!(ScorePlugin, static_when = test);
}

fn sequence(
    threads: usize,
    plugin: Option<*const abi::PluginDescriptor>,
) -> Vec<Vec<(i32, Vec<u8>)>> {
    let mut h = Harness::new_islands(2, threads);
    if let Some(descriptor) = plugin {
        if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let dir = super::super::datapack_tests::WorldDir::new("scoreboard-plugin");
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe { loader.register("board", dir.root(), descriptor).unwrap() };
        h.world.install_plugins(loader.freeze().unwrap(), true);
    }
    let alice = h.join_and_settle("Alice");
    let bob = h.join_and_settle("Bob");
    h.move_to(&bob, 640.5, 8.5);
    h.receive_all_chunks(&bob);
    for _ in 0..4 {
        h.tick();
    }
    assert_ne!(
        h.world.islands.island_of_player(alice.id),
        h.world.islands.island_of_player(bob.id)
    );
    let issuer = if plugin.is_some() { &bob } else { &alice };
    let player = h.player_region(issuer).players.get_mut(&issuer.id).unwrap();
    player.permission_level = 4;
    player.is_op = true;
    alice.take_frames();
    bob.take_frames();
    let mut sequence = Vec::new();
    for (step, command) in COMMANDS.iter().enumerate() {
        if plugin.is_some() {
            h.request(&bob, PlayRequest::unsigned_command(format!("edits {step}")));
            h.tick();
        } else {
            h.request(&alice, PlayRequest::unsigned_command(*command));
        }
        h.tick();
        let frames = alice.take_frames();
        let filtered: Vec<_> = frames
            .iter()
            .filter(|frame| {
                matches!(
                    frame.id,
                    RESET_SCORE
                        | SET_DISPLAY_OBJECTIVE
                        | SET_OBJECTIVE
                        | SET_PLAYER_TEAM
                        | SET_SCORE
                        | WAYPOINT
                        | SYSTEM_CHAT
                )
            })
            .collect();
        if (8..COMMANDS.len()).contains(&step) {
            let want = if plugin.is_some() {
                vec![SET_PLAYER_TEAM, WAYPOINT]
            } else {
                vec![SET_PLAYER_TEAM, WAYPOINT, SYSTEM_CHAT]
            };
            assert_eq!(
                filtered.iter().map(|frame| frame.id).collect::<Vec<_>>(),
                want,
                "{command}"
            );
            let mut reader = Reader::new(&filtered[1].body);
            assert_eq!(reader.varint().unwrap(), 0, "{command}");
            assert!(reader.bool().unwrap());
            assert_eq!(reader.uuid().unwrap(), bob.uuid);
        }
        sequence.push(
            filtered
                .into_iter()
                .filter(|frame| frame.id != SYSTEM_CHAT)
                .map(|frame| (frame.id, frame.body.clone()))
                .collect(),
        );
        bob.take_frames();
        if step == 1 {
            assert_eq!(
                h.world
                    .master
                    .global
                    .scoreboard()
                    .score_value("Bob", "kills"),
                Some(3)
            );
        }
        let board = h.world.master.global.scoreboard();
        if step == 14 {
            assert!(board.team_exists("blue"));
        }
        if step == 18 {
            assert_eq!(board.team_collision("blue"), Some(2));
            assert_eq!(board.team_flag("blue", false), Some(false));
        }
    }
    if threads != 0 && plugin.is_some() {
        for step in [7, 8] {
            h.request(&bob, PlayRequest::unsigned_command(format!("edits {step}")));
            h.tick();
            h.tick();
        }
        alice.take_frames();
        bob.take_frames();
        let remote = h.world.islands.island_of_player(bob.id).unwrap();
        h.world.stall_island(remote, 1, 2);
        h.request(&alice, PlayRequest::unsigned_command("edits 9"));
        h.tick();
        h.tick();
        assert!(!h.world.islands.is_parked(remote));
        assert!(alice.take_frames().iter().all(|f| f.id != SET_PLAYER_TEAM));
        let mut delivered = Vec::new();
        for _ in 0..3 {
            h.tick();
            delivered.extend(
                alice
                    .take_frames()
                    .into_iter()
                    .filter(|f| matches!(f.id, SET_PLAYER_TEAM | WAYPOINT)),
            );
        }
        assert_eq!(
            delivered.iter().map(|f| f.id).collect::<Vec<_>>(),
            [SET_PLAYER_TEAM, WAYPOINT]
        );
    }
    sequence
}

#[test]
fn scoreboard_commands_and_plugins_share_the_team_waypoint_sequence() {
    let expected = sequence(0, None);
    assert_eq!(sequence(0, Some(lockstep::bamboo_plugin_v1())), expected);
    assert_eq!(sequence(2, Some(mixed::bamboo_plugin_v1())), expected);
}
