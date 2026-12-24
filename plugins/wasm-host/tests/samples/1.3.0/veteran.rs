//! 用已发布的 1.3 SDK（v0.1.0-beta.2）编的组件，`veteran.wasm` 就是它的产物，原样留着：以后的宿主
//! 都要能装、能跑。重新编要用那一版的 SDK，不要用现在的。
//!
//! A component built with the released 1.3 SDK (v0.1.0-beta.2). `veteran.wasm` is what it produced
//! and stays as it is: every later host must load and run it. Rebuilding takes that SDK, not the
//! current one.
use bamboo_wasm::{
    ArgumentKind, Arguments, CommandNode, CommandScope, DataTarget, Event, EventData, IslandLocal,
    Location, Manifest, PersistentKey, Plugin, Registrar, Status, SuggestionRequest, Suggestions,
    abi, api, kind, priority,
};

const VISITS: PersistentKey<i64> = PersistentKey::new("visits");
const SEEN: IslandLocal<u64> = IslandLocal::new(0);

struct Veteran {
    limit: i64,
}

impl Plugin for Veteran {
    const MANIFEST: Manifest = Manifest::new("veteran", "1.0.0").name("Veteran");

    fn load(config: &str, r: &Registrar) -> Result<Self, Status> {
        for kind in [
            kind::PLAYER_CHAT,
            kind::PLAYER_TELEPORT,
            kind::CONTAINER_OPEN,
            kind::CONTAINER_CLOSE,
            kind::PLAYER_DEATH,
            kind::USE_ENTITY,
            kind::PLAYER_TRADE,
        ] {
            r.event(kind, priority::NORMAL, false, 5)?;
        }
        r.command("veteran", 0, 1)?;
        let node = |parent, name, kind| CommandNode {
            parent,
            name,
            kind,
            level: 0,
            execute: None,
            suggest: None,
        };
        r.command_tree(
            CommandScope::Sender,
            &[
                node(None, "vet", ArgumentKind::Literal),
                CommandNode {
                    execute: Some(2),
                    suggest: Some(3),
                    ..node(Some(0), "word", ArgumentKind::Word)
                },
            ],
        )?;
        Ok(Self {
            limit: config.trim().parse().unwrap_or(0),
        })
    }

    fn on_event(&mut self, event: &mut Event, user: u64) -> Result<(), Status> {
        let player = event.player;
        let text = match &event.data {
            EventData::PlayerChat(e) if e.text == "quiet" => {
                event.set_cancelled(true);
                "shh".to_owned()
            }
            EventData::PlayerTeleport(e) => format!("teleport {} {user}", e.to.x - e.from.x),
            EventData::ContainerOpen(e) => format!("open {}", e.menu_type),
            EventData::ContainerClose(e) => format!("close {}", e.container > 0),
            _ => return Ok(()),
        };
        api::message(player, &text)
    }

    fn on_command(&mut self, player: u64, args: &str, _: u64) -> Result<(), Status> {
        let me = api::player(player)?;
        match args {
            "visit" => {
                let target = DataTarget::player(player);
                let visits = VISITS.get(target)?.unwrap_or(self.limit) + 1;
                VISITS.set(target, &visits)?;
                SEEN.set(&(SEEN.get()? + 1))?;
                api::message(player, &format!("visit {visits} {}", SEEN.get()?))
            }
            "hop" => {
                let to = Location {
                    dimension: me.dimension,
                    x: me.x + 2.0,
                    y: me.y,
                    z: me.z,
                };
                api::request_teleport(player, to, 0.0, 0.0, 41)
            }
            "chest" => {
                let slots = [None; 9];
                api::open_chest(player, "Old chest", &slots, 8).map(|_| ())
            }
            "ticket" => {
                let (x, z) = (me.x as i32 >> 4, me.z as i32 >> 4);
                let ticket = api::acquire_chunk_ticket(me.dimension, x, z)?;
                api::release_chunk_ticket(ticket)?;
                let again = api::release_chunk_ticket(ticket);
                api::message(
                    player,
                    &format!("ticket {}", again == Err(Status::NOT_FOUND)),
                )
            }
            "rays" => {
                // 1.3 的宿主第 65 次查询拒绝。 / The 65th query of a callback is refused.
                let area = abi::Area {
                    dimension: me.dimension,
                    min: abi::BlockPos { x: 0, y: -64, z: 0 },
                    max: abi::BlockPos { x: 1, y: -63, z: 1 },
                };
                let count = (0..70)
                    .take_while(|_| api::players_in(area) != Err(Status::REFUSED))
                    .count();
                api::message(player, &format!("rays {count}"))
            }
            _ => Err(Status::INVALID),
        }
    }

    fn on_parsed_command(&mut self, player: u64, a: Arguments<'_>, _: u64) -> Result<(), Status> {
        api::message(player, &format!("word {}", a.text("word").unwrap_or("?")))
    }

    fn on_suggestion(
        &mut self,
        _: &SuggestionRequest,
        out: &mut Suggestions,
        _: u64,
    ) -> Result<(), Status> {
        out.add("veteran")
    }

    fn on_task(&mut self, player: u64, user: u64) -> Result<(), Status> {
        api::message(player, &format!("task {user}"))
    }
}

bamboo_wasm::export!(Veteran);
