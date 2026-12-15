//! 传送点命令，和原生示例 `warp` 行为相同。传送点存在内存里、由所有回调共用，所以清单
//! 声明只用一个实例。
//! Warp commands matching the native `warp`. The marks live in memory and are shared by
//! every callback, so the manifest asks for a single instance.
use bamboo_wasm::{
    ArgumentKind, Arguments, CommandNode, CommandScope, Event, EventData, Location, Manifest,
    Plugin, Registrar, Status, SuggestionRequest, Suggestions, api, kind, log,
};
use std::collections::BTreeMap;

struct Warp {
    marks: BTreeMap<String, Location>,
    ticket: Option<u64>,
}

const SET: u64 = 1;
const GO: u64 = 2;
const STATS: u64 = 3;
const ARRIVED: u64 = 4;

impl Plugin for Warp {
    const MANIFEST: Manifest = Manifest::new("warp", "1.0.0").name("Warp").single();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        let literal = |parent, name| CommandNode {
            parent,
            name,
            kind: ArgumentKind::Literal,
            level: 0,
            execute: None,
            suggest: None,
        };
        registrar.command_tree(
            CommandScope::Sender,
            &[
                literal(None, "warp"),
                literal(Some(0), "set"),
                CommandNode {
                    kind: ArgumentKind::Quoted,
                    execute: Some(SET),
                    ..literal(Some(1), "warp_name")
                },
                literal(Some(0), "go"),
                CommandNode {
                    kind: ArgumentKind::Quoted,
                    execute: Some(GO),
                    suggest: Some(GO),
                    ..literal(Some(3), "warp_name")
                },
            ],
        )?;
        registrar.monitor(kind::WORLD_SAVE, false, 0)?;
        Ok(Self {
            marks: BTreeMap::new(),
            ticket: None,
        })
    }

    fn enable(&mut self) -> Result<(), Status> {
        self.ticket = Some(api::acquire_chunk_ticket(0, 32, 0)?);
        api::run_exclusive(20, STATS)
    }

    fn disable(&mut self) -> Result<(), Status> {
        match self.ticket.take() {
            Some(ticket) => api::release_chunk_ticket(ticket),
            None => Ok(()),
        }
    }

    fn on_parsed_command(
        &mut self,
        who: u64,
        arguments: Arguments<'_>,
        user: u64,
    ) -> Result<(), Status> {
        if who == 0 {
            api::log(log::INFO, "Warp requires a player.");
            return Ok(());
        }
        let name = arguments.text("warp_name")?;
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return api::message(who, "Use 1–32 letters, digits, underscores or hyphens.");
        }
        if user == SET {
            let player = api::player(who)?;
            self.marks.insert(
                name.to_owned(),
                Location {
                    dimension: player.dimension,
                    x: player.x,
                    y: player.y,
                    z: player.z,
                },
            );
            return api::message(who, "Saved warp.");
        }
        match self.marks.get(name) {
            Some(destination) => {
                if api::request_teleport(who, *destination, 0.0, 0.0, ARRIVED).is_err() {
                    api::message(who, "Could not start teleport.")?;
                }
            }
            None => api::message(who, "Unknown warp.")?,
        }
        Ok(())
    }

    fn on_suggestion(
        &mut self,
        request: &SuggestionRequest,
        out: &mut Suggestions,
        _: u64,
    ) -> Result<(), Status> {
        let prefix = request.remaining.to_ascii_lowercase();
        for name in self
            .marks
            .keys()
            .filter(|name| name.to_ascii_lowercase().starts_with(&prefix))
            .take(1000)
        {
            out.add(name)?;
        }
        Ok(())
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        if let EventData::WorldSave(save) = &event.data {
            api::log(log::INFO, &format!("Saving at tick {}.", save.game_tick));
        }
        Ok(())
    }

    fn on_task(&mut self, player: u64, user: u64) -> Result<(), Status> {
        match user {
            STATS => {
                let stats = api::world_stats()?;
                api::log(
                    log::INFO,
                    &format!(
                        "{} players, {} entities, {} loaded chunks.",
                        stats.players, stats.entities, stats.chunks
                    ),
                );
            }
            ARRIVED => api::message(player, "Arrived at warp.")?,
            _ => {}
        }
        Ok(())
    }
}

bamboo_wasm::export!(Warp);
