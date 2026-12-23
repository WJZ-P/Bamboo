//! 结构模板在世界目录、数据包和内置资源之间的查找，以及后台写盘。
//!
//! Structure template lookup across the world directory, packs and built-ins, and background saves.

use crate::{inbound::PlayerId, region::Region};
use mc_bamboo_blocks::{BlockState, archive::entity::write_entity_tree, entity::KindPublic};
use mc_bamboo_core::{Aabb, BlockPos};
use mc_bamboo_data::{block_of_state, blocks, structures::ENTRIES, version::DATA_VERSION};
use mc_bamboo_datapack::ResourceManager;
use mc_bamboo_nbt::{Compression, Tag, write_compressed};
use mc_bamboo_worldgen::structure::template::{
    BlockEntry, EntityEntry, PaletteEntry, StructureTemplate,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};

const DIRECTORY: &str = "structure";
const EXTENSION: &str = ".nbt";

/// 磁盘上的自定义模板随数据包在开服或重载线程解析，命令能在原执行上下文返回结果。
/// Custom disk templates are decoded during startup or pack reload, so commands finish in their original context.
#[derive(Default)]
pub(crate) struct Index {
    resources: HashMap<String, Option<Arc<StructureTemplate>>>,
    generated: HashMap<String, Arc<StructureTemplate>>,
}

impl Index {
    pub(crate) fn scan(
        generated: Option<&Path>,
        resources: &ResourceManager,
    ) -> std::io::Result<Self> {
        let mut index = Self::default();
        for &(id, _, _) in ENTRIES {
            if let Some((ns, path)) = id.split_once(':')
                && resources.hides_builtin(ns, &format!("{DIRECTORY}/{path}{EXTENSION}"))
            {
                index.resources.insert(id.into(), None);
            }
        }
        for resource in resources.list(DIRECTORY, EXTENSION) {
            let id = resource.id(DIRECTORY, EXTENSION);
            let template = match StructureTemplate::parse(&resource.read()?) {
                Ok(template) => Some(Arc::new(template)),
                Err(error) => {
                    tracing::warn!(pack=%resource.pack, path=%resource.path, %error,"cannot decode structure template");
                    None
                }
            };
            index.resources.insert(id, template);
        }
        if let Some(root) = generated
            && let Ok(namespaces) = std::fs::read_dir(root)
        {
            for ns in namespaces.flatten() {
                let base = ns.path().join(DIRECTORY);
                let mut dirs = vec![base.clone()];
                while let Some(dir) = dirs.pop() {
                    let Ok(entries) = std::fs::read_dir(dir) else {
                        continue;
                    };
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let Ok(kind) = entry.file_type() else {
                            continue;
                        };
                        if kind.is_dir() {
                            dirs.push(path);
                        } else if kind.is_file()
                            && let Some(id) =
                                file_id(&ns.file_name().to_string_lossy(), &base, &path)
                            && template_path(root, &id).as_ref() == Some(&path)
                            && let Some(template) = read_file(&path)
                        {
                            index.generated.insert(id, template);
                        }
                    }
                }
            }
        }
        Ok(index)
    }
}

fn read_file(path: &Path) -> Option<Arc<StructureTemplate>> {
    match std::fs::read(path) {
        Ok(bytes) => match StructureTemplate::parse(&bytes) {
            Ok(template) => return Some(Arc::new(template)),
            Err(error) => tracing::warn!(?path,%error,"cannot decode structure template"),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(?path,%error,"cannot read structure template"),
    }
    None
}

/// 世界目录里一个文件对应的标识符（`FileToIdConverter.fileToId`）。不合法的路径不算。
///
/// The identifier of a file in the world directory (`FileToIdConverter.fileToId`). Invalid
/// paths do not count.
fn file_id(namespace: &str, base: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(base).ok()?;
    let mut parts = Vec::new();
    for part in relative.components() {
        parts.push(part.as_os_str().to_str()?);
    }
    let joined = parts.join("/");
    let path = joined.strip_suffix(EXTENSION)?;
    let id = format!("{namespace}:{path}");
    mc_bamboo_protocol::components::cursor::parse_identifier(&id)
        .ok()
        .filter(|parsed| *parsed == id)
}

/// 官方 `TemplatePathFactory.createAndValidatePathToStructure(id, WORLD_STRUCTURE_LISTER)`：
/// `generated/<命名空间>/structure/<路径>.nbt`。每一段都要过 `FileUtil.decomposePath` 和
/// `isPathPartPortable`，不过就是 `IdentifierException`（这里是 `None`）。
///
/// Official `TemplatePathFactory.createAndValidatePathToStructure(id, WORLD_STRUCTURE_LISTER)`:
/// `generated/<namespace>/structure/<path>.nbt`. Every segment must pass
/// `FileUtil.decomposePath` and `isPathPartPortable`; otherwise it is an
/// `IdentifierException` (`None` here).
pub(crate) fn template_path(generated: &Path, id: &str) -> Option<PathBuf> {
    if mc_bamboo_protocol::components::cursor::parse_identifier(id)
        .ok()?
        .as_str()
        != id
    {
        return None;
    }
    let (namespace, path) = id.split_once(':')?;
    let file = format!("{DIRECTORY}/{path}{EXTENSION}");
    let mut out = generated.join(namespace);
    for segment in file.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || !segment
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.'))
            || !portable(segment)
        {
            return None;
        }
        out.push(segment);
    }
    Some(out)
}

/// 官方 `FileUtil.isPathPartPortable`：不能以点结尾，不能是 Windows 保留名
/// （`.*\.|(?:COM|CLOCK\$|CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\..*)?`，不分大小写）。
///
/// Official `FileUtil.isPathPartPortable`: no trailing dot and no reserved Windows name
/// (`.*\.|(?:COM|CLOCK\$|CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\..*)?`, case-insensitive).
fn portable(segment: &str) -> bool {
    if segment.ends_with('.') {
        return false;
    }
    let lower = segment.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    let reserved = matches!(stem, "com" | "clock$" | "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    !reserved
}

pub(crate) enum TemplateRef {
    Shared(Arc<StructureTemplate>, String),
    Builtin(Arc<StructureTemplate>),
}

impl TemplateRef {
    pub(crate) fn template(&self) -> &StructureTemplate {
        match self {
            Self::Shared(t, _) => t,
            Self::Builtin(t) => t,
        }
    }
    pub(crate) fn author(&self) -> &str {
        match self {
            Self::Shared(_, author) => author,
            Self::Builtin(_) => "?",
        }
    }
}

#[derive(Default)]
struct State {
    cache: HashMap<String, (Arc<StructureTemplate>, String)>,
    // 序号用于保住重载扫描期间刚写好的文件。
    // Keep files saved concurrently with a reload scan.
    writes: HashMap<String, (u64, Option<Arc<StructureTemplate>>)>,
    invalidated: HashMap<String, (u64, bool)>,
    sequence: u64,
    disk: Index,
}

struct Write {
    path: PathBuf,
    id: String,
    template: Arc<StructureTemplate>,
    /// 写完要回话的玩家；`None` 时不回话（测试实例方块的保存）。
    ///
    /// The player to answer when written; `None` answers nobody (test instance block saves).
    player: Option<PlayerId>,
}

enum FileJob {
    Write(Write),
    Read {
        path: PathBuf,
        id: String,
        version: u64,
    },
}

struct Writer {
    /// 每份活带着提交它的线程绑着的那个世界的标签和启动表。
    ///
    /// Each job carries the tags and startup registries of the world its submitter is
    /// bound to.
    tx: mpsc::Sender<(mc_bamboo_data::world_data::Carried, FileJob)>,
    join: JoinHandle<()>,
}

#[derive(Default)]
struct Replies {
    ready: AtomicBool,
    queue: Mutex<Vec<(PlayerId, String, bool)>>,
}

#[derive(Default)]
pub(crate) struct Templates {
    pub(crate) editors: crate::structure_editor::Queue,
    generated: Option<PathBuf>,
    stale: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    writer: Mutex<Option<Writer>>,
    replies: Arc<Replies>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Templates {
    pub(crate) fn new(generated: Option<PathBuf>, disk: Index) -> Self {
        Self {
            generated,
            stale: Arc::default(),
            editors: Default::default(),
            state: Arc::new(Mutex::new(State {
                disk,
                ..State::default()
            })),
            writer: Mutex::default(),
            replies: Arc::default(),
        }
    }

    pub(crate) fn generated(&self) -> Option<&Path> {
        self.generated.as_deref()
    }
    pub(crate) fn sequence(&self) -> u64 {
        lock(&self.state).sequence
    }

    pub(crate) fn reload(&self, disk: Index, started: u64) {
        let mut state = lock(&self.state);
        state.cache.clear();
        state.invalidated.clear();
        self.stale.store(false, Ordering::Release);
        state.writes.retain(|_, (seq, _)| *seq > started);
        state.disk = disk;
    }

    pub(crate) fn get(&self, id: &str) -> Option<TemplateRef> {
        let state = lock(&self.state);
        if let Some((t, author)) = state.cache.get(id) {
            return Some(TemplateRef::Shared(t.clone(), author.clone()));
        }
        let generated = match state.writes.get(id) {
            Some((_, changed)) => changed.as_ref(),
            None => state.disk.generated.get(id),
        };
        if let Some(t) = generated {
            return Some(TemplateRef::Shared(t.clone(), "?".into()));
        }
        if let Some(entry) = state.disk.resources.get(id) {
            return entry
                .as_ref()
                .map(|t| TemplateRef::Shared(t.clone(), "?".into()));
        }
        drop(state);
        ENTRIES.binary_search_by_key(&id, |entry| entry.0).ok()?;
        StructureTemplate::load(id).ok().map(TemplateRef::Builtin)
    }

    pub(crate) fn remove(&self, id: &str) {
        let mut state = lock(&self.state);
        state.cache.remove(id);
        if self.generated.is_some() {
            state.sequence += 1;
            let version = state.sequence;
            state.invalidated.insert(id.into(), (version, false));
            self.stale.store(true, Ordering::Release);
        }
    }

    pub(crate) fn save(
        &self,
        id: &str,
        template: Arc<StructureTemplate>,
        author: String,
        player: Option<PlayerId>,
    ) -> bool {
        let mut state = lock(&self.state);
        if state.invalidated.remove(id).is_some() {
            self.stale
                .store(!state.invalidated.is_empty(), Ordering::Release);
        }
        state.cache.insert(id.into(), (template.clone(), author));
        let Some(player) = player else { return true };
        self.write(id, template, Some(player))
    }

    /// 官方 `StructureTemplateManager.save`：放进缓存再写盘，写完不回话。
    ///
    /// Vanilla `StructureTemplateManager.save`: cache it and write it to disk, answering
    /// nobody when done.
    pub(crate) fn save_quietly(&self, id: &str, template: Arc<StructureTemplate>) -> bool {
        self.save(id, template.clone(), String::new(), None);
        self.write(id, template, None)
    }

    fn write(&self, id: &str, template: Arc<StructureTemplate>, player: Option<PlayerId>) -> bool {
        let Some(path) = self.generated().and_then(|root| template_path(root, id)) else {
            return false;
        };
        self.submit(FileJob::Write(Write {
            path,
            id: id.into(),
            template,
            player,
        }))
    }

    pub(crate) fn may_wait(&self) -> bool {
        self.editors.pending() || self.stale.load(Ordering::Acquire)
    }

    /// 官方 remove 后首次 get 会重新打开文件。把它与先前的保存交给同一线程按序执行。
    /// Vanilla reopens the file on the first get after removal. Read after earlier writes on the same worker.
    pub(crate) fn wait_for_file(&self, id: &str) -> bool {
        if !self.stale.load(Ordering::Acquire) {
            return false;
        }
        let mut state = lock(&self.state);
        let Some((version, reading)) = state.invalidated.get_mut(id) else {
            return false;
        };
        if *reading {
            return true;
        }
        if let Some(path) = self.generated().and_then(|root| template_path(root, id))
            && self.submit(FileJob::Read {
                path,
                id: id.into(),
                version: *version,
            })
        {
            *reading = true;
            return true;
        }
        if state.invalidated.remove(id).is_some() {
            self.stale
                .store(!state.invalidated.is_empty(), Ordering::Release);
        }
        false
    }

    fn submit(&self, job: FileJob) -> bool {
        let mut writer = lock(&self.writer);
        if writer.is_none() {
            let (tx, rx) = mpsc::channel();
            let state = self.state.clone();
            let replies = self.replies.clone();
            let stale = self.stale.clone();
            let worker = std::thread::Builder::new().name("structure-files".into());
            let Ok(join) = worker.spawn(move || run_files(rx, &state, &replies, &stale)) else {
                return false;
            };
            *writer = Some(Writer { tx, join });
        }
        let world = mc_bamboo_data::world_data::carry();
        writer
            .as_ref()
            .is_some_and(|w| w.tx.send((world, job)).is_ok())
    }

    pub(crate) fn take_replies(&self) -> Vec<(PlayerId, String, bool)> {
        if !self.replies.ready.load(Ordering::Acquire) {
            return Vec::new();
        }
        let mut queue = lock(&self.replies.queue);
        self.replies.ready.store(false, Ordering::Release);
        std::mem::take(&mut *queue)
    }
}

fn run_files(
    rx: mpsc::Receiver<(mc_bamboo_data::world_data::Carried, FileJob)>,
    state: &Mutex<State>,
    replies: &Replies,
    stale: &AtomicBool,
) {
    for (world, job) in rx {
        // 每份活绑一次提交方的世界，干完就放。
        // Bind the submitter's world once per job and let go afterwards.
        let _bound = world.bind();
        match job {
            FileJob::Read { path, id, version } => {
                let template = read_file(&path);
                let mut state = lock(state);
                if state.invalidated.get(&id) == Some(&(version, true)) {
                    state.invalidated.remove(&id);
                    stale.store(!state.invalidated.is_empty(), Ordering::Release);
                    state.sequence += 1;
                    let seq = state.sequence;
                    state.writes.insert(id, (seq, template));
                }
            }
            FileJob::Write(job) => {
                let result = write_compressed("", &template_tag(&job.template), Compression::Gzip)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| {
                        mc_bamboo_storage::world_dir::safe_replace(&job.path, &bytes, None)
                            .map_err(|e| e.to_string())
                    });
                if let Err(error) = &result {
                    tracing::warn!(path=?job.path, %error, "cannot save structure template");
                } else {
                    let mut state = lock(state);
                    state.sequence += 1;
                    let seq = state.sequence;
                    state
                        .writes
                        .insert(job.id.clone(), (seq, Some(job.template)));
                }
                if let Some(player) = job.player {
                    lock(&replies.queue).push((player, job.id, result.is_ok()));
                    replies.ready.store(true, Ordering::Release);
                }
            }
        }
    }
}

impl Drop for Templates {
    fn drop(&mut self) {
        if let Some(writer) = lock(&self.writer).take() {
            drop(writer.tx);
            let _ = writer.join.join();
        }
    }
}

/// 读已加载区域并建立可立即放置的模板；写盘时再编码 NBT。
/// Capture a loaded area into a placeable template. The writer encodes its NBT later.
pub(crate) fn fill_from_world(
    region: &Region,
    origin: BlockPos,
    size: [i32; 3],
    with_entities: bool,
) -> Option<Arc<StructureTemplate>> {
    fill_from_world_skipping(region, origin, size, with_entities, false)
}

/// [`fill_from_world`]，另外跳过空气（官方 `saveStructure` 的忽略表里多一个 `Blocks.AIR`，
/// 测试实例方块保存时用）。
///
/// [`fill_from_world`] that also skips air (vanilla `saveStructure` with `Blocks.AIR` added to
/// the ignore list, as test instance blocks save).
pub(crate) fn fill_from_world_skipping_air(
    region: &Region,
    origin: BlockPos,
    size: [i32; 3],
    with_entities: bool,
) -> Option<Arc<StructureTemplate>> {
    fill_from_world_skipping(region, origin, size, with_entities, true)
}

fn fill_from_world_skipping(
    region: &Region,
    origin: BlockPos,
    size: [i32; 3],
    with_entities: bool,
    skip_air: bool,
) -> Option<Arc<StructureTemplate>> {
    if size.iter().any(|&axis| axis < 1) {
        return Some(Arc::new(StructureTemplate::empty()));
    }
    let corner = origin.offset(size[0] - 1, size[1] - 1, size[2] - 1);
    let min = BlockPos::new(
        origin.x.min(corner.x),
        origin.y.min(corner.y),
        origin.z.min(corner.z),
    );
    let max = BlockPos::new(
        origin.x.max(corner.x),
        origin.y.max(corner.y),
        origin.z.max(corner.z),
    );
    for cx in min.x >> 4..=max.x >> 4 {
        for cz in min.z >> 4..=max.z >> 4 {
            if !region
                .chunks
                .is_loaded(mc_bamboo_core::ChunkPos::new(cx, cz))
            {
                return None;
            }
        }
    }
    let height = region.chunks.height();
    // 官方 `addToLists` 的三组：完整方块、别的、带方块实体的；各自按 (y, x, z) 排序后依次拼起来。
    // The three groups of official `addToLists`: full blocks, the rest, and block entities;
    // each sorted by (y, x, z) and appended in that order.
    let mut full = Vec::new();
    let mut other = Vec::new();
    let mut entities_list = Vec::new();
    for y in min.y.max(height.min_y())..=max.y.min(height.max_y()) {
        for x in min.x..=max.x {
            for z in min.z..=max.z {
                let pos = BlockPos::new(x, y, z);
                let state = region.chunks.block(pos).unwrap_or(blocks::AIR);
                if BlockState(state).is(blocks::STRUCTURE_VOID)
                    || (skip_air && BlockState(state).is(blocks::AIR))
                {
                    continue;
                }
                let relative = (x - origin.x, y - origin.y, z - origin.z);
                let nbt = BlockState(state).block().block_entity_type.and_then(|_| {
                    let Ok(Tag::Compound(mut entries)) =
                        crate::region::block_entity_cell::read(region, pos)
                    else {
                        return None;
                    };
                    // `saveWithId`：没有 `x`/`y`/`z`，`id` 放在最后。
                    // `saveWithId`: no `x`/`y`/`z`, and `id` comes last.
                    entries.retain(|(key, _)| !matches!(key.as_str(), "x" | "y" | "z"));
                    if let Some(index) = entries.iter().position(|(key, _)| key == "id") {
                        let id = entries.remove(index);
                        entries.push(id);
                    }
                    Some(Tag::Compound(entries))
                });
                let info = (relative, state, nbt);
                if info.2.is_some() {
                    entities_list.push(info);
                } else if !block_of_state(state).is_some_and(|block| block.dynamic_shape)
                    && BlockState(state).is_collision_shape_full_block()
                {
                    full.push(info);
                } else {
                    other.push(info);
                }
            }
        }
    }
    // 上面按 (y, x, z) 的顺序扫，每组已经有序。
    // The scan above runs in (y, x, z) order, so every group is already sorted.
    let mut palette = Vec::new();
    let mut indices = HashMap::new();
    let mut blocks = Vec::with_capacity(full.len() + other.len() + entities_list.len());
    for (pos, state, nbt) in full.into_iter().chain(other).chain(entities_list) {
        let state = *indices.entry(state).or_insert_with(|| {
            let index = palette.len() as u32;
            let block = BlockState(state).block();
            palette.push(PaletteEntry {
                name: block.name.into(),
                properties: mc_bamboo_protocol::block_state_nbt::property_values(block, state)
                    .map(|(k, v)| (k.into(), v.into()))
                    .collect(),
            });
            index
        });
        blocks.push(BlockEntry {
            pos,
            state,
            nbt: nbt.map(Box::new),
        });
    }
    let entities = if with_entities {
        entity_infos(region, origin, min, max)
    } else {
        Vec::new()
    };
    StructureTemplate::from_parts((size[0], size[1], size[2]), vec![palette], blocks, entities)
        .ok()
        .map(Arc::new)
}

fn int_list((x, y, z): (i32, i32, i32)) -> Tag {
    Tag::List([x, y, z].into_iter().map(Tag::Int).collect())
}

pub(crate) fn template_tag(template: &StructureTemplate) -> Tag {
    let mut fields = Vec::new();
    let blocks = template
        .blocks
        .iter()
        .map(|block| {
            let mut fields = vec![
                ("pos".into(), int_list(block.pos)),
                ("state".into(), Tag::Int(block.state as i32)),
            ];
            if let Some(nbt) = &block.nbt {
                fields.push(("nbt".into(), (**nbt).clone()));
            }
            Tag::Compound(fields)
        })
        .collect();
    fields.push(("blocks".into(), Tag::List(blocks)));
    let mut palettes = template.palettes.iter().map(|palette| {
        Tag::List(
            palette
                .iter()
                .map(|entry| {
                    let mut fields = vec![("id".into(), Tag::String(entry.name.clone()))];
                    if !entry.properties.is_empty() {
                        fields.push((
                            "properties".into(),
                            Tag::Compound(
                                entry
                                    .properties
                                    .iter()
                                    .map(|(k, v)| (k.clone(), Tag::String(v.clone())))
                                    .collect(),
                            ),
                        ));
                    }
                    Tag::Compound(fields)
                })
                .collect(),
        )
    });
    if template.palettes.len() > 1 {
        fields.push(("palettes".into(), Tag::List(palettes.collect())))
    } else {
        fields.push((
            "palette".into(),
            palettes.next().unwrap_or_else(|| Tag::List(Vec::new())),
        ))
    }
    fields.push((
        "entities".into(),
        Tag::List(
            template
                .entities
                .iter()
                .map(|entity| {
                    let (x, y, z) = entity.pos;
                    Tag::Compound(vec![
                        (
                            "pos".into(),
                            Tag::List([x, y, z].into_iter().map(Tag::Double).collect()),
                        ),
                        ("blockPos".into(), int_list(entity.block_pos)),
                        ("nbt".into(), entity.nbt.clone()),
                    ])
                })
                .collect(),
        ),
    ));
    fields.push(("size".into(), int_list(template.size)));
    fields.push(("DataVersion".into(), Tag::Int(DATA_VERSION)));
    Tag::Compound(fields)
}

/// 官方 `fillEntityList`：碰撞箱和盒子相交的非玩家实体，按实体区段的遍历顺序（x 升序，
/// 区段键里 z、y 的无符号顺序），同一区段里按加入顺序。乘客的 `save` 返回假，标签是空的。
///
/// Official `fillEntityList`: non-player entities whose box intersects the area, in the
/// order entity sections are visited (x ascending, then the unsigned order of z and y in
/// the section key), insertion order within a section. A passenger's `save` returns false,
/// leaving its tag empty.
pub(crate) fn entity_infos(
    region: &Region,
    origin: BlockPos,
    min: BlockPos,
    max: BlockPos,
) -> Vec<EntityEntry> {
    let area = Aabb::new(
        f64::from(min.x),
        f64::from(min.y),
        f64::from(min.z),
        f64::from(max.x) + 1.0,
        f64::from(max.y) + 1.0,
        f64::from(max.z) + 1.0,
    );
    let lookup = |uid| {
        region
            .entities
            .get(uid)
            .map(mc_bamboo_blocks::entity::Entity::split)
    };
    let mut out = Vec::new();
    region
        .entities
        .for_each_in_section_order(area, &mut |public| {
            if public.removed {
                return;
            }
            let relative = (
                public.position.x - f64::from(origin.x),
                public.position.y - f64::from(origin.y),
                public.position.z - f64::from(origin.z),
            );
            let block_pos = match &public.kind {
                KindPublic::Painting(painting) => (
                    painting.pos.x - origin.x,
                    painting.pos.y - origin.y,
                    painting.pos.z - origin.z,
                ),
                _ => (
                    relative.0.floor() as i32,
                    relative.1.floor() as i32,
                    relative.2.floor() as i32,
                ),
            };
            let nbt = if public.vehicle.is_some() {
                Tag::Compound(Vec::new())
            } else {
                lookup(public.uid)
                    .and_then(|row| write_entity_tree(&row, &lookup).ok())
                    .unwrap_or_else(|| Tag::Compound(Vec::new()))
            };
            out.push(EntityEntry {
                pos: relative,
                block_pos,
                nbt,
            });
        });
    out
}

/// 用实时世界的保存路径生成跨区块的对拍样本，返回时写线程已退出。
///
/// Save a cross-chunk sample through the live world's template writer and wait for it to finish.
#[cfg(feature = "oracle-samples")]
pub fn save_structure_sample(generated: &Path, entity: &str) -> Result<(), String> {
    use mc_bamboo_blocks::{archive::entity::read_entity_tree, entity::ChunkEntities};
    let mut region = Region::new(2, 20, false);
    let pos = BlockPos::new(14, 64, 3);
    for (dx, dy, dz, state) in [
        (0, 0, 0, blocks::STONE),
        (1, 0, 1, blocks::STRUCTURE_VOID),
        (2, 1, 0, blocks::JIGSAW),
        (
            3,
            0,
            0,
            BlockState(blocks::OAK_LOG)
                .try_with_text("axis", "x")
                .ok_or("log axis")?
                .0,
        ),
    ] {
        region.chunks.set_block(pos.offset(dx, dy, dz), state);
    }
    let jigsaw = mc_bamboo_nbt::parse_snbt(concat!(
        r#"{name:"sample:start",pool:"sample:pool",target:"sample:end",joint:"aligned","#,
        r#"placement_priority:3,selection_priority:9,final_state:"minecraft:stone"}"#,
    ))
    .map_err(|e| e.to_string())?;
    crate::region::block_entity_cell::write(&mut region, pos.offset(2, 1, 0), &jigsaw)
        .map_err(|e| format!("{e:?}"))?;
    let entity = mc_bamboo_nbt::parse_snbt(entity).map_err(|e| e.to_string())?;
    let rows = read_entity_tree(&entity, &mut 0)
        .map_err(|e| e.0)?
        .ok_or("missing sample entity")?;
    region
        .entities
        .insert_chunk(ChunkEntities::from_parts(rows, Vec::new()));
    let manager = Templates::new(Some(generated.to_owned()), Index::default());
    for (id, include) in [
        ("sample:rooms/entities", true),
        ("sample:rooms/blocks", false),
    ] {
        let root = fill_from_world(&region, pos, [4, 2, 2], include).ok_or("unloaded sample")?;
        if !manager.save(id, root, "Builder".into(), Some(PlayerId(1))) {
            return Err("failed to submit sample".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_template_uses_the_saved_world_copy_after_restart() {
        let generated = std::env::temp_dir().join(format!("structure-{}", uuid::Uuid::new_v4()));
        let id = "minecraft:village/plains/houses/plains_small_house_1";
        let pos = BlockPos::new(1, 64, 2);
        let mut scene = crate::command::test_support::Scene::new(&[("Builder", 2)]);
        scene.region.chunks.set_block(pos, blocks::GOLD_BLOCK);
        let captured = fill_from_world(&scene.region, pos, [1, 1, 1], false).unwrap();
        {
            let manager = Templates::new(Some(generated.clone()), Index::default());
            assert!(manager.save(id, captured, "Builder".into(), Some(scene.id(0))));
        }
        let index = Index::scan(Some(&generated), &ResourceManager::default()).unwrap();
        std::fs::remove_dir_all(&generated).unwrap();
        let manager = Templates::new(Some(generated), index);
        assert_eq!(manager.get(id).unwrap().author(), "?");
        scene.region.global.templates = Arc::new(manager);
        let (_, result) = scene.run(&format!("place template {id} 8 64 8"));
        assert_eq!(result, Some(1));
        assert_eq!(
            scene.region.chunks.block(BlockPos::new(8, 64, 8)),
            Some(blocks::GOLD_BLOCK)
        );
    }

    #[test]
    fn template_paths_follow_the_portable_rules() {
        let root = Path::new("/w/generated");
        assert_eq!(
            template_path(root, "minecraft:house"),
            Some(PathBuf::from("/w/generated/minecraft/structure/house.nbt"))
        );
        assert_eq!(
            template_path(root, "foo:a/b"),
            Some(PathBuf::from("/w/generated/foo/structure/a/b.nbt"))
        );
        for bad in [
            "minecraft:con",
            "minecraft:a/../b",
            "minecraft:a//b",
            "minecraft:a./b",
            "minecraft:lpt3",
            "minecraft:clock$",
        ] {
            assert_eq!(template_path(root, bad), None, "{bad}");
        }
        assert_eq!(
            template_path(root, "minecraft:x/"),
            Some(root.join("minecraft/structure/x/.nbt"))
        );
        assert!(template_path(root, "..:x").is_none());
        assert!(template_path(root, "minecraft:com0").is_some());
        assert!(template_path(root, "minecraft:console").is_some());
    }
}
