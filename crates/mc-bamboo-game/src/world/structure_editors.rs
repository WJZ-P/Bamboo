//! 主控只为队首缺少的区块持票。岛间拆合不会改变操作所绑定的维度和方块坐标。
//! Hold chunk tickets for the head request. Island splits and joins preserve its dimension and block position.

use super::World;
use crate::{
    island::{Borrow, BorrowClass},
    structure_editor::{Area, DeferredCommand, Entry, Request, Task},
};
use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_world::{
    director::TicketOp,
    ticket::{FULL_CHUNK_LEVEL, TicketType},
};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct EditorTickets {
    scheduled: bool,
    held: Option<(DimId, Area)>,
    spread: Option<(DimId, BTreeSet<ChunkPos>)>,
}

impl World {
    pub(super) fn poll_structure_editors(&mut self) {
        if self.master.editor_tickets.scheduled
            || !self.master.global.packs.templates.editors.pending()
        {
            return;
        }
        self.master.editor_tickets.scheduled = true;
        self.run_or_hold(Box::new(|world| {
            world.master.editor_tickets.scheduled = false;
            world.resume_structure_editors();
        }));
    }

    fn editor_lease(&mut self, next: Option<(DimId, Area)>) {
        let prev = std::mem::replace(&mut self.master.editor_tickets.held, next);
        if prev == next {
            return;
        }
        let add = |pos| TicketOp::Add {
            ty: TicketType::StructureEditor,
            pos,
            level: FULL_CHUNK_LEVEL,
        };
        let remove = |pos| TicketOp::Remove {
            ty: TicketType::StructureEditor,
            pos,
            level: FULL_CHUNK_LEVEL,
        };
        if let (Some((dim, old)), Some((next_dim, new))) = (prev, next)
            && dim == next_dim
        {
            self.apply_ticket_ops_in(
                dim,
                new.chunks()
                    .filter(|p| !old.contains(*p))
                    .map(add)
                    .chain(old.chunks().filter(|p| !new.contains(*p)).map(remove)),
            );
            return;
        }
        if let Some((dim, area)) = prev {
            self.apply_ticket_ops_in(dim, area.chunks().map(remove));
        }
        if let Some((dim, area)) = next {
            self.apply_ticket_ops_in(dim, area.chunks().map(add));
        }
    }

    fn finish_editor_failure(&mut self, req: &Request) {
        if let Some(player) = req.player
            && let Some(owner) = self.islands.island_of_player(player)
        {
            let region = self.region_of(owner);
            if region.links.is_open(player) {
                req.failed(region);
            }
        }
        self.editor_lease(None);
    }

    // 不持有落点外接矩形。两个相距数万格的点也只需两张票。
    // Hold individual candidate chunks even for points thousands of blocks apart.
    fn spread_lease(&mut self, next: Option<(DimId, BTreeSet<ChunkPos>)>) {
        let prev = self.master.editor_tickets.spread.take();
        if let Some((dim, old)) = prev.as_ref() {
            self.apply_ticket_ops_in(
                *dim,
                old.iter()
                    .filter(|p| {
                        next.as_ref()
                            .is_none_or(|(d, set)| d != dim || !set.contains(*p))
                    })
                    .map(|&pos| TicketOp::Remove {
                        ty: TicketType::StructureEditor,
                        pos,
                        level: FULL_CHUNK_LEVEL,
                    }),
            );
        }
        if let Some((dim, new)) = &next {
            self.apply_ticket_ops_in(
                *dim,
                new.iter()
                    .copied()
                    .filter(|p| {
                        prev.as_ref()
                            .is_none_or(|(d, set)| d != dim || !set.contains(p))
                    })
                    .map(|pos| TicketOp::Add {
                        ty: TicketType::StructureEditor,
                        pos,
                        level: FULL_CHUNK_LEVEL,
                    }),
            );
        }
        self.master.editor_tickets.spread = next;
    }

    fn resume_command(&mut self, mut cmd: Box<DeferredCommand>) -> Option<Box<DeferredCommand>> {
        use crate::base_command_block::{self, Owner};
        use mc_bamboo_blocks::entity::EntityKind;
        let pos = cmd.origin;
        let owner = match &cmd.receiver {
            Some((Owner::Block(_), _)) => self
                .islands
                .island_of_chunk_in(cmd.dim, pos.chunk())
                .filter(|&island| {
                    self.islands
                        .get(island)
                        .is_some_and(|i| i.region.command_blocks.contains_key(&pos))
                }),
            Some((Owner::Minecart, _)) => self
                .islands
                .iter()
                .find(|i| {
                    i.region.dim == cmd.dim && i.region.entities.get(cmd.bound.id.0).is_some()
                })
                .map(|i| i.id),
            None if crate::command::console::is_console(cmd.bound.id) => {
                Some(mc_bamboo_world::director::HOME_REGION)
            }
            None => self
                .islands
                .island_of_player(cmd.bound.id)
                .filter(|&owner| {
                    self.islands.get(owner).is_some_and(|island| {
                        let region = &island.region;
                        region.links.is_open(cmd.bound.id)
                            && region.players.get(&cmd.bound.id).is_some_and(|p| {
                                p.permission_level >= mc_bamboo_command::permission::GAMEMASTERS
                            })
                    })
                }),
        };
        let owner = owner?;
        if let Task::Spread { plan, .. } = &cmd.task
            && !plan.chunks().all(|pos| {
                self.islands
                    .island_of_chunk_in(cmd.dim, pos)
                    .is_some_and(|id| self.islands.acks_handed_back(id))
            })
        {
            if self.master.editor_tickets.spread.is_none() {
                self.spread_lease(Some((cmd.dim, plan.chunks().collect())));
            }
            return Some(cmd);
        }
        let mut waiting = false;
        let heard = cmd.waiting.clone();
        crate::command::console::heard_by(heard, || {
            self.on_master_world(owner, Borrow::World(BorrowClass::Other), |global, world| {
                let mut run = |world: &mut crate::command::CommandWorld<'_>| {
                    world.with_dim(cmd.dim, |world| match &mut cmd.task {
                        Task::Place { parsed, .. } => crate::command::run_ready(
                            &mut crate::global_port::GlobalPort::Direct(global),
                            world,
                            cmd.bound.id,
                            &parsed.input,
                            parsed.clone(),
                        ),
                        Task::Spread {
                            plan,
                            line,
                            callbacks,
                        } => {
                            let Some(result) = plan.advance(world, cmd.bound.id) else {
                                waiting = true;
                                return;
                            };
                            match &result {
                                Ok(_) => base_command_block::record_success(cmd.bound.id),
                                Err(failure) if !callbacks.as_ref().is_some_and(|c| c.forked) => {
                                    crate::command::feedback::report(
                                        world,
                                        cmd.bound.id,
                                        line,
                                        failure,
                                    )
                                }
                                Err(_) => {}
                            }
                            if let Some(callbacks) = callbacks {
                                callbacks.finish(global, world, result.ok());
                            }
                        }
                    })
                };
                if let Some((receiver, track)) = cmd.receiver.clone() {
                    let block = matches!(receiver, Owner::Block(_));
                    let output = crate::command::feedback::with_silence(cmd.bound.silent, || {
                        base_command_block::capture(
                            cmd.bound.id,
                            receiver,
                            track,
                            cmd.bound.source,
                            || run(world),
                        )
                    });
                    if waiting {
                        return;
                    }
                    if block {
                        crate::command_block::finish_output(world, pos, output);
                    } else {
                        world.entities.with_mut(cmd.bound.id.0, |e| {
                            if let EntityKind::Minecart(cart) = &mut e.kind
                                && let Some(base) = &mut cart.command_block
                            {
                                crate::minecart_command::finish_output(base, output);
                            }
                        });
                    }
                } else {
                    cmd.bound.enter(|| run(world));
                }
            });
        });
        if waiting && let Task::Spread { plan, .. } = &cmd.task {
            self.spread_lease(Some((cmd.dim, plan.chunks().collect())));
            return Some(cmd);
        }
        None
    }

    fn resume_structure_editors(&mut self) {
        let templates = self.master.global.packs.templates.clone();
        while let Some(entry) = templates.editors.pop() {
            let mut req = match entry {
                Entry::Editor(req) => req,
                Entry::Command(cmd) => {
                    if let Task::Place { name, .. } = &cmd.task
                        && templates.wait_for_file(name)
                    {
                        templates.editors.put_back(Entry::Command(cmd));
                        break;
                    }
                    if let Some(cmd) = self.resume_command(cmd) {
                        templates.editors.put_back(Entry::Command(cmd));
                        break;
                    }
                    self.spread_lease(None);
                    continue;
                }
            };
            let Some(owner) = self.islands.island_of_chunk_in(req.dim, req.pos.chunk()) else {
                self.editor_lease(None);
                continue;
            };
            if let Some(player) = req.player {
                let present =
                    self.islands
                        .island_of_player(player)
                        .and_then(|id| self.islands.get(id))
                        .is_some_and(|island| {
                            island.region.dim == req.dim
                                && island.region.links.is_open(player)
                                && island.region.players.get(&player).is_some_and(|player| {
                                    crate::command_block::player_can_use(player)
                                })
                        });
                if !present {
                    self.editor_lease(None);
                    continue;
                }
            }
            let region = self.region_of(owner);
            if !req.valid(region) {
                if req.lost_target {
                    self.finish_editor_failure(&req);
                } else {
                    self.editor_lease(None);
                }
                continue;
            }
            let had_plan = req.plan.is_some();
            if !had_plan {
                req.prepare(region);
            }
            let Some(plan) = &req.plan else {
                let pin = Area::new(req.pos);
                let dim = req.dim;
                templates.editors.put_back(req);
                self.editor_lease(Some((dim, pin)));
                break;
            };
            let area = plan.area;
            let mut owners = BTreeSet::from([owner]);
            let ready = area.chunks().all(|pos| {
                self.islands
                    .island_of_chunk_in(req.dim, pos)
                    .is_some_and(|id| {
                        owners.insert(id);
                        self.islands.acks_handed_back(id)
                    })
            });
            if ready {
                if had_plan {
                    req.prepare(self.region_of(owner));
                    if req.plan.as_ref().is_none_or(|p| p.area != area) {
                        templates.editors.put_back(req);
                        continue;
                    }
                }
                self.on_master(
                    owner,
                    Borrow::Islands(owners, BorrowClass::Other),
                    |_, region| req.execute(region),
                );
                self.editor_lease(None);
            } else if self
                .master
                .host
                .get(req.dim)
                .is_none_or(|host| host.compute_failed() || host.io_failed())
            {
                self.finish_editor_failure(&req);
            } else {
                let dim = req.dim;
                templates.editors.put_back(req);
                self.editor_lease(Some((dim, area)));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        island::IslandDrive,
        region::block_entity_cell,
        world::tests::{Client, D6TempDir, Harness},
    };
    use mc_bamboo_blocks::archive::tag::int_or;
    use mc_bamboo_core::{BlockPos, ChunkPos};
    use mc_bamboo_data::blocks;
    use mc_bamboo_nbt::Tag;
    use mc_bamboo_protocol::packet::play::{
        GameMode, PlayRequest, StructureBlockUpdate, StructureMode, StructureUpdateType,
    };

    #[track_caller]
    fn until(h: &mut Harness, condition: impl Fn(&Harness) -> bool) {
        for _ in 0..600 {
            if condition(h) {
                return;
            }
            h.tick();
        }
        panic!("expected chunk delivery or editor completion");
    }
    fn loaded(h: &Harness, pos: ChunkPos) -> bool {
        h.world_region().chunks.is_loaded(pos)
    }
    fn setup() -> (Harness, Client, BlockPos) {
        join(Harness::new_loaded_with_drive(2, IslandDrive::Lockstep))
    }
    fn join(mut h: Harness) -> (Harness, Client, BlockPos) {
        let client = h.join("Builder");
        until(&mut h, |h| loaded(h, ChunkPos::new(2, 0)));
        let p = h.region().players.get_mut(&client.id).unwrap();
        p.permission_level = 2;
        p.game_mode = GameMode::Creative;
        let pos = BlockPos::new(47, 65, 0);
        (h, client, pos)
    }
    fn edit(
        pos: BlockPos,
        mode: StructureMode,
        update_type: StructureUpdateType,
    ) -> StructureBlockUpdate {
        StructureBlockUpdate {
            pos,
            mode,
            update_type,
            name: "sample:pending".into(),
            offset: [0, 0, 0],
            size: [1, 1, 1],
            mirror: 0,
            rotation: 0,
            data: String::new(),
            ignore_entities: true,
            show_air: false,
            show_bounding_box: true,
            strict: false,
            integrity: 1.0,
            seed: 7,
        }
    }
    fn send(h: &mut Harness, c: &Client, req: StructureBlockUpdate) {
        h.world
            .on_request(c.id, PlayRequest::SetStructureBlock(Box::new(req)));
    }
    fn ticket(h: &Harness, pos: ChunkPos) -> bool {
        h.tickets()
            .tickets_at(pos)
            .iter()
            .any(|t| t.ty == TicketType::StructureEditor)
    }
    fn drained(h: &Harness) -> bool {
        !h.world.master.global.packs.templates.editors.pending()
    }
    #[track_caller]
    fn pin(h: &mut Harness, pos: BlockPos, value: bool) {
        let ty = TicketType::PlayerLoading;
        let pos_chunk = pos.chunk();
        let op = if value {
            TicketOp::Add {
                ty,
                pos: pos_chunk,
                level: FULL_CHUNK_LEVEL,
            }
        } else {
            TicketOp::Remove {
                ty,
                pos: pos_chunk,
                level: FULL_CHUNK_LEVEL,
            }
        };
        h.world.apply_ticket_ops_in(DimId::Overworld, [op]);
        until(h, |h| loaded(h, pos.chunk()) == value);
    }
    fn start(h: &mut Harness, pos: BlockPos) {
        assert!(h.region().chunks.set_block(pos, blocks::STRUCTURE_BLOCK));
    }

    #[test]
    fn spreadplayers_waits_for_a_cold_landing_and_stores_only_after_arrival() {
        let (mut h, c, _) = setup();
        let dest = ChunkPos::new(12, 12);
        assert!(!loaded(&h, dest));
        crate::command::spread::pin_random_seed(12345);
        let command = "execute store result storage sample:result count int 1 run spreadplayers 200 200 0 1 false @s";
        h.world.on_request(
            c.id,
            PlayRequest::ChatCommand {
                command: command.into(),
                signed: None,
            },
        );
        let result = |h: &Harness| {
            int_or(
                &h.global().command_storage.get("sample:result"),
                "count",
                -1,
            )
        };
        assert!(!drained(&h));
        assert_eq!(result(&h), -1);
        until(&mut h, drained);
        assert_eq!(result(&h), 1);
        let position = h.player(&c).position();
        assert_eq!((position.x, position.z), (200.5, 201.5));
        assert_eq!(position.y, f64::from(mc_bamboo_world::flat::surface_y()));
        assert!(!ticket(&h, dest));
    }

    #[test]
    fn spreadplayers_cancels_a_cold_landing_on_leave() {
        let (mut h, c, _) = setup();
        let dest = ChunkPos::new(12, 12);
        h.world.on_request(
            c.id,
            PlayRequest::ChatCommand {
                command: "spreadplayers 200 200 0 1 false @s".into(),
                signed: None,
            },
        );
        h.world.poll_structure_editors();
        assert!(ticket(&h, dest));
        assert!(!ticket(&h, ChunkPos::new(10, 10)));
        h.world.on_leave(c.id);
        until(&mut h, drained);
        assert!(!ticket(&h, dest));
    }

    #[test]
    fn spreadplayers_retries_cold_water_with_the_next_pair_of_draws() {
        let dir = D6TempDir::new("spread-water");
        let open = || {
            join(Harness::new_loaded_with_save_threads_and_drive(
                2,
                &dir.0,
                0,
                IslandDrive::Lockstep,
            ))
        };
        let (mut h, _, _) = open();
        let y = mc_bamboo_world::flat::surface_y();
        let wet = BlockPos::new(183, y, 252);
        pin(&mut h, wet, true);
        assert!(h.region().chunks.set_block(wet, blocks::WATER));
        h.region().dirty.mark(wet.chunk());
        h.shut_down();
        drop(h);
        let (mut h, c, _) = open();
        assert!(!loaded(&h, wet.chunk()));
        crate::command::spread::pin_random_seed(12345);
        h.world.on_request(
            c.id,
            PlayRequest::ChatCommand {
                command: "spreadplayers 200 200 0 60 false @s".into(),
                signed: None,
            },
        );
        h.world.poll_structure_editors();
        assert!(ticket(&h, wet.chunk()));
        until(&mut h, drained);
        let position = h.player(&c).position();
        assert_eq!((position.x, position.z), (240.5, 179.5));
        assert!(!ticket(&h, wet.chunk()));
        assert!(!ticket(&h, BlockPos::containing(position).chunk()));
    }

    #[test]
    fn scan_reads_an_unloaded_corner_before_reporting_the_size() {
        let dir = D6TempDir::new("structure-corner");
        let open = || {
            join(Harness::new_loaded_with_save_threads_and_drive(
                2,
                &dir.0,
                0,
                IslandDrive::Lockstep,
            ))
        };
        let (mut h, c, pos) = open();
        let corner = pos.offset(70, 5, 6);
        pin(&mut h, corner, true);
        start(&mut h, corner);
        send(
            &mut h,
            &c,
            edit(
                corner,
                StructureMode::Corner,
                StructureUpdateType::UpdateData,
            ),
        );
        h.shut_down();
        drop(h);
        drop(c);
        let (mut h, c, pos) = open();
        assert!(!loaded(&h, corner.chunk()));
        start(&mut h, pos);
        send(
            &mut h,
            &c,
            edit(pos, StructureMode::Save, StructureUpdateType::ScanArea),
        );
        assert!(!drained(&h));
        h.world.poll_structure_editors();
        assert!(ticket(&h, corner.chunk()));
        until(&mut h, drained);
        let tag = block_entity_cell::read(h.region(), pos).unwrap();
        assert_eq!(
            ["sizeX", "sizeY", "sizeZ"].map(|k| int_or(&tag, k, -1)),
            [69, 4, 5]
        );
        assert!(!ticket(&h, corner.chunk()));
    }

    #[test]
    fn load_places_the_whole_template_across_a_cold_chunk() {
        let (mut h, c, pos) = setup();
        start(&mut h, pos);
        h.region().chunks.set_block(pos.above(), blocks::GOLD_BLOCK);
        h.region()
            .chunks
            .set_block(pos.above().offset(-1, 0, 0), blocks::DIAMOND_BLOCK);
        let mut save = edit(pos, StructureMode::Save, StructureUpdateType::UpdateData);
        save.offset = [-1, 1, 0];
        save.size = [2, 1, 1];
        send(&mut h, &c, save);
        crate::structure_editor::signal(h.region(), pos, true);
        let mut load = edit(pos, StructureMode::Load, StructureUpdateType::LoadArea);
        load.offset = [48, 0, 0];
        load.size = [2, 1, 1];
        let near = pos.offset(48, 0, 0);
        let far = near.offset(1, 0, 0);
        assert!(!loaded(&h, far.chunk()));
        send(&mut h, &c, load);
        h.world.poll_structure_editors();
        assert!(ticket(&h, far.chunk()));
        until(&mut h, drained);
        assert!(!ticket(&h, far.chunk()));
        pin(&mut h, far, true);
        pin(&mut h, near, true);
        assert_eq!(h.region().chunks.block(near), Some(blocks::DIAMOND_BLOCK));
        assert_eq!(h.region().chunks.block(far), Some(blocks::GOLD_BLOCK));
    }

    #[test]
    fn queued_save_reads_live_blocks_and_precedes_a_load_of_the_same_name() {
        let (mut h, c, pos) = setup();
        start(&mut h, pos);
        let dest = pos.offset(-8, 0, 0);
        start(&mut h, dest);
        let mut save = edit(pos, StructureMode::Save, StructureUpdateType::UpdateData);
        save.offset = [0, 1, 0];
        save.size = [48, 1, 1];
        send(&mut h, &c, save);
        crate::structure_editor::signal(h.region(), pos, true);
        let mut load = edit(dest, StructureMode::Load, StructureUpdateType::LoadArea);
        load.offset = [0, 2, 0];
        load.size = [48, 1, 1];
        send(&mut h, &c, load);
        h.world.poll_structure_editors();
        assert!(ticket(&h, pos.offset(47, 0, 0).chunk()));
        h.region()
            .chunks
            .set_block(pos.above(), blocks::EMERALD_BLOCK);
        until(&mut h, drained);
        assert_eq!(
            h.region().chunks.block(dest.offset(0, 2, 0)),
            Some(blocks::EMERALD_BLOCK)
        );
        assert!(!ticket(&h, pos.chunk()));
    }

    #[test]
    fn removing_the_source_releases_the_scan_and_ignores_a_replacement() {
        let (mut h, c, pos) = setup();
        start(&mut h, pos);
        send(
            &mut h,
            &c,
            edit(pos, StructureMode::Save, StructureUpdateType::ScanArea),
        );
        h.world.poll_structure_editors();
        let edge = pos.offset(80, 0, 0).chunk();
        assert!(ticket(&h, edge));
        {
            let (mut level, ticks) = h.region().block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block(pos, mc_bamboo_blocks::BlockState(blocks::AIR), 2);
            world.set_block(
                pos,
                mc_bamboo_blocks::BlockState(blocks::STRUCTURE_BLOCK),
                2,
            );
        }
        h.world.poll_structure_editors();
        assert!(drained(&h));
        assert!(!ticket(&h, edge));
        assert!(block_entity_cell::read(h.region(), pos).is_ok());
    }

    #[test]
    fn leaving_cancels_a_waiting_scan_and_returns_its_tickets() {
        let (mut h, c, pos) = setup();
        start(&mut h, pos);
        send(
            &mut h,
            &c,
            edit(pos, StructureMode::Save, StructureUpdateType::ScanArea),
        );
        h.world.poll_structure_editors();
        assert!(ticket(&h, pos.chunk()));
        h.world.on_leave(c.id);
        h.world.master.global.properties.pause_when_empty_seconds = 1;
        h.world.master.empty_ticks = 19;
        h.tick();
        assert!(!h.world.master.paused);
        assert!(drained(&h));
        assert!(!ticket(&h, pos.chunk()));
        assert!(!ticket(&h, pos.offset(80, 0, 0).chunk()));
        h.tick();
        assert!(h.world.master.paused);
    }

    #[test]
    fn place_after_corner_eviction_reads_the_replaced_file_and_returns_its_result() {
        use crate::structure_template::{Index, Templates, fill_from_world};
        let dir = D6TempDir::new("structure-place");
        let pack = dir.0.join("datapacks/editor");
        let functions = pack.join("data/sample/function");
        std::fs::create_dir_all(&functions).unwrap();
        std::fs::write(
            pack.join("pack.mcmeta"),
            r#"{"pack":{"description":"editor","min_format":121,"max_format":121}}"#,
        )
        .unwrap();
        std::fs::write(functions.join("place.mcfunction"), "execute store result storage sample:result count int 1 run place template sample:pending 10 65 0\n").unwrap();
        let (mut h, c, pos) = join(Harness::new_loaded_with_save_threads_and_drive(
            2,
            &dir.0,
            0,
            IslandDrive::Lockstep,
        ));
        let name = "sample:pending";
        let templates = h.global().packs.templates.clone();
        let sample = pos.above();
        h.region().chunks.set_block(sample, blocks::GOLD_BLOCK);
        let gold = fill_from_world(h.region(), sample, [1, 1, 1], false).unwrap();
        assert!(templates.save(name, gold, "Builder".into(), None));
        h.region().chunks.set_block(sample, blocks::DIAMOND_BLOCK);
        let diamond = fill_from_world(h.region(), sample, [1, 1, 1], false).unwrap();
        let path = templates.generated().unwrap().to_owned();
        {
            let external = Templates::new(Some(path.clone()), Index::default());
            assert!(external.save(name, diamond, String::new(), Some(c.id)));
        }
        let command = |h: &mut Harness, line: &str| {
            h.world.on_request(
                c.id,
                PlayRequest::ChatCommand {
                    command: line.into(),
                    signed: None,
                },
            )
        };
        let dest = BlockPos::new(10, 65, 0);
        command(&mut h, "place template sample:pending 10 65 0");
        assert_eq!(h.region().chunks.block(dest), Some(blocks::GOLD_BLOCK));
        start(&mut h, pos);
        send(
            &mut h,
            &c,
            edit(pos, StructureMode::Corner, StructureUpdateType::UpdateData),
        );
        crate::structure_editor::signal(h.region(), pos, true);
        command(&mut h, "function sample:place");
        assert!(!drained(&h));
        until(&mut h, drained);
        assert_eq!(h.region().chunks.block(dest), Some(blocks::DIAMOND_BLOCK));
        assert_eq!(
            int_or(
                &h.global().command_storage.get("sample:result"),
                "count",
                -1
            ),
            1
        );
        std::fs::remove_file(crate::structure_template::template_path(&path, name).unwrap())
            .unwrap();
        crate::structure_editor::signal(h.region(), pos, false);
        crate::structure_editor::signal(h.region(), pos, true);
        command(
            &mut h,
            "execute store success storage sample:result present int 1 run place template sample:pending 11 65 0",
        );
        until(&mut h, drained);
        assert!(templates.get(name).is_none());
        assert_eq!(
            int_or(
                &h.global().command_storage.get("sample:result"),
                "present",
                -1
            ),
            0
        );
    }

    #[test]
    fn jigsaw_generation_loads_cold_piece_chunks_and_keeps_the_connectors() {
        let (mut h, c, base) = setup();
        let pos = base.offset(48, 0, 0);
        pin(&mut h, pos, true);
        let state = mc_bamboo_blocks::BlockState(blocks::JIGSAW)
            .try_with_text("orientation", "east_up")
            .unwrap();
        h.region().chunks.set_block(pos, state.0);
        let tag = Tag::Compound(vec![
            ("target".into(), Tag::String("minecraft:bottom".into())),
            (
                "pool".into(),
                Tag::String("minecraft:village/plains/town_centers".into()),
            ),
        ]);
        block_entity_cell::write(h.region(), pos, &tag).unwrap();
        let origin = pos.offset(1, 0, 0);
        let layout = crate::command::place::plan_jigsaw(
            h.region(),
            "minecraft:village/plains/town_centers",
            "minecraft:bottom",
            1,
            origin,
        )
        .ok()
        .expect("sample pool has a named start");
        let cold = layout
            .pieces
            .iter()
            .flat_map(|p| {
                let bb = p.bounding_box;
                (bb.min_x..=bb.max_x).flat_map(move |x| {
                    (bb.min_z..=bb.max_z).map(move |z| BlockPos::new(x, bb.min_y, z))
                })
            })
            .find(|p| !loaded(&h, p.chunk()))
            .expect("piece crosses the loaded footprint");
        h.world.on_request(
            c.id,
            PlayRequest::JigsawGenerate {
                pos,
                levels: 1,
                keep_jigsaws: true,
            },
        );
        h.world.poll_structure_editors();
        assert!(ticket(&h, cold.chunk()));
        until(&mut h, drained);
        assert!(!ticket(&h, cold.chunk()));
        pin(&mut h, origin, true);
        assert!(
            mc_bamboo_blocks::BlockState(h.region().chunks.block(origin).unwrap())
                .is(blocks::JIGSAW)
        );
        pin(&mut h, cold, true);
        let chunk = h.region().chunks.chunk(cold.chunk());
        assert!(chunk.sections().iter().enumerate().any(|(i, _)| {
            let y0 = chunk.height().min_y() + i as i32 * 16;
            (0..16).any(|x| {
                (0..16)
                    .any(|z| (y0..y0 + 16).any(|y| y >= 60 && chunk.block(x, y, z) != blocks::AIR))
            })
        }));
    }
}
