//! 下界、末地生成期放进区块的实体：黑曜石柱顶的末影水晶、末地城船上的物品展示框、末地城的
//! 潜影贝、堡垒遗迹模板里的生物、下界生成期刷出的炽足兽。
//!
//! 这些实体有的不是生物（`GeneratedObjectEntity`），有的是游戏层还没建模的生物。统一先写成
//! 官方格式的实体条目（`Entity.saveWithoutId` 的公共键加上各自的附加键），再交给读盘那条
//! 路径（`read_entity_tree`）：认识的变成实体行，不认识的整条原样保留，随区块存盘，等对应的
//! 实体建模以后读档时自然变成活的实体。主世界的生成结果不走这里（逐位不变）。
//!
//! Entities nether and end generation puts into chunks: end crystals on the
//! obsidian spikes, item frames on end city ships, end city shulkers, bastion
//! template mobs and nether generation-time striders. Some are not mobs
//! (`GeneratedObjectEntity`), some are mobs the game does not model yet. All are
//! written as vanilla entity entries (the `Entity.saveWithoutId` common keys plus
//! their own) and handed to the disk path (`read_entity_tree`): known types
//! become entity rows, unknown ones are kept verbatim and saved with the chunk,
//! turning into live entities on load once modelled. Overworld generation does
//! not go through here (bit-for-bit unchanged).

use mc_bamboo_blocks::{
    archive::entity::read_entity_tree,
    entity::{JavaRandom, store::EntityRow},
};
use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::registries;
use mc_bamboo_nbt::Tag;
use mc_bamboo_worldgen::{
    feature::{GeneratedEntity, GeneratedObjectEntity},
    gen_spawn::GenerationSpawn,
    structure::jigsaw::place::PlacedEntity,
};

/// 实体条目的公共键（`Entity.saveWithoutId`，新实体的缺省值），不含 `UUID`：
/// `Pos`、`Motion`、`Rotation`、`fall_distance`、`Fire`、`Air`、`OnGround`、`Invulnerable`、
/// `PortalCooldown`。
///
/// The common entry keys (`Entity.saveWithoutId` with a fresh entity's
/// defaults), without `UUID`.
fn base_fields(
    id: &str,
    pos: (f64, f64, f64),
    rotation: (f32, f32),
    invulnerable: bool,
) -> Vec<(String, Tag)> {
    vec![
        ("id".to_owned(), Tag::String(id.to_owned())),
        (
            "Pos".to_owned(),
            Tag::List(vec![
                Tag::Double(pos.0),
                Tag::Double(pos.1),
                Tag::Double(pos.2),
            ]),
        ),
        (
            "Motion".to_owned(),
            Tag::List(vec![Tag::Double(0.0), Tag::Double(0.0), Tag::Double(0.0)]),
        ),
        (
            "Rotation".to_owned(),
            Tag::List(vec![Tag::Float(rotation.0), Tag::Float(rotation.1)]),
        ),
        ("fall_distance".to_owned(), Tag::Double(0.0)),
        ("Fire".to_owned(), Tag::Short(0)),
        ("Air".to_owned(), Tag::Short(300)),
        ("OnGround".to_owned(), Tag::Byte(0)),
        ("Invulnerable".to_owned(), Tag::Byte(i8::from(invulnerable))),
        ("PortalCooldown".to_owned(), Tag::Int(0)),
    ]
}

/// 方向名换成 `Direction.get3DDataValue`（下 0、上 1、北 2、南 3、西 4、东 5）和法向量。
///
/// A direction name as `Direction.get3DDataValue` and its normal.
fn direction(name: &str) -> (i8, (f64, f64, f64)) {
    match name {
        "down" => (0, (0.0, -1.0, 0.0)),
        "up" => (1, (0.0, 1.0, 0.0)),
        "north" => (2, (0.0, 0.0, -1.0)),
        "south" => (3, (0.0, 0.0, 1.0)),
        "west" => (4, (-1.0, 0.0, 0.0)),
        _ => (5, (1.0, 0.0, 0.0)),
    }
}

/// 非生物的生成期实体写成官方条目。
///
/// - 末影水晶：`EndCrystal.addAdditionalSaveData` 写 `beam_target`（有才写，`BlockPos` 的整数
///   数组）和 `ShowBottom`（构造时为真，黑曜石柱不改它）；`setPermanentlyInvulnerable` 存成
///   `Invulnerable`。
/// - 物品展示框：`new ItemFrame(level, pos, direction)` 的位置是方块中心往朝向反方向退
///   0.46875（`ItemFrame.calculateBoundingBox`），附加键照 `ItemFrame.addAdditionalSaveData`。
///
/// A non-mob generated entity as a vanilla entry.
pub(crate) fn object_entity_tag(entity: &GeneratedObjectEntity) -> Tag {
    match entity {
        GeneratedObjectEntity::EndCrystal {
            x,
            y,
            z,
            y_rot,
            beam_target,
            invulnerable,
        } => {
            let mut fields = base_fields(
                "minecraft:end_crystal",
                (*x, *y, *z),
                (*y_rot, 0.0),
                *invulnerable,
            );
            if let Some((bx, by, bz)) = beam_target {
                fields.push(("beam_target".to_owned(), Tag::IntArray(vec![*bx, *by, *bz])));
            }
            fields.push(("ShowBottom".to_owned(), Tag::Byte(1)));
            Tag::Compound(fields)
        }
        GeneratedObjectEntity::ItemFrame { pos, facing, item } => {
            let (facing_id, normal) = direction(facing);
            let center = (
                f64::from(pos.0) + 0.5 - normal.0 * 0.46875,
                f64::from(pos.1) + 0.5 - normal.1 * 0.46875,
                f64::from(pos.2) + 0.5 - normal.2 * 0.46875,
            );
            let mut fields = base_fields("minecraft:item_frame", center, (0.0, 0.0), false);
            fields.push((
                "block_pos".to_owned(),
                Tag::IntArray(vec![pos.0, pos.1, pos.2]),
            ));
            fields.push(("Facing".to_owned(), Tag::Byte(facing_id)));
            fields.push((
                "Item".to_owned(),
                Tag::Compound(vec![
                    ("id".to_owned(), Tag::String((*item).to_owned())),
                    ("count".to_owned(), Tag::Int(1)),
                ]),
            ));
            fields.push(("ItemRotation".to_owned(), Tag::Byte(0)));
            fields.push(("ItemDropChance".to_owned(), Tag::Float(1.0)));
            fields.push(("Invisible".to_owned(), Tag::Byte(0)));
            fields.push(("Fixed".to_owned(), Tag::Byte(0)));
            Tag::Compound(fields)
        }
    }
}

/// 游戏层还没建模的结构生物（末地城的潜影贝……）：`setPos(x + 0.5, y, z + 0.5)`，带
/// `PersistenceRequired`。不写 `Health`，读档时取满血（和构造时一样）。
///
/// A structure mob the game does not model yet (end city shulkers, ...).
pub(crate) fn mob_entity_tag(entity: &GeneratedEntity) -> Option<Tag> {
    let name = registries::entity_type::NAMES.get(usize::try_from(entity.entity_type).ok()?)?;
    let (x, y, z) = entity.pos;
    let mut fields = base_fields(
        name,
        (f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5),
        (0.0, 0.0),
        false,
    );
    fields.push((
        "PersistenceRequired".to_owned(),
        Tag::Byte(i8::from(entity.persistence_required)),
    ));
    Some(Tag::Compound(fields))
}

/// 生成期刷怪放下的生物（下界的炽足兽）：`snapTo(x, y, z, yRot, 0)`。`finalizeSpawn`（骑手、
/// 幼年）没有做，炽足兽建模时再补。
///
/// A mob placed by generation-time spawning (nether striders): `snapTo(x, y, z,
/// yRot, 0)`. `finalizeSpawn` (riders, babies) is not done.
pub(crate) fn spawn_entity_tag(spawn: &GenerationSpawn) -> Option<Tag> {
    let name = registries::entity_type::NAMES.get(usize::try_from(spawn.entity_type).ok()?)?;
    Some(Tag::Compound(base_fields(
        name,
        (spawn.x, spawn.y, spawn.z),
        (spawn.y_rot, 0.0),
        false,
    )))
}

/// 结构模板里的实体（堡垒遗迹的猪灵、疣猪兽……）：`StructureTemplate.placeEntities` 去掉
/// `UUID`，`snapTo` 用变换后的位置和朝向。`finalizeSpawn` 没有做（同 `/place` 以外的生成期）。
///
/// A structure template entity (bastion piglins, hoglins, ...): the `UUID` is
/// dropped and `snapTo` uses the transformed position and rotation.
pub(crate) fn template_entity_tag(entity: &PlacedEntity) -> Tag {
    let Tag::Compound(fields) = &entity.tag else {
        return Tag::Compound(Vec::new());
    };
    let mut fields: Vec<(String, Tag)> = fields
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "Pos" | "Rotation" | "UUID"))
        .cloned()
        .collect();
    fields.push((
        "Pos".to_owned(),
        Tag::List(vec![
            Tag::Double(entity.x),
            Tag::Double(entity.y),
            Tag::Double(entity.z),
        ]),
    ));
    fields.push((
        "Rotation".to_owned(),
        Tag::List(vec![Tag::Float(entity.y_rot), Tag::Float(entity.x_rot)]),
    ));
    Tag::Compound(fields)
}

/// 一条实体条目归属的区块（`WorldGenRegion.addFreshEntity` 按 `getBlockX/Z`）。
///
/// The chunk an entry belongs to (`WorldGenRegion.addFreshEntity` files by
/// `getBlockX/Z`).
pub(crate) fn tag_chunk(tag: &Tag) -> Option<ChunkPos> {
    let Tag::Compound(fields) = tag else {
        return None;
    };
    let pos = fields
        .iter()
        .find_map(|(key, value)| match (key.as_str(), value) {
            ("Pos", Tag::List(items)) => Some(items),
            _ => None,
        })?;
    let coordinate = |index: usize| match pos.get(index) {
        Some(Tag::Double(value)) => Some(value.floor() as i32),
        _ => None,
    };
    Some(ChunkPos::new(coordinate(0)? >> 4, coordinate(2)? >> 4))
}

/// 给一个区块的实体条目按 `(世界种子, 区块)` 派生可重放的 `UUID`，再走读盘路径：认识的变成
/// 实体行（占位编号从 `first_uid` 起、不和盒子里已有的行重复，放进岛时重取），不认识的原样
/// 保留。官方生成期实体的 `UUID` 来自不带种子的随机源，不可逐位复现。
///
/// Give a chunk's entries replayable UUIDs derived from `(world seed, chunk)`
/// and run them through the disk path: known types become rows (placeholder ids
/// from `first_uid`, clear of the box's existing rows, reassigned on
/// insertion), unknown ones are kept verbatim.
pub(crate) fn instantiate(
    tags: impl IntoIterator<Item = Tag>,
    seed: i64,
    owner: ChunkPos,
    first_uid: i32,
) -> (Vec<EntityRow>, Vec<Tag>) {
    let mut random = JavaRandom::new(
        seed ^ 0x5DEE_CE66_D1CE_4E5B_u64 as i64
            ^ i64::from(owner.x).wrapping_mul(0x2F0F_1F25_37C5_4E1B)
            ^ i64::from(owner.z).wrapping_mul(0x5851_F42D_4C95_7F2D),
    );
    let mut rows = Vec::new();
    let mut preserved = Vec::new();
    let mut next_uid = first_uid;
    for tag in tags {
        let Tag::Compound(mut fields) = tag else {
            continue;
        };
        let high = random.next_long();
        let low = random.next_long();
        fields.retain(|(key, _)| key != "UUID");
        fields.push((
            "UUID".to_owned(),
            Tag::IntArray(vec![
                (high >> 32) as i32,
                high as i32,
                (low >> 32) as i32,
                low as i32,
            ]),
        ));
        let tag = Tag::Compound(fields);
        match read_entity_tree(&tag, &mut next_uid) {
            Ok(Some(tree)) => rows.extend(tree),
            Ok(None) | Err(_) => preserved.push(tag),
        }
    }
    (rows, preserved)
}
