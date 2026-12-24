//! 官方在调用内取齐区块。这里仅把冷区块或失效文件的操作延后，到齐后读取当时的世界。
//! Vanilla gets every chunk inside the call. Defer cold chunks or files and read the live world on resumption.

use super::*;
use mc_bamboo_core::DimId;
use mc_bamboo_worldgen::structure::{jigsaw::StructurePieces, templated::transform};
use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Area {
    lo: ChunkPos,
    hi: ChunkPos,
}

impl Area {
    pub(crate) fn new(pos: BlockPos) -> Self {
        Self {
            lo: pos.chunk(),
            hi: pos.chunk(),
        }
    }
    fn include(&mut self, x: i32, z: i32) {
        self.lo.x = self.lo.x.min(x >> 4);
        self.lo.z = self.lo.z.min(z >> 4);
        self.hi.x = self.hi.x.max(x >> 4);
        self.hi.z = self.hi.z.max(z >> 4);
    }
    pub(crate) fn chunks(self) -> impl Iterator<Item = ChunkPos> {
        (self.lo.x..=self.hi.x)
            .flat_map(move |x| (self.lo.z..=self.hi.z).map(move |z| ChunkPos::new(x, z)))
    }
    pub(crate) fn contains(self, pos: ChunkPos) -> bool {
        (self.lo.x..=self.hi.x).contains(&pos.x) && (self.lo.z..=self.hi.z).contains(&pos.z)
    }
    fn intersects(self, rhs: Self) -> bool {
        self.lo.x <= rhs.hi.x
            && rhs.lo.x <= self.hi.x
            && self.lo.z <= rhs.hi.z
            && rhs.lo.z <= self.hi.z
    }
}

enum Action {
    Structure(Box<StructureBlockUpdate>),
    Jigsaw(Box<JigsawBlockUpdate>),
    Generate { levels: i32, keep: bool },
    Signal(bool),
}

pub(crate) struct Request {
    pub(crate) dim: DimId,
    pub(crate) pos: BlockPos,
    pub(crate) player: Option<PlayerId>,
    name: Option<String>,
    action: Action,
    pub(crate) cancelled: bool,
    pub(crate) lost_target: bool,
    scope: Option<Area>,
    pub(crate) plan: Option<Plan>,
}

pub(crate) struct Plan {
    pub(crate) area: Area,
    layout: Option<(BlockPos, StructurePieces)>,
}

impl Request {
    fn is_jigsaw(&self) -> bool {
        matches!(self.action, Action::Jigsaw(_) | Action::Generate { .. })
    }
    pub(crate) fn valid(&self, region: &Region) -> bool {
        !self.cancelled
            && block_entity_cell::type_name(region, self.pos)
                == Some(if self.is_jigsaw() {
                    "minecraft:jigsaw"
                } else {
                    "minecraft:structure_block"
                })
    }

    pub(crate) fn prepare(&mut self, region: &Region) {
        self.scope = None;
        self.plan = None;
        let pos = self.pos;
        let mut area = Area::new(pos);
        let mut layout = None;
        match &self.action {
            Action::Generate { levels, .. } => {
                layout = jigsaw_layout(region, pos, *levels);
                if let Some((_, layout)) = &layout {
                    for piece in &layout.pieces {
                        let bounds = piece.bounding_box;
                        area.include(bounds.min_x, bounds.min_z);
                        area.include(bounds.max_x, bounds.max_z);
                    }
                }
            }
            Action::Structure(edit) => {
                if let Some(name) = self.name.as_deref() {
                    match (edit.update_type, edit.mode) {
                        (StructureUpdateType::ScanArea, StructureMode::Save) => {
                            area.include(pos.x - 80, pos.z - 80);
                            area.include(pos.x + 80, pos.z + 80);
                        }
                        (StructureUpdateType::SaveArea, StructureMode::Save) => {
                            if edit.size.contains(&0) && region.global.templates.wait_for_file(name)
                            {
                                return;
                            }
                            include_template(&mut area, pos, edit.offset, edit.size, 0, 0);
                        }
                        (StructureUpdateType::LoadArea, StructureMode::Load) => {
                            if region.global.templates.wait_for_file(name) {
                                return;
                            }
                            if let Some(t) = region.global.templates.get(name) {
                                let (x, y, z) = t.template().size;
                                if edit.size == [x, y, z] {
                                    include_template(
                                        &mut area,
                                        pos,
                                        edit.offset,
                                        edit.size,
                                        edit.mirror,
                                        edit.rotation,
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Action::Signal(true) => {
                if let Some(tag) = record(region, pos)
                    && !bool_or(&tag, "powered", false)
                    && let Some(name) = string_or(&tag, "name").filter(|n| !n.is_empty())
                {
                    self.name = Some(name.to_owned());
                    let offset = coords(&tag, OFFSET);
                    match string_or(&tag, "mode") {
                        Some("SAVE") => {
                            let size = coords(&tag, SIZE);
                            if size.contains(&0) && region.global.templates.wait_for_file(name) {
                                return;
                            }
                            include_template(&mut area, pos, offset, size, 0, 0);
                        }
                        Some("LOAD") => {
                            if region.global.templates.wait_for_file(name) {
                                return;
                            }
                            if let Some(t) = region.global.templates.get(name) {
                                let (x, y, z) = t.template().size;
                                include_template(
                                    &mut area,
                                    pos,
                                    offset,
                                    [x, y, z],
                                    enum_index(&tag, "mirror", &MIRRORS),
                                    enum_index(&tag, "rotation", &ROTATIONS),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        self.scope = Some(area);
        self.plan = Some(Plan { area, layout });
    }

    pub(crate) fn execute(self, region: &mut Region) {
        match (self.action, self.player) {
            (Action::Structure(edit), Some(id)) => edit_structure(region, id, *edit),
            (Action::Jigsaw(edit), Some(id)) => edit_jigsaw(region, id, *edit),
            (Action::Generate { keep, .. }, Some(id)) => {
                if let Some((origin, layout)) = self.plan.and_then(|p| p.layout) {
                    let _ = crate::command::place::place_jigsaw_pieces(
                        region, id, layout, origin, keep,
                    );
                }
            }
            (Action::Signal(powered), _) => apply_signal(region, self.pos, powered),
            _ => {}
        }
    }

    pub(crate) fn failed(&self, region: &mut Region) {
        if let (Some(id), Action::Structure(edit)) = (self.player, &self.action) {
            match edit.update_type {
                StructureUpdateType::SaveArea => {
                    message(region, id, "save_failure", self.name.as_deref())
                }
                StructureUpdateType::LoadArea => {
                    message(region, id, "load_not_found", self.name.as_deref())
                }
                StructureUpdateType::ScanArea => message(region, id, "size_failure", None),
                _ => {}
            }
        }
    }
}

fn enum_index(tag: &Tag, key: &str, names: &[&str]) -> u8 {
    names
        .iter()
        .position(|s| Some(*s) == string_or(tag, key))
        .unwrap_or(0) as u8
}

fn include_template(
    area: &mut Area,
    pos: BlockPos,
    offset: [i32; 3],
    size: [i32; 3],
    mirror: u8,
    rotation: u8,
) {
    if size.iter().any(|&n| n < 1) {
        return;
    }
    let x = pos.x.saturating_add(offset[0]);
    let z = pos.z.saturating_add(offset[2]);
    let (dx, _, dz) = transform(
        (size[0] - 1, 0, size[2] - 1),
        mirror.into(),
        rotation.into(),
        (0, 0),
    );
    area.include(x, z);
    area.include(x.saturating_add(dx), z.saturating_add(dz));
}

pub(crate) enum Task {
    Place {
        name: String,
        parsed: mc_bamboo_command::ParsedCommand,
    },
    Spread {
        plan: crate::command::spread::Plan,
        line: String,
        callbacks: Option<crate::command::execute::SpreadCallbacks>,
    },
}

pub(crate) struct DeferredCommand {
    pub(crate) receiver: Option<(crate::base_command_block::Owner, bool)>,
    /// 界面在等这条控制台命令的结果。 / The admin UI waits for this console command.
    pub(crate) waiting: Option<std::sync::Arc<crate::command::console::Waiting>>,
    pub(crate) bound: crate::datapack::exec::Bound,
    pub(crate) dim: DimId,
    pub(crate) origin: BlockPos,
    pub(crate) task: Task,
}

pub(crate) enum Entry {
    Editor(Request),
    Command(Box<DeferredCommand>),
}

impl Entry {
    fn editor_mut(&mut self) -> Option<&mut Request> {
        match self {
            Self::Editor(req) => Some(req),
            Self::Command(_) => None,
        }
    }
    fn conflicts(&self, dim: DimId, name: Option<&str>, area: Option<Area>) -> bool {
        match self {
            Self::Editor(req) => {
                !req.cancelled
                    && (name.is_some() && req.name.as_deref() == name
                        || dim == req.dim
                            && req.scope.zip(area).is_none_or(|(a, b)| a.intersects(b)))
            }
            Self::Command(cmd) => match &cmd.task {
                Task::Place { name: template, .. } => {
                    name == Some(template.as_str()) || cmd.dim == dim
                }
                Task::Spread { .. } => false,
            },
        }
    }
}

impl From<Request> for Entry {
    fn from(req: Request) -> Self {
        Self::Editor(req)
    }
}

#[derive(Default)]
pub(crate) struct Queue {
    pending: AtomicBool,
    entries: Mutex<VecDeque<Entry>>,
}

impl Queue {
    pub(crate) fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }
    fn entries(&self) -> std::sync::MutexGuard<'_, VecDeque<Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn conflicts(&self, request: &Request) -> bool {
        self.conflicts_with(request.dim, request.name.as_deref(), request.scope)
    }
    fn conflicts_with(&self, dim: DimId, name: Option<&str>, area: Option<Area>) -> bool {
        self.pending()
            && self
                .entries()
                .iter()
                .any(|entry| entry.conflicts(dim, name, area))
    }
    fn push(&self, request: impl Into<Entry>) {
        let mut q = self.entries();
        q.push_back(request.into());
        self.pending.store(true, Ordering::Release);
    }
    pub(crate) fn pop(&self) -> Option<Entry> {
        let mut q = self.entries();
        let next = q.pop_front();
        self.pending.store(!q.is_empty(), Ordering::Release);
        next
    }
    pub(crate) fn put_back(&self, request: impl Into<Entry>) {
        let mut q = self.entries();
        q.push_front(request.into());
        self.pending.store(true, Ordering::Release);
    }
    pub(crate) fn unload(&self, dim: DimId, chunks: &std::collections::BTreeSet<ChunkPos>) {
        if self.pending() {
            for req in self
                .entries()
                .iter_mut()
                .filter_map(Entry::editor_mut)
                .filter(|r| r.dim == dim)
            {
                if chunks.contains(&req.pos.chunk()) {
                    req.cancelled = true;
                    req.lost_target = false;
                } else if !req.cancelled
                    && req
                        .scope
                        .is_some_and(|area| chunks.iter().any(|p| area.contains(*p)))
                {
                    req.cancelled = true;
                    req.lost_target = true;
                }
            }
        }
    }
    pub(crate) fn invalidate(&self, dim: DimId, pos: BlockPos) {
        if self.pending() {
            for req in self
                .entries()
                .iter_mut()
                .filter_map(Entry::editor_mut)
                .filter(|r| r.dim == dim && r.pos == pos)
            {
                req.cancelled = true;
                req.lost_target = false;
            }
        }
    }
}

/// 延后整条命令，让嵌套 execute 的结果和 store 回调在实际放置时结算。
/// Resume the whole command so nested execute results and store callbacks see the actual placement.
pub(crate) fn defer_place(
    world: &crate::command::CommandWorld<'_>,
    id: PlayerId,
    parsed: &mc_bamboo_command::ParsedCommand,
) -> bool {
    let templates = &world.global.templates;
    if !templates.may_wait() {
        return false;
    }
    let mut leaf = parsed;
    while let Some(tail) = leaf.run_parsed.as_deref() {
        leaf = tail;
    }
    let Some(name) = leaf
        .get("template")
        .and_then(mc_bamboo_command::Value::as_str)
    else {
        return false;
    };
    let source = crate::command::source::of(world, id);
    let dim = source.dim.unwrap_or(world.dim);
    if !templates.editors.conflicts_with(dim, Some(name), None) && !templates.wait_for_file(name) {
        return false;
    }
    defer(
        world,
        id,
        dim,
        Task::Place {
            name: name.to_owned(),
            parsed: parsed.clone(),
        },
    );
    true
}

pub(crate) fn defer_spread(
    world: &crate::command::CommandWorld<'_>,
    id: PlayerId,
    parsed: &mc_bamboo_command::ParsedCommand,
    plan: crate::command::spread::Plan,
    callbacks: Option<crate::command::execute::SpreadCallbacks>,
) {
    defer(
        world,
        id,
        world.current(),
        Task::Spread {
            plan,
            line: parsed.input.clone(),
            callbacks,
        },
    );
}

fn defer(world: &crate::command::CommandWorld<'_>, id: PlayerId, dim: DimId, task: Task) {
    let bound = crate::datapack::exec::Bound::current(world, id);
    let origin = crate::base_command_block::block_origin()
        .unwrap_or_else(|| BlockPos::containing(bound.source.position));
    world
        .global
        .templates
        .editors
        .push(Entry::Command(Box::new(DeferredCommand {
            receiver: crate::base_command_block::output_receiver(id),
            waiting: crate::command::console::waiting(),
            bound,
            dim,
            origin,
            task,
        })));
}

fn submit(region: &mut Region, player: Option<PlayerId>, pos: BlockPos, action: Action) {
    if player.is_some_and(|p| !allowed(region, p)) {
        return;
    }
    let templates = region.global.templates.clone();
    let name = match &action {
        Action::Structure(edit) => (!edit.name.is_empty())
            .then(|| parse_identifier(&edit.name).ok())
            .flatten(),
        Action::Signal(_) => record(region, pos).and_then(|t| {
            string_or(&t, "name")
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }),
        _ => None,
    };
    let mut request = Request {
        dim: region.dim,
        pos,
        player,
        name,
        action,
        cancelled: false,
        lost_target: false,
        scope: Some(Area::new(pos)),
        plan: None,
    };
    if !request.valid(region) {
        return;
    }
    let queue = &templates.editors;
    // 前项可能改模式、模板尺寸或拼图池。在轮到本项时重新确定它需要的区块。
    // A predecessor can change mode, size or pool. Discover the footprint again when it is this request's turn.
    if queue.conflicts(&request) {
        request.scope = None;
        queue.push(request);
        return;
    }
    request.prepare(region);
    if !queue.conflicts(&request)
        && request
            .plan
            .as_ref()
            .is_some_and(|p| p.area.chunks().all(|c| region.chunks.is_loaded(c)))
    {
        request.execute(region);
    } else {
        if queue.conflicts(&request) {
            request.plan = None;
            request.scope = None;
        }
        queue.push(request);
    }
}

pub(crate) fn set_structure(region: &mut Region, player: PlayerId, edit: StructureBlockUpdate) {
    if edit.update_type == StructureUpdateType::UpdateData
        && !region.global.templates.editors.pending()
    {
        edit_structure(region, player, edit);
        return;
    }
    submit(
        region,
        Some(player),
        edit.pos,
        Action::Structure(Box::new(edit)),
    )
}
pub(crate) fn set_jigsaw(region: &mut Region, player: PlayerId, edit: JigsawBlockUpdate) {
    if !region.global.templates.editors.pending() {
        edit_jigsaw(region, player, edit);
        return;
    }
    submit(
        region,
        Some(player),
        edit.pos,
        Action::Jigsaw(Box::new(edit)),
    )
}
pub(crate) fn generate(
    region: &mut Region,
    player: PlayerId,
    pos: BlockPos,
    levels: i32,
    keep: bool,
) {
    submit(region, Some(player), pos, Action::Generate { levels, keep })
}
pub(crate) fn signal(region: &mut Region, pos: BlockPos, powered: bool) {
    if !powered && !region.global.templates.editors.pending() {
        apply_signal(region, pos, powered);
        return;
    }
    submit(region, None, pos, Action::Signal(powered))
}
