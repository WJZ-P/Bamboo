use std::{collections::BTreeMap, sync::Mutex};

use bamboo_plugin::{
    Api, ArgumentKind, Arguments, CommandNode, CommandScope, Event, EventData, Logger, Plugin,
    Registrar, Status, SuggestionRequest, Suggestions, abi,
};

struct Warp {
    api: Api,
    logger: Logger,
    marks: Mutex<BTreeMap<String, abi::Location>>,
    ticket: Mutex<Option<abi::Handle>>,
}

const SET: u64 = 1;
const GO: u64 = 2;
const STATS: u64 = 3;
const ARRIVED: u64 = 4;

impl Plugin for Warp {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        let literal = |parent, name| CommandNode {
            parent,
            name,
            kind: ArgumentKind::Literal,
            level: 0,
            execute: None,
            suggest: None,
        };
        reg.command_tree(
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
        reg.monitor(abi::WORLD_SAVE, false, 0)?;
        Ok(Self {
            api: reg.api(),
            logger: reg.logger(),
            marks: Mutex::default(),
            ticket: Mutex::default(),
        })
    }

    fn on_enable(&self) -> Status {
        let result = (|| {
            *self.ticket.lock().unwrap() = Some(self.api.acquire_chunk_ticket(0, 32, 0)?);
            self.api.run_exclusive(20, STATS)
        })();
        result.err().unwrap_or(Status::OK)
    }

    fn on_disable(&self) -> Status {
        if let Some(ticket) = self.ticket.lock().unwrap().take() {
            return self
                .api
                .release_chunk_ticket(ticket)
                .err()
                .unwrap_or(Status::OK);
        }
        Status::OK
    }

    fn on_parsed_command(
        &self,
        who: abi::Handle,
        args: Arguments<'_>,
        user: u64,
    ) -> Result<(), Status> {
        if who == 0 {
            self.logger.log(abi::LOG_INFO, "Warp requires a player.");
            return Ok(());
        }
        let name = args.text("warp_name")?;
        if name.is_empty()
            || name.len() > 32
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return self
                .api
                .message(who, "Use 1–32 letters, digits, underscores or hyphens.");
        }
        if user == SET {
            let p = self.api.player(who)?;
            self.marks.lock().unwrap().insert(
                name.to_owned(),
                abi::Location {
                    dimension: p.dimension,
                    x: p.x,
                    y: p.y,
                    z: p.z,
                },
            );
            return self.api.message(who, "Saved warp.");
        }
        let destination = self.marks.lock().unwrap().get(name).copied();
        if let Some(destination) = destination {
            if self
                .api
                .request_teleport(who, destination, 0.0, 0.0, ARRIVED)
                .is_err()
            {
                self.api.message(who, "Could not start teleport.")?;
            }
        } else {
            self.api.message(who, "Unknown warp.")?;
        }
        Ok(())
    }

    fn on_suggestion(
        &self,
        request: SuggestionRequest<'_>,
        out: &mut Suggestions<'_>,
        _: u64,
    ) -> Result<(), Status> {
        let prefix = request.remaining.to_ascii_lowercase();
        for name in self
            .marks
            .lock()
            .unwrap()
            .keys()
            .filter(|name| name.to_ascii_lowercase().starts_with(&prefix))
            .take(1000)
        {
            out.add(name)?;
        }
        Ok(())
    }

    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::WorldSave(save) = event.data {
            self.logger.log(
                abi::LOG_INFO,
                &format!("Saving at tick {}.", save.game_tick),
            );
        }
        Ok(())
    }

    fn on_task(&self, player: abi::Handle, user: u64) -> Result<(), Status> {
        match user {
            STATS => {
                let stats = self.api.world_stats()?;
                self.logger.log(
                    abi::LOG_INFO,
                    &format!(
                        "{} players, {} entities, {} loaded chunks.",
                        stats.players, stats.entities, stats.chunks
                    ),
                );
            }
            ARRIVED => self.api.message(player, "Arrived at warp.")?,
            _ => {}
        }
        Ok(())
    }
}

bamboo_plugin::export_plugin!(Warp);
