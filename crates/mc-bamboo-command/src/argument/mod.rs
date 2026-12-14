//! 命令参数类型。每种类型对应官方一个 `ArgumentType`。
//!
//! 这里只做解析，不碰网络。参数类型在协议里的数字 ID 由生成器从官方注册表导出，
//! [`ArgumentType::parser_name`] 返回的是官方注册名，网络层按它查 ID。

pub mod block;
pub mod component;
pub mod coordinates;
pub mod entity;
pub mod item;
pub mod message;
pub mod particle;
pub mod primitives;
pub mod scoreboard;
mod slot_source;

use crate::{
    ErrorArg, ParseError, Value,
    identifier::Identifier,
    reader::StringReader,
    value::{EntityAnchor, GameMode, GameProfileInput, SlotNode, SlotSourceInput},
};

pub use primitives::StringKind;

/// 命令树里的参数节点类型。
#[derive(Debug, Clone, PartialEq)]
pub enum ArgumentType {
    Bool,
    Integer {
        min: i32,
        max: i32,
    },
    Long {
        min: i64,
        max: i64,
    },
    Float {
        min: f32,
        max: f32,
    },
    Double {
        min: f64,
        max: f64,
    },
    String(StringKind),
    /// `EntityArgument`。`single` 是只能选一个，`players_only` 是只能选玩家。
    Entity {
        single: bool,
        players_only: bool,
    },
    /// 官方 `GameProfileArgument`。选择器按玩家解析，普通名字在执行时查档案。
    ///
    /// Official `GameProfileArgument`. Selectors resolve to players, plain names look up profiles.
    GameProfile,
    GameMode,
    EntityAnchor,
    Time {
        minimum: i32,
    },
    BlockPos,
    Vec3,
    /// `Vec3Argument.vec3(false)`：不把绝对整数居中。`/particle` 的 delta 用它。
    Vec3Uncentered,
    /// 官方 `Vec2Argument.vec2()`：两个水平坐标，绝对整数居中。`/worldborder center` 用它。
    ///
    /// Vanilla `Vec2Argument.vec2()`: two horizontal coordinates, centring absolute
    /// integers. `/worldborder center` uses it.
    Vec2,
    Rotation,
    BlockState,
    BlockPredicate,
    Item,
    ItemPredicate,
    Message,
    /// 官方 `ComponentArgument`：一个 SNBT 文本组件。
    Component,
    /// 官方 `ParticleArgument`：粒子类型名，后面可以跟一段 SNBT 选项。
    Particle,
    /// 官方 `IdentifierArgument`。时间标记用它，不查注册表。
    ///
    /// Official `IdentifierArgument`. Time markers use it and do not look up a registry.
    ResourceLocation,
    /// 官方 `DimensionArgument`：任意合法标识符，执行时再查维度。
    ///
    /// Official `DimensionArgument`: any identifier, resolved to a dimension at execution.
    Dimension,
    /// 官方 `RangeArgument.Ints`：`5`、`5..`、`..5` 或 `5..10`。
    ///
    /// Official `RangeArgument.Ints`: `5`, `5..`, `..5` or `5..10`.
    IntRange,
    /// 官方 `LootTableArgument`：战利品表的标识符。
    ///
    /// Official `LootTableArgument`: a loot-table identifier.
    LootTable,
    /// 官方 `SlotArgument`：物品栏槽位名。
    ///
    /// Official `SlotArgument`: an inventory slot name.
    ItemSlot,
    /// 官方 `ResourceArgument`。`registry` 是注册表键，比如 `minecraft:world_clock`。
    ///
    /// Official `ResourceArgument`. `registry` is the registry key, such as `minecraft:world_clock`.
    Resource {
        registry: &'static str,
    },
    /// 官方 `ObjectiveArgument`。执行时才查这个目标在不在。
    ///
    /// Official `ObjectiveArgument`. Whether the objective exists is checked at execution.
    Objective,
    /// 官方 `TeamArgument`。
    ///
    /// Official `TeamArgument`.
    Team,
    /// 官方 `ObjectiveCriteriaArgument`。
    ///
    /// Official `ObjectiveCriteriaArgument`.
    Criteria,
    /// 官方 `OperationArgument`。
    ///
    /// Official `OperationArgument`.
    Operation,
    /// 官方 `ScoreboardSlotArgument`。
    ///
    /// Official `ScoreboardSlotArgument`.
    DisplaySlot,
    /// 官方 `ScoreHolderArgument`。`multiple` 为真时允许 `@a` 和默认的 `*`。
    ///
    /// Official `ScoreHolderArgument`. `multiple` allows `@a` and the default `*`.
    ScoreHolder {
        multiple: bool,
    },
    /// 官方 `StyleArgument`。
    ///
    /// Official `StyleArgument`.
    Style,
    /// 官方 `TeamColorArgument`。
    ///
    /// Official `TeamColorArgument`.
    TeamColor,
    /// 三或六位十六进制颜色。 / Three or six hexadecimal color digits.
    HexColor,
    /// 官方 `CompoundTagArgument`：一个 SNBT 复合标签。
    ///
    /// Official `CompoundTagArgument`: one SNBT compound.
    CompoundTag,
    /// 官方 `SwizzleArgument`：`/execute align` 的轴集合（只解析）。
    ///
    /// Official `SwizzleArgument`: the axis set of `/execute align` (parse only).
    Swizzle,
    /// 官方 `NbtPathArgument`：只解析路径文本，执行期再求值。
    ///
    /// Official `NbtPathArgument`: parses the path text; evaluated at run time.
    NbtPath,
    /// 官方 `ResourceOrTagArgument`：解析时验证注册表条目或标签。
    ///
    /// Official `ResourceOrTagArgument`: validates an entry or tag while parsing.
    ResourceOrTag {
        registry: &'static str,
    },
    /// 官方 `FeatureArgument`：注册地物或内联定义。
    ///
    /// Vanilla's `FeatureArgument`: a registered feature or an inline definition.
    Feature,
    /// 官方 `ResourceKeyArgument`：解析时只读标识符，执行时再查注册表（`/place` 查结构和
    /// 模板池，`/recipe` 查配方）。
    ///
    /// Vanilla's `ResourceKeyArgument`: parsing only reads the identifier and the registry
    /// lookup happens when run (`/place` looks up structures and pools, `/recipe` recipes).
    ResourceKey {
        registry: &'static str,
    },
    /// 官方 `TemplateRotationArgument`。
    ///
    /// Vanilla's `TemplateRotationArgument`.
    TemplateRotation,
    /// 官方 `TemplateMirrorArgument`。
    ///
    /// Vanilla's `TemplateMirrorArgument`.
    TemplateMirror,
    /// 官方 `ResourceOrTagKeyArgument`：执行时再查注册表。
    ///
    /// Official `ResourceOrTagKeyArgument`: registry lookup is deferred until execution.
    ResourceOrTagKey {
        registry: &'static str,
    },
    /// 官方 `HeightmapTypeArgument`：只允许世界生成后保留的高度图。
    ///
    /// Vanilla `HeightmapTypeArgument`: only heightmaps kept after world generation.
    Heightmap,
    /// 官方 `SlotSourceArgument`：字面量范围或内联槽位来源。
    ///
    /// Vanilla `SlotSourceArgument`: literal range or inline slot source.
    SlotSource,
    /// 官方 `LootPredicateArgument`：只解析谓词 ID。
    LootPredicate,
    /// 官方 `ResourceOrIdArgument.LootModifierArgument`：注册表 `minecraft:item_modifier`
    /// 里的名字或者一个内联的物品修饰器。
    ///
    /// Official `ResourceOrIdArgument.LootModifierArgument`: a name in the
    /// `minecraft:item_modifier` registry or one inline item modifier.
    LootModifier,
    /// 内置对话框标识或内联定义。 Built-in dialog identifier or inline definition.
    Dialog,
    /// 官方 `FloatRangeArgument`：只解析范围文本。
    FloatRange,
    /// 官方 `FunctionArgument`：只解析函数名。
    Function,
    /// 官方 `NbtTagArgument`：任意 SNBT 值。
    NbtTag,
    /// 官方 `ResourceOrIdArgument.ContextIntProviderArgument` / `ContextFloatProviderArgument`：
    /// 注册表里的名字（[`Value::String`]）或者内联值（[`Value::Nbt`]），执行时再求值。
    ///
    /// Official `ResourceOrIdArgument.ContextIntProviderArgument` /
    /// `ContextFloatProviderArgument`: a registry name ([`Value::String`]) or an inline value
    /// ([`Value::Nbt`]), evaluated when the command runs.
    ContextIntProvider,
    ContextFloatProvider,
    /// 官方 `ItemSlotsArgument`（`/data modify` 的 compute 用不到，树里预留）。
    ItemSlots,
    /// 官方 `SwingAnimationArgument`：`none` / `whack` / `stab`，结果是名字字符串。
    ///
    /// Official `SwingAnimationArgument`: `none` / `whack` / `stab`; the value is the name.
    SwingAnimation,
    /// 官方 `ColumnPosArgument`：两个整数水平坐标，结果是 [`Value::Vec2`]。
    ///
    /// Official `ColumnPosArgument`: two integer horizontal coordinates, a [`Value::Vec2`].
    ColumnPos,
    /// 官方 `UuidArgument`：开头连续的 `[-A-Fa-f0-9]` 按 Java `UUID.fromString` 读，结果是
    /// 带连字符的小写 UUID 文本（[`Value::String`]）。
    ///
    /// Official `UuidArgument`: the leading run of `[-A-Fa-f0-9]` read with Java
    /// `UUID.fromString`; the value is the hyphenated lower-case UUID text ([`Value::String`]).
    Uuid,
    /// 官方 `ResourceSelectorArgument`：读标识符字符加 `*`、`?` 组成的通配模式，没有冒号时补
    /// `minecraft:`，结果是模式文本（[`Value::String`]）。这条命令所属世界的注册表里一个匹配的
    /// 都没有时在解析期报 `argument.resource_selector.not_found`，游标在模式后面；启动表开世界
    /// 以后不变，执行时再按同一张表选出条目。
    ///
    /// Official `ResourceSelectorArgument`: reads a wildcard pattern of identifier characters
    /// plus `*` and `?`, prefixing `minecraft:` when it has no colon; the value is the pattern
    /// text ([`Value::String`]). When the registry of the world this command belongs to has no
    /// match, parsing fails with `argument.resource_selector.not_found`, the cursor after the
    /// pattern; startup registries are fixed once the world is open, and the command selects the
    /// entries from the same table when it runs.
    ResourceSelector {
        registry: &'static str,
    },
}

/// Apache `FilenameUtils.wildcardMatch(name, pattern)`（区分大小写）：`*` 配任意串，`?` 配
/// 一个字符。
///
/// Apache `FilenameUtils.wildcardMatch(name, pattern)` (case-sensitive): `*` matches any run,
/// `?` one character.
pub fn wildcard_match(name: &str, pattern: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let (mut n, mut p) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                n += 1;
                p += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// `ResourceSelectorArgument.parse`：`readPattern`、`ensureNamespaced`，再按注册表筛；一个都
/// 不匹配时 `ERROR_NO_MATCHES.createWithContext(reader, …)`。
///
/// `ResourceSelectorArgument.parse`: `readPattern`, `ensureNamespaced`, then a filter over the
/// registry; no match is `ERROR_NO_MATCHES.createWithContext(reader, …)`.
fn parse_resource_selector(
    reader: &mut StringReader,
    registry: &'static str,
) -> Result<Value, ParseError> {
    let start = reader.cursor();
    while reader.can_read() && {
        let c = reader.peek();
        crate::identifier::is_allowed_in_identifier(c) || c == '*' || c == '?'
    } {
        reader.skip();
    }
    let pattern = reader.slice(start, reader.cursor());
    let pattern = if pattern.contains(':') {
        pattern.to_owned()
    } else {
        format!("minecraft:{pattern}")
    };
    if !mc_bamboo_data::world_registries::any_key(registry, |key| wildcard_match(key, &pattern)) {
        return Err(ParseError::with_args(
            "argument.resource_selector.not_found",
            [ErrorArg::Text(pattern), ErrorArg::Text(registry.to_owned())],
        ));
    }
    Ok(Value::String(pattern))
}

/// 官方 `UuidArgument.parse`：没有匹配或 `UUID.fromString` 抛 `IllegalArgumentException` 时
/// 报 `argument.uuid.invalid`，游标留在参数开头。
///
/// Official `UuidArgument.parse`: no match, or an `IllegalArgumentException` from
/// `UUID.fromString`, reports `argument.uuid.invalid` with the cursor left at the start.
fn parse_uuid(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    let mut text = String::new();
    while reader.can_read() && (reader.peek().is_ascii_hexdigit() || reader.peek() == '-') {
        text.push(reader.peek());
        reader.skip();
    }
    reader.set_cursor(start);
    let uuid = (!text.is_empty())
        .then(|| java_uuid_from_string(&text))
        .flatten()
        .ok_or_else(|| ParseError::new("argument.uuid.invalid"))?;
    reader.set_cursor(start + text.chars().count());
    Ok(Value::String(uuid.hyphenated().to_string()))
}

/// Java `UUID.fromString`：最长 36 个字符，五段用 `-` 分开，每段按 `Long.parseLong(.., 16)`
/// 读再截到各自的位宽。
///
/// Java `UUID.fromString`: at most 36 characters, five groups split by `-`, each read with
/// `Long.parseLong(.., 16)` and masked to its width.
fn java_uuid_from_string(text: &str) -> Option<uuid::Uuid> {
    if text.len() > 36 {
        return None;
    }
    let mut parts = text.split('-');
    let mut group = |bits: u32| -> Option<u64> {
        let value = i64::from_str_radix(parts.next()?, 16).ok()? as u64;
        Some(value & (u64::MAX >> (64 - bits)))
    };
    let most = (group(32)? << 32) | (group(16)? << 16) | group(16)?;
    let least = (group(16)? << 48) | group(48)?;
    parts
        .next()
        .is_none()
        .then(|| uuid::Uuid::from_u64_pair(most, least))
}

/// 官方 `SwingAnimationType` 的三个名字，按枚举顺序（补全也按这个顺序）。
///
/// The three official `SwingAnimationType` names in enum order (suggestions follow it).
pub const SWING_ANIMATIONS: [&str; 3] = ["none", "whack", "stab"];

impl ArgumentType {
    /// 官方注册表里的参数类型名。版本相关的数字 ID 在 `mc-bamboo-data` 里。
    pub const fn parser_name(&self) -> &'static str {
        match self {
            Self::Bool => "brigadier:bool",
            Self::Integer { .. } => "brigadier:integer",
            Self::Long { .. } => "brigadier:long",
            Self::Float { .. } => "brigadier:float",
            Self::Double { .. } => "brigadier:double",
            Self::String(_) => "brigadier:string",
            Self::Entity { .. } => "minecraft:entity",
            Self::GameProfile => "minecraft:game_profile",
            Self::GameMode => "minecraft:gamemode",
            Self::EntityAnchor => "minecraft:entity_anchor",
            Self::Time { .. } => "minecraft:time",
            Self::BlockPos => "minecraft:block_pos",
            Self::Vec3 | Self::Vec3Uncentered => "minecraft:vec3",
            Self::Vec2 => "minecraft:vec2",
            Self::Rotation => "minecraft:rotation",
            Self::BlockState => "minecraft:block_state",
            Self::BlockPredicate => "minecraft:block_predicate",
            Self::Item => "minecraft:item_stack",
            Self::ItemPredicate => "minecraft:item_predicate",
            Self::Message => "minecraft:message",
            Self::Component => "minecraft:component",
            Self::Particle => "minecraft:particle",
            Self::ResourceLocation => "minecraft:resource_location",
            Self::Resource { .. } => "minecraft:resource",
            Self::Dimension => "minecraft:dimension",
            Self::IntRange => "minecraft:int_range",
            Self::LootTable => "minecraft:loot_table",
            Self::ItemSlot => "minecraft:item_slot",
            Self::Objective => "minecraft:objective",
            Self::Team => "minecraft:team",
            Self::Criteria => "minecraft:objective_criteria",
            Self::Operation => "minecraft:operation",
            Self::DisplaySlot => "minecraft:scoreboard_slot",
            Self::ScoreHolder { .. } => "minecraft:score_holder",
            Self::Style => "minecraft:style",
            Self::TeamColor => "minecraft:team_color",
            Self::HexColor => "minecraft:hex_color",
            Self::CompoundTag => "minecraft:nbt_compound_tag",
            Self::Swizzle => "minecraft:swizzle",
            Self::NbtPath => "minecraft:nbt_path",
            Self::ResourceOrTag { .. } => "minecraft:resource_or_tag",
            Self::ResourceOrTagKey { .. } => "minecraft:resource_or_tag_key",
            Self::TemplateRotation => "minecraft:template_rotation",
            Self::TemplateMirror => "minecraft:template_mirror",
            Self::Feature => "minecraft:feature",
            Self::ResourceKey { .. } => "minecraft:resource_key",
            Self::Heightmap => "minecraft:heightmap",
            Self::SlotSource => "minecraft:slot_source",
            Self::LootPredicate => "minecraft:loot_predicate",
            Self::LootModifier => "minecraft:loot_modifier",
            Self::Dialog => "minecraft:dialog",
            Self::FloatRange => "minecraft:float_range",
            Self::Function => "minecraft:function",
            Self::NbtTag => "minecraft:nbt_tag",
            Self::ContextIntProvider => "minecraft:context_int_provider",
            Self::ContextFloatProvider => "minecraft:context_float_provider",
            Self::ItemSlots => "minecraft:item_slots",
            Self::SwingAnimation => "minecraft:swing_animation",
            Self::ColumnPos => "minecraft:column_pos",
            Self::Uuid => "minecraft:uuid",
            Self::ResourceSelector { .. } => "minecraft:resource_selector",
        }
    }

    /// 官方 `minecraft:command_argument_type` 注册表里的数字 ID。由生成器导出。
    pub const fn parser_id(&self) -> i32 {
        use mc_bamboo_data::command_argument_types::argument_type as registry;
        match self {
            Self::Bool => registry::BRIGADIER_BOOL,
            Self::Integer { .. } => registry::BRIGADIER_INTEGER,
            Self::Long { .. } => registry::BRIGADIER_LONG,
            Self::Float { .. } => registry::BRIGADIER_FLOAT,
            Self::Double { .. } => registry::BRIGADIER_DOUBLE,
            Self::String(_) => registry::BRIGADIER_STRING,
            Self::Entity { .. } => registry::ENTITY,
            Self::GameMode => registry::GAMEMODE,
            Self::EntityAnchor => registry::ENTITY_ANCHOR,
            Self::Time { .. } => registry::TIME,
            Self::BlockPos => registry::BLOCK_POS,
            Self::Vec3 | Self::Vec3Uncentered => registry::VEC3,
            Self::Vec2 => registry::VEC2,
            Self::Rotation => registry::ROTATION,
            Self::BlockState => registry::BLOCK_STATE,
            Self::BlockPredicate => registry::BLOCK_PREDICATE,
            Self::Item => registry::ITEM_STACK,
            Self::ItemPredicate => registry::ITEM_PREDICATE,
            Self::Message => registry::MESSAGE,
            Self::Component => registry::COMPONENT,
            Self::Particle => registry::PARTICLE,
            Self::ResourceLocation => registry::RESOURCE_LOCATION,
            Self::Resource { .. } => registry::RESOURCE,
            Self::Dimension => registry::DIMENSION,
            Self::IntRange => registry::INT_RANGE,
            Self::LootTable => registry::LOOT_TABLE,
            Self::ItemSlot => registry::ITEM_SLOT,
            Self::GameProfile => registry::GAME_PROFILE,
            Self::Objective => registry::OBJECTIVE,
            Self::Team => registry::TEAM,
            Self::Criteria => registry::OBJECTIVE_CRITERIA,
            Self::Operation => registry::OPERATION,
            Self::DisplaySlot => registry::SCOREBOARD_SLOT,
            Self::ScoreHolder { .. } => registry::SCORE_HOLDER,
            Self::Style => registry::STYLE,
            Self::TeamColor => registry::TEAM_COLOR,
            Self::HexColor => registry::HEX_COLOR,
            Self::CompoundTag => registry::NBT_COMPOUND_TAG,
            Self::Swizzle => registry::SWIZZLE,
            Self::NbtPath => registry::NBT_PATH,
            Self::ResourceOrTag { .. } => registry::RESOURCE_OR_TAG,
            Self::ResourceOrTagKey { .. } => registry::RESOURCE_OR_TAG_KEY,
            Self::TemplateRotation => registry::TEMPLATE_ROTATION,
            Self::TemplateMirror => registry::TEMPLATE_MIRROR,
            Self::Feature => registry::FEATURE,
            Self::ResourceKey { .. } => registry::RESOURCE_KEY,
            Self::Heightmap => registry::HEIGHTMAP,
            Self::SlotSource => registry::SLOT_SOURCE,
            Self::LootPredicate => registry::LOOT_PREDICATE,
            Self::LootModifier => registry::LOOT_MODIFIER,
            Self::Dialog => registry::DIALOG,
            Self::FloatRange => registry::FLOAT_RANGE,
            Self::Function => registry::FUNCTION,
            Self::NbtTag => registry::NBT_TAG,
            Self::ContextIntProvider => registry::CONTEXT_INT_PROVIDER,
            Self::ContextFloatProvider => registry::CONTEXT_FLOAT_PROVIDER,
            Self::ItemSlots => registry::ITEM_SLOTS,
            Self::SwingAnimation => registry::SWING_ANIMATION,
            Self::ColumnPos => registry::COLUMN_POS,
            Self::Uuid => registry::UUID,
            Self::ResourceSelector { .. } => registry::RESOURCE_SELECTOR,
        }
    }

    /// 按官方规则解析。实体选择器和消息里的 `@` 都允许。
    ///
    /// Parses with the official rules. Entity selectors and `@` inside messages are allowed.
    pub fn parse(&self, reader: &mut StringReader) -> Result<Value, ParseError> {
        self.parse_with(reader, true)
    }

    /// 和 [`parse`](Self::parse) 相同。`allow_selectors` 为假时，实体参数见到 `@` 就失败，
    /// 消息整段当文字，对应权限不足 `COMMANDS_ENTITY_SELECTORS` 的来源。
    ///
    /// Same as [`parse`](Self::parse). When `allow_selectors` is false, an entity argument
    /// fails at `@` and a message stays literal text, matching a source without
    /// `COMMANDS_ENTITY_SELECTORS`.
    pub fn parse_with(
        &self,
        reader: &mut StringReader,
        allow_selectors: bool,
    ) -> Result<Value, ParseError> {
        match self {
            Self::Bool => primitives::parse_bool(reader),
            Self::Integer { min, max } => primitives::parse_integer(reader, *min, *max),
            Self::Long { min, max } => primitives::parse_long(reader, *min, *max),
            Self::Float { min, max } => primitives::parse_float(reader, *min, *max),
            Self::Double { min, max } => primitives::parse_double(reader, *min, *max),
            Self::String(kind) => primitives::parse_string(reader, *kind),
            Self::GameProfile => parse_game_profile(reader, allow_selectors),
            Self::Entity {
                single,
                players_only,
            } => {
                // 官方 `EntitySelectorParser.parse`：不允许选择器时，`@` 处抛
                // `argument.entity.selector.not_allowed`，游标停在 `@` 上。
                //
                // Official `EntitySelectorParser.parse`: without selector permission, `@`
                // throws `argument.entity.selector.not_allowed` and the cursor stays on `@`.
                if !allow_selectors && reader.can_read() && reader.peek() == '@' {
                    return Err(ParseError::new("argument.entity.selector.not_allowed"));
                }
                entity::parse_entity(reader, *single, *players_only)
            }
            Self::GameMode => primitives::parse_game_mode(reader),
            Self::EntityAnchor => parse_entity_anchor(reader),
            Self::Time { minimum } => primitives::parse_time(reader, *minimum),
            Self::BlockPos => coordinates::parse_block_pos(reader),
            Self::Vec3 => coordinates::parse_vec3(reader),
            Self::Vec3Uncentered => coordinates::parse_vec3_without_centering(reader),
            Self::Vec2 => coordinates::parse_vec2(reader),
            Self::Rotation => coordinates::parse_rotation(reader),
            Self::BlockState => block::parse_block_state(reader),
            Self::BlockPredicate => block::parse_block_predicate(reader),
            Self::Item => item::parse_item(reader),
            Self::ItemPredicate => item::parse_item_predicate(reader),
            Self::Message => message::parse_message(reader, allow_selectors),
            Self::Component => component::parse_component(reader),
            Self::Particle => particle::parse_particle(reader),
            Self::ResourceLocation => parse_resource_location(reader),
            Self::Resource { registry } => parse_resource(reader, registry),
            Self::Dimension => parse_resource_location(reader),
            Self::IntRange => primitives::parse_int_range(reader),
            Self::LootTable => parse_resource_or_inline(reader, "minecraft:loot_table"),
            Self::ItemSlot => primitives::parse_slot(reader),
            Self::Objective => scoreboard::parse_objective(reader),
            Self::Team => scoreboard::parse_team(reader),
            Self::Criteria => scoreboard::parse_criteria(reader),
            Self::Operation => scoreboard::parse_operation(reader),
            Self::DisplaySlot => scoreboard::parse_display_slot(reader),
            Self::ScoreHolder { multiple } => {
                scoreboard::parse_score_holder(reader, *multiple, allow_selectors)
            }
            Self::Style => scoreboard::parse_style(reader),
            Self::TeamColor => scoreboard::parse_team_color(reader),
            Self::HexColor => scoreboard::parse_hex_color(reader),
            Self::CompoundTag => parse_compound_tag(reader),
            Self::Swizzle => parse_swizzle(reader),
            Self::NbtPath => Ok(Value::String(read_nbt_path(reader))),
            Self::ResourceOrTag { registry } => parse_resource_or_tag(reader, registry),
            Self::ResourceOrTagKey { .. } => parse_resource_or_tag_key(reader),
            Self::TemplateRotation => parse_enum(reader, TEMPLATE_ROTATIONS),
            Self::TemplateMirror => parse_enum(reader, TEMPLATE_MIRRORS),
            Self::Feature => parse_feature(reader),
            Self::ResourceKey { .. } => parse_resource_location(reader),
            Self::Heightmap => {
                let name = reader.read_unquoted_string();
                if !mc_bamboo_data::heightmaps::TYPES
                    .iter()
                    .any(|kind| kind.keep_after_worldgen && kind.name.to_ascii_lowercase() == name)
                {
                    return Err(ParseError::text("argument.enum.invalid", name));
                }
                Ok(Value::String(name))
            }
            Self::SlotSource => parse_slot_source(reader),
            Self::LootPredicate => parse_loot_predicate(reader),
            Self::Dialog => match parse_resource_or_inline(reader, "minecraft:dialog")? {
                Value::Nbt(tag) => mc_bamboo_protocol::packet::dialog::inline_definition(&tag)
                    .map(Value::Nbt)
                    .map_err(|error| {
                        ParseError::text(
                            "argument.resource_or_id.failed_to_parse",
                            error.to_string(),
                        )
                    }),
                name => Ok(name),
            },
            Self::LootModifier => parse_resource_or_inline(reader, "minecraft:item_modifier"),
            Self::FloatRange => entity::parse_double_range(reader),
            Self::Function => parse_function(reader),
            Self::NbtTag => parse_nbt_tag(reader),
            Self::ContextIntProvider => {
                parse_resource_or_inline(reader, "minecraft:context_int_provider")
            }
            Self::ContextFloatProvider => {
                parse_resource_or_inline(reader, "minecraft:context_float_provider")
            }
            Self::ItemSlots => Ok(Value::String(reader.read_unquoted_string())),
            Self::ColumnPos => coordinates::parse_column_pos(reader),
            Self::Uuid => parse_uuid(reader),
            Self::ResourceSelector { registry } => parse_resource_selector(reader, registry),
            Self::SwingAnimation => {
                // 官方 `SwingAnimationArgument.parse`：读不带引号的词，认不出时
                // `createWithContext`，游标停在词尾。
                // Official `SwingAnimationArgument.parse`: read an unquoted word; an unknown
                // one fails through `createWithContext` with the cursor after the word.
                let name = reader.read_unquoted_string();
                if SWING_ANIMATIONS.contains(&name.as_str()) {
                    Ok(Value::String(name))
                } else {
                    Err(ParseError::text("argument.swing_animation.invalid", name))
                }
            }
        }
    }

    /// 补全建议。只实现官方的字面量和玩家名部分，方块和物品的补全以后再加。
    pub fn suggest(&self, lower: &str, player_names: &[&str], out: &mut Vec<String>) {
        match self {
            Self::Bool => suggest_all(&["true", "false"], lower, out),
            Self::GameMode => {
                for mode in GameMode::ALL {
                    suggest_word(mode.name(), lower, out);
                }
            }
            Self::EntityAnchor => {
                for anchor in EntityAnchor::ALL {
                    suggest_word(anchor.name(), lower, out);
                }
            }
            Self::Entity { .. } | Self::GameProfile => {
                for name in player_names {
                    suggest_word(name, lower, out);
                }
            }
            Self::Dialog => {
                // 当前世界的对话框表，包加的对话框也在里面。
                // The bound world's dialog table, dialogs added by packs included.
                use mc_bamboo_data::keyed::{DIALOG, count, key};
                for id in 0..count(DIALOG) {
                    if let Some(entry) = key(DIALOG, id as i32) {
                        suggest_identifier(&entry, lower, out);
                    }
                }
            }
            Self::Resource { registry } => {
                for_each_registry_entry(registry, |entry| suggest_identifier(entry, lower, out));
            }
            Self::ResourceOrTag { registry } => suggest_resource_or_tag(registry, lower, out),
            Self::ResourceOrTagKey {
                registry: "minecraft:worldgen/structure",
            } => {
                suggest_structures(lower, out);
                mc_bamboo_data::tag_snapshot::for_each_structure_tag(|name| {
                    suggest_tag(name, lower, out)
                });
            }
            // 官方 `ResourceOrIdArgument.listSuggestions` → `suggestRegistryElements`：可重载
            // 注册表里这一代的全部名字。
            // Official `ResourceOrIdArgument.listSuggestions` → `suggestRegistryElements`:
            // every name of this generation's reloadable registry.
            Self::LootTable => suggest_loot_elements("minecraft:loot_table", lower, out),
            Self::LootPredicate => suggest_loot_elements("minecraft:predicate", lower, out),
            Self::LootModifier => suggest_loot_elements("minecraft:item_modifier", lower, out),
            Self::ContextIntProvider => {
                suggest_loot_elements("minecraft:context_int_provider", lower, out);
            }
            Self::ContextFloatProvider => {
                suggest_loot_elements("minecraft:context_float_provider", lower, out);
            }
            Self::TemplateRotation => suggest_all(TEMPLATE_ROTATIONS, lower, out),
            Self::TemplateMirror => suggest_all(TEMPLATE_MIRRORS, lower, out),
            Self::Feature => {
                if let Ok(data) = mc_bamboo_worldgen::Worldgen::shared() {
                    for name in data.features().names() {
                        suggest_identifier(name, lower, out);
                    }
                }
            }
            Self::ResourceKey {
                registry: "minecraft:worldgen/template_pool",
            } => {
                if let Ok(data) = mc_bamboo_worldgen::Worldgen::shared() {
                    for name in data.template_pools().names() {
                        suggest_identifier(name, lower, out);
                    }
                }
            }
            Self::ResourceKey {
                registry: "minecraft:worldgen/structure",
            } => {
                suggest_structures(lower, out);
            }
            Self::Criteria => scoreboard::suggest_criteria(lower, out),
            Self::Operation => scoreboard::suggest_operations(lower, out),
            Self::DisplaySlot => scoreboard::suggest_slots(lower, out),
            Self::TeamColor => scoreboard::suggest_colors(lower, out),
            Self::HexColor => out.extend(
                ["F00", "FF0000"]
                    .into_iter()
                    .filter(|s| s.to_ascii_lowercase().starts_with(lower))
                    .map(str::to_owned),
            ),
            Self::ScoreHolder { .. } => scoreboard::suggest_holders(lower, player_names, out),
            Self::SwingAnimation => suggest_all(&SWING_ANIMATIONS, lower, out),
            // `ResourceKeyArgument.listSuggestions` 带 `/recipe` 的 `LEARNABLE_RECIPE` 过滤：
            // 配方注册表客户端没有，补全回到服务端来做。
            // `ResourceKeyArgument.listSuggestions` with `/recipe`'s `LEARNABLE_RECIPE`
            // filter: the client lacks the recipe registry, so the server suggests.
            Self::ResourceKey {
                registry: "minecraft:recipe",
            } => {
                for recipe in mc_bamboo_data::recipes::RECIPES {
                    if recipe.kind.is_learnable() {
                        suggest_identifier(recipe.id, lower, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// 官方 `GameProfileArgument.parse`。`@` 开头的选择器只允许玩家，普通名字读一个单词，
/// 名字到 UUID 的解析留到执行时（离线 UUID 或 Mojang 查询）。
///
/// Official `GameProfileArgument.parse`. A leading `@` starts a players-only selector;
/// a plain name is one word, and resolving it to a UUID happens at execution time.
fn parse_game_profile(
    reader: &mut StringReader,
    allow_selectors: bool,
) -> Result<Value, ParseError> {
    if reader.can_read() && reader.peek() == '@' {
        if !allow_selectors {
            return Err(ParseError::new("argument.entity.selector.not_allowed"));
        }
        let selector = entity::parse_entity(reader, false, false)?;
        let Value::Entity(selector) = selector else {
            unreachable!("实体参数只会返回 Value::Entity");
        };
        // 和 `EntityArgument` 不同：`@s` 也算带实体，报错时光标停在选择器后面。
        // Unlike `EntityArgument`, `@s` counts as including entities too, and the error
        // keeps the cursor after the selector.
        if selector.includes_entities {
            return Err(ParseError::new("argument.player.entities"));
        }
        return Ok(Value::GameProfile(GameProfileInput::Selector(selector)));
    }
    let cursor = reader.cursor();
    while reader.can_read() && reader.peek() != ' ' {
        reader.skip();
    }
    Ok(Value::GameProfile(GameProfileInput::Name(
        reader.slice(cursor, reader.cursor()),
    )))
}

/// 官方 `TagParser.parseCompoundAsArgument`：读一个 SNBT 值，不是复合标签就报
/// `argument.nbt.expected.compound`。
///
/// Official `TagParser.parseCompoundAsArgument`: one SNBT value that must be a compound.
fn read_snbt(reader: &mut StringReader) -> Result<mc_bamboo_nbt::Tag, ParseError> {
    let start = reader.cursor();
    let (tag, used) = mc_bamboo_nbt::parse_snbt_argument(&reader.remaining()).map_err(|error| {
        let error_kind = match error.message.as_str() {
            "expected '}'" if error.position < reader.remaining_length() => {
                ParseError::text("argument.literal.incorrect", ",")
            }
            "expected a compound key" => ParseError::text("argument.literal.incorrect", "\""),
            "expected an unquoted string" => {
                ParseError::new("snbt.parser.expected_unquoted_string")
            }
            "expected ':'" => ParseError::text("argument.literal.incorrect", ":"),
            "expected ']'" => ParseError::text("argument.literal.incorrect", ","),
            "expected an integer literal" => ParseError::text("argument.literal.incorrect", "+"),
            "expected 'B'" => ParseError::text("argument.literal.incorrect", "B"),
            "expected '('" => ParseError::text("argument.literal.incorrect", "("),
            "expected ';'" => ParseError::text("argument.literal.incorrect", ";"),
            "expected '.'" => ParseError::text("argument.literal.incorrect", "."),
            "expected ','" => ParseError::text("argument.literal.incorrect", ","),
            other => ParseError::text("argument.nbt.invalid", other),
        };
        error_kind.at(start + error.position)
    })?;
    reader.set_cursor(start + used);
    Ok(tag)
}

fn parse_compound_tag(reader: &mut StringReader) -> Result<Value, ParseError> {
    let tag = read_snbt(reader)?;
    if !matches!(tag, mc_bamboo_nbt::Tag::Compound(_)) {
        return Err(ParseError::new("argument.nbt.expected.compound"));
    }
    Ok(Value::Nbt(tag))
}

/// 官方 `NbtPathArgument.parse` 读到顶层的空格为止：方括号（下标、`[]`、`[{…}]`）和花括号
/// （复合标签筛选）里的空格、引号里的任何字符都属于路径。路径本身由 `NbtPath::parse` 在
/// 执行时解析。
///
/// Official `NbtPathArgument.parse` reads up to the first space at the top level: spaces
/// inside brackets (indexes, `[]`, `[{...}]`) and braces (compound filters) and any
/// character inside quotes belong to the path. The path itself is parsed by
/// `NbtPath::parse` at run time.
fn read_nbt_path(reader: &mut StringReader) -> String {
    let start = reader.cursor();
    let mut depth = 0_usize;
    let mut quote: Option<char> = None;
    while reader.can_read() {
        let character = reader.peek();
        match quote {
            Some(_) if character == '\\' && reader.can_read_n(2) => reader.skip(),
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None => match character {
                '"' | '\'' => quote = Some(character),
                '[' | '{' => depth += 1,
                ']' | '}' => depth = depth.saturating_sub(1),
                ' ' if depth == 0 => break,
                _ => {}
            },
        }
        reader.skip();
    }
    reader.slice(start, reader.cursor())
}

/// 官方 `ResourceArgument.parse`：读一个标识符，不在注册表里就报 `argument.resource.not_found`。
///
/// Official `ResourceArgument.parse`: read an identifier, or `argument.resource.not_found`.
/// 官方 `SwizzleArgument`：字母 x/y/z 各最多一次，至少一个。
fn parse_swizzle(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    while reader.can_read() && matches!(reader.peek(), 'x' | 'y' | 'z') {
        reader.skip();
    }
    if reader.cursor() == start {
        return Err(ParseError::new("argument.swizzle.invalid"));
    }
    let text = reader.slice(start, reader.cursor()).to_owned();
    for axis in ['x', 'y', 'z'] {
        if text.chars().filter(|c| *c == axis).count() > 1 {
            return Err(ParseError::new("argument.swizzle.duplicate"));
        }
    }
    Ok(Value::String(text))
}

/// 官方 `ResourceOrTagArgument`：`#` 前缀是标签，本命令树只把它当文本解析。
/// 官方 `NbtTagArgument`：任意 SNBT 值，存成 `Value::Nbt`。
fn parse_nbt_tag(reader: &mut StringReader) -> Result<Value, ParseError> {
    read_snbt(reader).map(Value::Nbt)
}

///
/// 返回的文本保留 `#`，执行时靠它区分标签和单个条目。条目或标签不存在时在解析期报错；
/// 官方的异常是读完标识符以后用 `createWithContext(reader)` 建的，所以错误位置在
/// 标识符后面，游标不退回。
///
/// Official `ResourceOrTagArgument.parse`. The `#` stays in the returned text so the
/// runner can tell a tag from an element. An unknown element or tag fails at parse time.
/// Vanilla builds the exception with `createWithContext(reader)` after reading the
/// identifier, so the error position is after it and the cursor is not moved back.
fn parse_resource_or_tag(reader: &mut StringReader, registry: &str) -> Result<Value, ParseError> {
    let is_tag = reader.can_read() && reader.peek() == '#';
    if is_tag {
        reader.skip();
    }
    let name = Identifier::read(reader)?.to_registry_name();
    let found = if is_tag {
        mc_bamboo_data::tag_snapshot::parser_tag(registry, &name, |ids| ids.is_some())
    } else {
        if registry == "minecraft:point_of_interest_type" {
            mc_bamboo_data::poi::poi_type_id(&name).is_some()
        } else {
            registry_has(registry, &name)
        }
    };
    if !found {
        let key = if is_tag {
            "argument.resource_tag.not_found"
        } else {
            "argument.resource.not_found"
        };
        return Err(ParseError::with_args(
            key,
            [ErrorArg::Text(name), ErrorArg::Text(registry.to_owned())],
        ));
    }
    Ok(Value::String(if is_tag {
        format!("#{name}")
    } else {
        name
    }))
}

/// 官方 `ResourceOrIdArgument.lootPredicate`：先试标识符，不行再读一个内联 SNBT 值。
///
/// 标识符要在这条命令所属世界那一代的 `predicate` 注册表里，否则报
/// `argument.resource_or_id.no_such_element`；内联值存成 `Value::Nbt`，执行时再解码。
///
/// Official `ResourceOrIdArgument.lootPredicate`: an identifier first, otherwise one inline
/// SNBT value. An identifier must be in the `predicate` registry of the generation this
/// command belongs to, or it fails with `argument.resource_or_id.no_such_element`. The
/// inline value is kept as `Value::Nbt` and decoded when the command runs.
fn parse_loot_predicate(reader: &mut StringReader) -> Result<Value, ParseError> {
    parse_resource_or_inline(reader, "minecraft:predicate")
}

/// 可重载的战利品族注册表名对应的那张表。
///
/// The loot family registry a reloadable registry name stands for.
fn loot_kind(registry: &str) -> Option<mc_bamboo_loot::data::Kind> {
    use mc_bamboo_loot::data::Kind;
    Some(match registry {
        "minecraft:loot_table" => Kind::Table,
        "minecraft:predicate" => Kind::Predicate,
        "minecraft:item_modifier" => Kind::Modifier,
        "minecraft:context_int_provider" => Kind::IntProvider,
        "minecraft:context_float_provider" => Kind::FloatProvider,
        "minecraft:slot_source" => Kind::SlotSource,
        _ => return None,
    })
}

/// 这条命令所属世界那一代（见 `mc_bamboo_loot::LootData::scope`）里有没有这个名字。
///
/// Whether the generation this command belongs to (see `mc_bamboo_loot::LootData::scope`)
/// has an element of this name.
fn loot_element_exists(kind: mc_bamboo_loot::data::Kind, name: &str) -> bool {
    mc_bamboo_loot::data::current_contains(kind, name)
}

/// 一张可重载的战利品族注册表在这次补全所属那一代里的全部名字。
///
/// Every name a reloadable loot family registry has in the generation this suggestion
/// request belongs to.
fn suggest_loot_elements(registry: &str, lower: &str, out: &mut Vec<String>) {
    let Some(kind) = loot_kind(registry) else {
        return;
    };
    for name in mc_bamboo_loot::data::current_names(kind) {
        suggest_identifier(&name, lower, out);
    }
}

/// 先查标识符，找不到的名字在标识符末尾报错；其余输入读作内联 SNBT。
/// Resolve identifiers first, reporting missing entries at the end of the identifier; otherwise read inline SNBT.
fn parse_resource_or_inline(
    reader: &mut StringReader,
    registry: &'static str,
) -> Result<Value, ParseError> {
    let start = reader.cursor();
    if let Ok(id) = Identifier::read_non_empty(reader) {
        let name = id.to_registry_name();
        if registry == "minecraft:dialog"
            && mc_bamboo_protocol::packet::dialog::registered_id(&name).is_some()
        {
            return Ok(Value::String(name));
        }
        if loot_kind(registry).is_some_and(|kind| loot_element_exists(kind, &name)) {
            return Ok(Value::String(name));
        }
        // 错误位置在标识符后面（官方 `createWithContext(reader)`）。
        // The error position is after the identifier (official `createWithContext(reader)`).
        return Err(ParseError::with_args(
            "argument.resource_or_id.no_such_element",
            [ErrorArg::Text(name), ErrorArg::Text(registry.to_owned())],
        ));
    }
    reader.set_cursor(start);
    let value = parse_nbt_tag(reader)?;
    // 官方在解析期就用这张表的内联编解码解这个值（`ResourceOrIdArgument.parse`），所以
    // 写坏的内联值让命令解析失败，函数里的这一行让整个函数加载不上。
    // Official decodes the value with the registry's inline codec while parsing
    // (`ResourceOrIdArgument.parse`), so a broken inline value fails the command at parse
    // time and makes a function containing the line fail to load.
    if let (Some(kind), Value::Nbt(tag)) = (loot_kind(registry), &value)
        && let Err(message) = mc_bamboo_loot::data::check_inline(kind, tag)
    {
        return Err(ParseError::text(
            "argument.resource_or_id.failed_to_parse",
            message,
        ));
    }
    Ok(value)
}

fn parse_slot_source(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    // `SlotRanges.tryRead` 先读到空格，所以 `weapon.*` 也能正常查表。
    // `SlotRanges.tryRead` reads to the space, so names such as `weapon.*` work.
    while reader.can_read() && reader.peek() != ' ' {
        reader.skip();
    }
    let name = reader.slice(start, reader.cursor());
    if let Some(ids) = mc_bamboo_data::slot_ranges::slots_of(&name) {
        // 字面量范围的 `Result.name()` 是范围名（`SlotRange.getSerializedName`）。
        // A literal range's `Result.name()` is the range name (`SlotRange.getSerializedName`).
        return Ok(Value::SlotSource(SlotSourceInput {
            transforms: Vec::new(),
            ids: ids.to_vec(),
            name: Some(name.to_string()),
            tree: None,
        }));
    }
    reader.set_cursor(start);
    if let Ok(id) = Identifier::read_non_empty(reader) {
        // 注册表里的来源（`SlotSourceArgument.HolderResult`）：名字就是注册名，槽位按这条
        // 命令所属那一代的定义展开。
        // A source from the registry (`SlotSourceArgument.HolderResult`): its name is the
        // registered name and the slots expand from the definition in the generation this
        // command belongs to.
        let name = id.to_registry_name();
        return match mc_bamboo_loot::data::current_slot_source(&name) {
            Some(source) => {
                slot_source::from_tag(&mc_bamboo_loot::json_to_tag(&source), Some(name))
                    .map(Value::SlotSource)
            }
            None => Err(ParseError::with_args(
                "argument.resource_or_id.no_such_element",
                [
                    ErrorArg::Text(name),
                    ErrorArg::Text("minecraft:slot_source".to_owned()),
                ],
            )),
        };
    }
    reader.set_cursor(start);
    let Value::Nbt(tag) = parse_nbt_tag(reader)? else {
        return Err(ParseError::new("command.failed"));
    };
    // 内联来源没有注册名（`Holder.getRegisteredNameIfPresent` 为空）。
    // An inline source has no registered name.
    slot_source::from_tag(&tag, None).map(Value::SlotSource)
}

/// `Codec.INT` 读 NBT 数值：任何数值标签都按 `Number.intValue` 取整数（长整数截低 32 位，
/// 浮点数向零取整并饱和）。
///
/// `Codec.INT` reading an NBT number: any numeric tag through `Number.intValue` (a long
/// keeps its low 32 bits, a float rounds toward zero and saturates).
fn codec_int(tag: &mc_bamboo_nbt::Tag) -> Option<i32> {
    use mc_bamboo_nbt::Tag;
    Some(match *tag {
        Tag::Byte(value) => i32::from(value),
        Tag::Short(value) => i32::from(value),
        Tag::Int(value) => value,
        Tag::Long(value) => value as i32,
        Tag::Float(value) => value as i32,
        Tag::Double(value) => value as i32,
        _ => return None,
    })
}

/// 官方 `FunctionArgument.parse`：`#` 开头是函数标签，否则是函数名；存不存在留到执行时查。
///
/// Official `FunctionArgument.parse`: a leading `#` names a function tag, otherwise a
/// function. Whether it exists is checked when the command runs.
fn parse_function(reader: &mut StringReader) -> Result<Value, ParseError> {
    let is_tag = reader.can_read() && reader.peek() == '#';
    if is_tag {
        reader.skip();
    }
    let name = Identifier::read(reader)?.to_registry_name();
    Ok(Value::String(if is_tag {
        format!("#{name}")
    } else {
        name
    }))
}

fn parse_resource(reader: &mut StringReader, registry: &str) -> Result<Value, ParseError> {
    let name = Identifier::read(reader)?.to_registry_name();
    let found = registry_has(registry, &name);
    if !found {
        return Err(ParseError::with_args(
            "argument.resource.not_found",
            [ErrorArg::Text(name), ErrorArg::Text(registry.to_owned())],
        ));
    }
    Ok(Value::String(name))
}

/// 官方 `IdentifierArgument.parse`。任何合法标识符都可以，执行时再查。
///
/// Official `IdentifierArgument.parse`. Any valid identifier is accepted; lookup happens later.
fn parse_resource_location(reader: &mut StringReader) -> Result<Value, ParseError> {
    Ok(Value::String(Identifier::read(reader)?.to_registry_name()))
}

/// 这个注册表在当前世界里有没有这个名字；按键表（附魔、乐器、对话框……）查本世界的表，
/// 包加的条目也算。
///
/// Whether the registry has this name in the bound world; keyed tables (enchantments,
/// instruments, dialogs, ...) read the world's table, entries packs added included.
fn registry_has(registry: &str, name: &str) -> bool {
    if registry == "minecraft:timeline"
        && let Some(world) = mc_bamboo_data::timeline::active()
        && let Some(set) = &world.timelines
    {
        return set.get(name).is_some();
    }
    if let Some(world) = mc_bamboo_data::world_registries::active()
        && let Some(keys) = world.keys(registry)
    {
        return keys.iter().any(|key| key == name);
    }
    registry_entries(registry).is_some_and(|entries| entries.contains(&name))
}

/// 逐个列出这个注册表在当前世界里的名字，按键表同 [`registry_has`]。
///
/// Every name of the registry in the bound world; keyed tables as in [`registry_has`].
fn for_each_registry_entry(registry: &str, mut visit: impl FnMut(&str)) {
    if registry == "minecraft:timeline"
        && let Some(world) = mc_bamboo_data::timeline::active()
        && let Some(set) = &world.timelines
    {
        for timeline in &set.timelines {
            visit(&timeline.key);
        }
        return;
    }
    if let Some(world) = mc_bamboo_data::world_registries::active()
        && let Some(keys) = world.keys(registry)
    {
        for entry in keys {
            visit(entry);
        }
        return;
    }
    for entry in registry_entries(registry).unwrap_or_default() {
        visit(entry);
    }
}

fn registry_entries(registry: &str) -> Option<&'static [&'static str]> {
    // 实体类型是内置注册表，不在同步给客户端的那一组里。
    // Entity types are a built-in registry, not one of the synced ones.
    if registry == "minecraft:entity_type" {
        return Some(mc_bamboo_data::registries::entity_type::NAMES);
    }
    // 药水效果注册表也不在同步给客户端的那一组里（`/effect` 的参数要查它）。
    // Mob effects are a built-in registry too, needed by `/effect`.
    if registry == "minecraft:mob_effect" {
        return Some(mc_bamboo_data::registries::mob_effect::NAMES);
    }
    // 属性注册表同样是内置的（`/attribute` 的参数要查它）。
    // The attribute registry is built in as well, needed by `/attribute`.
    if registry == "minecraft:attribute" {
        return Some(mc_bamboo_data::registries::attribute::NAMES);
    }
    mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|synced| synced.name == registry)
        .map(|synced| synced.entries)
}

fn parse_resource_or_tag_key(reader: &mut StringReader) -> Result<Value, ParseError> {
    if !reader.can_read() || reader.peek() != '#' {
        return parse_resource_location(reader);
    }
    let start = reader.cursor();
    reader.skip();
    match Identifier::read(reader) {
        Ok(id) => Ok(Value::String(format!("#{}", id.to_registry_name()))),
        Err(error) => {
            reader.set_cursor(start);
            Err(error)
        }
    }
}

fn parse_feature(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    if let Ok(id) = Identifier::read_non_empty(reader) {
        let name = id.to_registry_name();
        if mc_bamboo_worldgen::Worldgen::shared()
            .is_ok_and(|data| data.features().feature_id(&name).is_some())
        {
            return Ok(Value::String(name));
        }
        return Err(ParseError::with_args(
            "argument.resource_or_id.no_such_element",
            [
                ErrorArg::Text(name),
                ErrorArg::Text("minecraft:worldgen/feature".into()),
            ],
        ));
    }
    reader.set_cursor(start);
    parse_nbt_tag(reader)
}

fn suggest_structures(lower: &str, out: &mut Vec<String>) {
    if let Some(structures) = mc_bamboo_worldgen::Worldgen::shared()
        .ok()
        .and_then(|data| data.raw().get("structure"))
        .and_then(|structures| structures.as_object())
    {
        for name in structures.keys() {
            suggest_identifier(name, lower, out);
        }
    }
}

const TEMPLATE_ROTATIONS: &[&str] = &["none", "clockwise_90", "180", "counterclockwise_90"];
const TEMPLATE_MIRRORS: &[&str] = &["none", "left_right", "front_back"];

fn parse_enum(reader: &mut StringReader, names: &[&str]) -> Result<Value, ParseError> {
    let name = reader.read_unquoted_string();
    if names.contains(&name.as_str()) {
        Ok(Value::String(name))
    } else {
        Err(ParseError::text("argument.enum.invalid", name))
    }
}

fn suggest_resource_or_tag(registry: &str, lower: &str, out: &mut Vec<String>) {
    if registry == "minecraft:point_of_interest_type" {
        for poi in mc_bamboo_data::poi::POI_TYPES {
            suggest_identifier(&format!("minecraft:{}", poi.name), lower, out);
        }
    } else {
        for_each_registry_entry(registry, |entry| suggest_identifier(entry, lower, out));
    }
    mc_bamboo_data::tag_snapshot::parser_group(registry, |group| {
        group.for_each(|name, _| suggest_tag(name, lower, out))
    });
}

fn suggest_tag(name: &str, lower: &str, out: &mut Vec<String>) {
    let start = out.len();
    suggest_identifier(name, lower.strip_prefix('#').unwrap_or(lower), out);
    for suggestion in &mut out[start..] {
        suggestion.insert(0, '#');
    }
}

/// 官方 `SharedSuggestionProvider.filterResources`：没有冒号时命名空间和路径都能匹配。
///
/// Official `SharedSuggestionProvider.filterResources`: without a colon, the namespace and the path both match.
pub fn suggest_identifier(id: &str, lower: &str, out: &mut Vec<String>) {
    let (namespace, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let matched = if lower.contains(':') {
        matches_sub_str(lower, id)
    } else {
        matches_sub_str(lower, namespace) || matches_sub_str(lower, path)
    };
    if matched {
        out.push(id.to_owned());
    }
}

/// 官方 `EntityAnchorArgument.parse`：读一个不带引号的词，不是 `feet`/`eyes` 时回到词首。
fn parse_entity_anchor(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    let name = reader.read_unquoted_string();
    match EntityAnchor::by_name(&name) {
        Some(anchor) => Ok(Value::EntityAnchor(anchor)),
        None => {
            reader.set_cursor(start);
            Err(ParseError::text("argument.anchor.invalid", name))
        }
    }
}

fn suggest_all(candidates: &[&str], lower: &str, out: &mut Vec<String>) {
    for candidate in candidates {
        suggest_word(candidate, lower, out);
    }
}

fn suggest_word(candidate: &str, lower: &str, out: &mut Vec<String>) {
    if matches_sub_str(lower, &candidate.to_lowercase()) {
        out.push(candidate.to_owned());
    }
}

/// 官方 `SharedSuggestionProvider.matchesSubStr`：在任意一个词的开头匹配。
///
/// 分隔符是 `.`、`_` 和 `/`，所以 `oak_` 能匹配 `oak_logs`。
pub fn matches_sub_str(pattern: &str, input: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    for (index, _) in input.char_indices() {
        let at_word_start = index == 0
            || matches!(
                input.as_bytes().get(index - 1),
                Some(b'.') | Some(b'_') | Some(b'/')
            );
        if at_word_start && input[index..].starts_with(pattern) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 官方 `NbtPathArgument.parse`：路径读到顶层的空格为止，下标、全匹配和带筛选的复合标签
    /// （里面可以有空格和引号）都是路径的一部分。
    ///
    /// Official `NbtPathArgument.parse`: a path runs to the first space at the top level;
    /// indexes, match-all and compound filters (which may hold spaces and quotes) are part
    /// of it.
    #[test]
    fn invalid_list_arguments_keep_the_first_failed_literal() {
        for (input, cursor, expected) in [
            ("{a:[}", 4, "B"),
            ("{a:[I}", 5, ";"),
            ("{a:[I;}", 6, "+"),
            ("{a:[name}", 8, "("),
            ("{a:[1}", 5, "."),
            ("{a:['name'}", 10, ","),
        ] {
            let mut reader = StringReader::new(input);
            let error = read_snbt(&mut reader).unwrap_err();
            assert_eq!(error.key, "argument.literal.incorrect", "{input}");
            assert_eq!(error.args, [crate::ErrorArg::from(expected)], "{input}");
            assert_eq!(
                error.context_cursor(reader.cursor()),
                Some(cursor),
                "{input}"
            );
        }
    }

    #[test]
    fn nbt_paths_keep_brackets_and_compound_filters() {
        for (input, path) in [
            ("l[] run", "l[]"),
            ("a.b[0].c run", "a.b[0].c"),
            ("a[-1] run", "a[-1]"),
            (r#"a[{id:"x y"}].b run"#, r#"a[{id:"x y"}].b"#),
            ("a{b: 1, c: [1, 2]}.d run", "a{b: 1, c: [1, 2]}.d"),
            (r#""k ey".v run"#, r#""k ey".v"#),
        ] {
            let mut reader = StringReader::new(input);
            assert_eq!(
                ArgumentType::NbtPath.parse(&mut reader).unwrap(),
                Value::String(path.to_owned()),
                "{input}"
            );
            assert_eq!(reader.remaining(), " run", "{input}");
        }
    }

    /// `limit_slots` 展开里面的来源再登记上限；`limit` 照 `Codec.INT` 读任何数值标签，
    /// 再照 `ExtraCodecs.POSITIVE_INT` 拒绝 0 和负数；没有 `slot_source` 也解不出。
    ///
    /// `limit_slots` expands its inner source, then records the limit; `limit` reads any
    /// numeric tag like `Codec.INT`, then rejects 0 and negatives like
    /// `ExtraCodecs.POSITIVE_INT`; a missing `slot_source` fails too.
    /// `contents` 解成来源树：读的时候展开物品里的容器（空格也算），写的时候往容器里放、
    /// 不够就往后加格；外面套的 `limit_slots` 管的是里面的格数。组件名只认三种容器组件。
    ///
    /// `contents` parses into a tree: reading expands the item's container (empty slots
    /// included), writing fills it and appends slots when needed; an enclosing
    /// `limit_slots` counts the inner slots. Only the three container components are valid.
    /// `slot_range` 的 `source` 照 `RangeSlotSource.SOURCE_CODEC`：`container` 和缺省一样走平铺
    /// 的编号；`this` 读执行者，别的上下文名字一格都没有；名字不认识、带命名空间或者不是字符串
    /// 都解不出。
    ///
    /// A `slot_range`'s `source` follows `RangeSlotSource.SOURCE_CODEC`: `container` behaves
    /// like the default and stays flat; `this` reads the executor, other context names give no
    /// slots; unknown or namespaced names and non-strings fail to parse.
    #[test]
    fn slot_range_sources_pick_the_target_or_the_executor() {
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        let parse =
            |input: &str| match ArgumentType::SlotSource.parse(&mut StringReader::new(input)) {
                Ok(Value::SlotSource(slots)) => Some(slots),
                _ => None,
            };
        let flat = parse("{type:slot_range,source:container,slots:'weapon.mainhand'}").unwrap();
        assert!(!flat.uses_tree());
        assert_eq!(flat.ids, [98]);

        let this = parse("[{type:slot_range,source:this,slots:'weapon.*'},{type:slot_range,slots:'hotbar.0'},{type:slot_range,source:attacker,slots:'hotbar.1'}]").unwrap();
        assert!(this.uses_tree() && this.reads_executor());
        assert_eq!(this.ids, [0]);
        let target = std::collections::BTreeMap::from([
            (0, ItemStack::new(items::STONE, 1)),
            (1, ItemStack::new(items::DIRT, 1)),
            (98, ItemStack::new(items::STICK, 1)),
        ]);
        let executor = std::collections::BTreeMap::from([
            (98, ItemStack::new(items::DIAMOND, 2)),
            (99, ItemStack::empty()),
        ]);
        let items = |copies: Vec<ItemStack>| {
            copies
                .iter()
                .map(|stack| (stack.item, stack.count))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            items(this.item_copies(&target, Some(&executor))),
            [(items::DIAMOND, 2), (items::AIR, 0), (items::STONE, 1)]
        );
        assert_eq!(items(this.item_copies(&target, None)), [(items::STONE, 1)]);

        for bad in [
            "{type:slot_range,source:'minecraft:this',slots:'hotbar.0'}",
            "{type:slot_range,source:This,slots:'hotbar.0'}",
            "{type:slot_range,source:killer,slots:'hotbar.0'}",
            "{type:slot_range,source:1,slots:'hotbar.0'}",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn contents_slot_sources_read_and_fill_item_containers() {
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::{
            components::contents::{Contents, ContentsKind, item_copies},
            item::ItemStack,
        };

        use crate::value::{ItemSupply, SlotBackend, SlotHolder};

        struct Slots(std::collections::BTreeMap<i32, ItemStack>);
        impl SlotBackend for Slots {
            fn get(&mut self, holder: SlotHolder, slot: i32) -> Option<ItemStack> {
                assert_eq!(holder, SlotHolder::Container);
                self.0.get(&slot).cloned()
            }
            fn set(&mut self, holder: SlotHolder, slot: i32, stack: ItemStack) -> bool {
                assert_eq!(holder, SlotHolder::Container);
                self.0.insert(slot, stack);
                true
            }
        }
        struct Array(Vec<ItemStack>, usize);
        impl ItemSupply for Array {
            fn has_next(&self) -> bool {
                self.1 < self.0.len()
            }
            fn next(&mut self) -> ItemStack {
                self.1 += 1;
                self.0[self.1 - 1].clone()
            }
            fn peek(&mut self) -> ItemStack {
                self.0[self.1].clone()
            }
            fn find_next_non_empty(&mut self) -> bool {
                match self.0[self.1..].iter().position(|stack| !stack.is_empty()) {
                    Some(offset) => {
                        self.1 += offset;
                        true
                    }
                    None => false,
                }
            }
        }
        let parse =
            |input: &str| match ArgumentType::SlotSource.parse(&mut StringReader::new(input)) {
                Ok(Value::SlotSource(slots)) => Some(slots),
                _ => None,
            };
        let source = parse(
            "{type:contents,component:container,slot_source:{type:slot_range,slots:'weapon.mainhand'}}",
        )
        .unwrap();
        assert!(source.uses_tree());
        assert_eq!(source.ids, [98]);
        for bad in [
            "{type:contents,component:food,slot_source:{type:slot_range,slots:'weapon.mainhand'}}",
            "{type:contents,component:container}",
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }

        let mut shulker = ItemStack::new(items::SHULKER_BOX, 1);
        let mut contents = Contents::of(&shulker, ContentsKind::Container);
        contents.push(ItemStack::new(items::DIAMOND, 1));
        contents.push(ItemStack::empty());
        contents.push(ItemStack::new(items::STONE, 3));
        contents.write_back(&mut shulker);
        let held = std::collections::BTreeMap::from([(98, shulker)]);
        let copies = source.item_copies(&held, None);
        assert_eq!(copies.len(), 3);
        assert_eq!((copies[0].item, copies[0].count), (items::DIAMOND, 1));
        assert!(copies[1].is_empty());
        assert_eq!((copies[2].item, copies[2].count), (items::STONE, 3));

        // 往没有容器组件的木棍里放两件：两件都加成新格。
        // Two items into a stick without the component: both become new slots.
        let mut target = Slots(std::collections::BTreeMap::from([(
            98,
            ItemStack::new(items::STICK, 1),
        )]));
        let selected = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut supply = Array(
            vec![
                ItemStack::new(items::DIRT, 2),
                ItemStack::new(items::DIRT, 5),
            ],
            0,
        );
        assert_eq!(source.replace_slots(&mut target, &mut supply, &selected), 2);
        assert_eq!(selected.get(), 2);
        let inside = item_copies(&target.0[&98], ContentsKind::Container);
        assert_eq!(
            inside.iter().map(|stack| stack.count).collect::<Vec<_>>(),
            [2, 5]
        );

        // 外面套 `limit_slots`：只放一格，第二件留在供应里。
        // An enclosing `limit_slots`: only one slot, the second item stays in the supply.
        let limited = parse(
            "{type:limit_slots,limit:1,slot_source:{type:contents,component:container,slot_source:{type:slot_range,slots:'weapon.mainhand'}}}",
        )
        .unwrap();
        let mut target = Slots(std::collections::BTreeMap::from([(
            98,
            ItemStack::new(items::STICK, 1),
        )]));
        let selected = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut supply = Array(
            vec![
                ItemStack::new(items::DIRT, 2),
                ItemStack::new(items::DIRT, 5),
            ],
            0,
        );
        assert_eq!(
            limited.replace_slots(&mut target, &mut supply, &selected),
            1
        );
        assert_eq!(supply.1, 1);

        // `modify` 只碰非空格：三格里两格有东西。
        // `modify` only touches non-empty slots: two of the three hold something.
        let mut target = Slots(held);
        let selected = std::rc::Rc::new(std::cell::Cell::new(0));
        let updated = source
            .modify_slots::<()>(
                &mut target,
                &mut |mut stack| {
                    stack.count = 7;
                    Ok(stack)
                },
                &selected,
            )
            .unwrap();
        assert_eq!(updated, 2);
        let inside = item_copies(&target.0[&98], ContentsKind::Container);
        assert_eq!(inside.len(), 3);
        assert_eq!((inside[0].count, inside[2].count), (7, 7));
        assert!(inside[1].is_empty());
    }

    #[test]
    fn slot_source_reads_limit_slots() {
        use crate::value::{SlotTransform, SlotTransformKind};
        let parse = |input: &str| ArgumentType::SlotSource.parse(&mut StringReader::new(input));
        assert_eq!(
            parse(r#"[{type:"slot_range",slots:"weapon.offhand"},{type:"limit_slots",limit:2b,slot_source:{type:"slot_range",slots:"weapon.*"}}]"#)
                .unwrap(),
            Value::SlotSource(SlotSourceInput {
                ids: vec![99, 98, 99],
                name: None,
                transforms: vec![SlotTransform {
                    range: 1..3,
                    kind: SlotTransformKind::Limit(2),
                }],
                tree: None,
            })
        );
        for bad in [
            r#"{type:"limit_slots",limit:0,slot_source:{type:"empty"}}"#,
            r#"{type:"limit_slots",limit:-3,slot_source:{type:"empty"}}"#,
            r#"{type:"limit_slots",limit:"2",slot_source:{type:"empty"}}"#,
            r#"{type:"limit_slots",limit:2}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// 来源一侧按里层在前的顺序套变换：`limit_slots` 只数还在的格（不存在的格不算），
    /// 套在 `filtered` 里外结果不同。
    ///
    /// The source side applies transforms inner first: `limit_slots` only counts slots that
    /// are still there (missing ones do not count), and nesting it inside or outside
    /// `filtered` gives different results.
    #[test]
    fn limit_slots_and_filters_apply_inner_first_on_the_source_side() {
        use mc_bamboo_protocol::item::ItemStack;
        let parse = |input: &str| match ArgumentType::SlotSource
            .parse(&mut StringReader::new(input))
            .unwrap()
        {
            Value::SlotSource(slots) => slots,
            other => panic!("{other:?}"),
        };
        let stacks: std::collections::BTreeMap<i32, ItemStack> = [
            (0, ItemStack::new(mc_bamboo_data::items::STONE, 1)),
            (1, ItemStack::new(mc_bamboo_data::items::DIRT, 1)),
            (2, ItemStack::new(mc_bamboo_data::items::DIRT, 1)),
        ]
        .into();
        let range = r#"[{type:"slot_range",slots:"container.5"},{type:"slot_range",slots:"container.0"},{type:"slot_range",slots:"container.1"},{type:"slot_range",slots:"container.2"}]"#;
        let limit_outside = parse(&format!(
            r#"{{type:"limit_slots",limit:2,slot_source:{{type:"filtered",item_filter:{{items:"dirt"}},slot_source:{range}}}}}"#
        ));
        assert_eq!(&*limit_outside.matching_ids(&stacks), [1, 2]);
        let limit_inside = parse(&format!(
            r#"{{type:"filtered",item_filter:{{items:"dirt"}},slot_source:{{type:"limit_slots",limit:2,slot_source:{range}}}}}"#
        ));
        assert_eq!(&*limit_inside.matching_ids(&stacks), [1]);
        // 目标一侧：上限和整条命令已选的格数比。
        // Target side: the limit compares with what the command already selected.
        assert!(limit_inside.selects(2, &stacks[&1], 1));
        assert!(!limit_inside.selects(2, &stacks[&1], 2));
        assert!(!limit_inside.selects(1, &stacks[&0], 0));
    }

    #[test]
    fn slot_source_keeps_inline_group_order_and_duplicates() {
        let mut reader = StringReader::new(
            r#"[{type:"slot_range", slots:"weapon.offhand"}, {type:"empty"}, {type:"slot_range",slots:"weapon.*"}, {type:"slot_range",slots:"weapon.offhand"}] run"#,
        );
        assert_eq!(
            ArgumentType::SlotSource.parse(&mut reader).unwrap(),
            Value::SlotSource(SlotSourceInput {
                transforms: Vec::new(),
                ids: [&[99], &[98, 99][..], &[99]].concat(),
                name: None,
                tree: None,
            })
        );
        let mut reader = StringReader::new("weapon.* run");
        assert_eq!(
            ArgumentType::SlotSource.parse(&mut reader).unwrap(),
            Value::SlotSource(SlotSourceInput {
                transforms: Vec::new(),
                ids: vec![98, 99],
                name: Some("weapon.*".to_owned()),
                tree: None,
            })
        );
        assert_eq!(reader.remaining(), " run");
    }

    #[test]
    fn biome_arguments_use_the_bound_table_for_names_and_suggestions() {
        use mc_bamboo_data::{
            WorldData,
            keyed::{BIOME, KeyedData, KeyedTable},
            world_registries::{WorldRegistries, WorldTables},
        };
        let mut tables = WorldTables::default();
        tables.keyed.push(KeyedTable::new(
            BIOME,
            vec!["probe:aaa".into(), "minecraft:plains".into()],
            KeyedData::Keys,
        ));
        let data = WorldData {
            tags: mc_bamboo_data::TagSet::built_in().clone(),
            registries: WorldRegistries::new(&tables)
                .unwrap()
                .map(std::sync::Arc::new),
        };
        let argument = ArgumentType::ResourceOrTag { registry: BIOME };
        let parse = |key: &str| argument.parse(&mut StringReader::new(key));
        assert!(parse("probe:aaa").is_err());
        {
            let _bound = data.bind();
            assert_eq!(
                parse("probe:aaa").unwrap(),
                Value::String("probe:aaa".into())
            );
            assert!(parse("plains").is_ok());
            assert!(parse("badlands").is_err());
            let mut suggestions = Vec::new();
            argument.suggest("probe:", &[], &mut suggestions);
            assert_eq!(suggestions, ["probe:aaa"]);
        }
        assert!(parse("probe:aaa").is_err());
    }

    /// 官方三个在解析期查注册表的参数：错误键、参数和错误位置（标识符后面）。
    ///
    /// The three arguments that look things up at parse time: error key, arguments and
    /// error position (after the identifier).
    #[test]
    fn registry_backed_arguments_fail_after_the_identifier() {
        let biome = ArgumentType::ResourceOrTag {
            registry: "minecraft:worldgen/biome",
        };
        let mut reader = StringReader::new("minecraft:plains rest");
        assert_eq!(
            biome.parse(&mut reader).unwrap(),
            Value::String("minecraft:plains".to_owned())
        );
        let mut reader = StringReader::new("#minecraft:is_overworld rest");
        assert_eq!(
            biome.parse(&mut reader).unwrap(),
            Value::String("#minecraft:is_overworld".to_owned())
        );
        for (input, key) in [
            ("minecraft:nope rest", "argument.resource.not_found"),
            ("#minecraft:nope rest", "argument.resource_tag.not_found"),
        ] {
            let mut reader = StringReader::new(input);
            let error = biome.parse(&mut reader).unwrap_err();
            assert_eq!(error.key, key);
            assert_eq!(
                error.args,
                [
                    ErrorArg::Text("minecraft:nope".to_owned()),
                    ErrorArg::Text("minecraft:worldgen/biome".to_owned())
                ]
            );
            assert_eq!(reader.cursor(), input.len() - " rest".len(), "{input}");
        }

        let mut reader = StringReader::new("minecraft:nope rest");
        let error = ArgumentType::LootPredicate.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.resource_or_id.no_such_element");
        assert_eq!(reader.cursor(), "minecraft:nope".len());
        let inline = "{type:\"random_chance\",chance:0.5}";
        let mut reader = StringReader::new(&format!("{inline} rest"));
        assert!(matches!(
            ArgumentType::LootPredicate.parse(&mut reader),
            Ok(Value::Nbt(_))
        ));
        assert_eq!(reader.cursor(), inline.len());
        // 内联值在解析期就按这张表的编解码检查。
        // An inline value is checked against the registry's codec while parsing.
        let mut reader = StringReader::new("{chance:0.5} rest");
        let error = ArgumentType::LootPredicate.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.resource_or_id.failed_to_parse");
        let mut reader = StringReader::new("minecraft:nope rest");
        let error = ArgumentType::LootModifier.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.resource_or_id.no_such_element");
        assert_eq!(
            error.args[1],
            ErrorArg::Text("minecraft:item_modifier".to_owned())
        );
        let inline = "{type:\"set_count\",count:2}";
        let mut reader = StringReader::new(&format!("{inline} rest"));
        assert!(matches!(
            ArgumentType::LootModifier.parse(&mut reader),
            Ok(Value::Nbt(_))
        ));
        assert_eq!(reader.cursor(), inline.len());

        let mut reader = StringReader::new("#demo:tag rest");
        assert_eq!(
            ArgumentType::Function.parse(&mut reader).unwrap(),
            Value::String("#demo:tag".to_owned())
        );
    }

    #[test]
    fn suggestion_matching_happens_at_word_starts() {
        assert!(matches_sub_str("sto", "stone"));
        assert!(matches_sub_str("logs", "oak_logs"));
        assert!(matches_sub_str("oak_", "oak_logs"));
        assert!(!matches_sub_str("one", "stone"));
        assert!(matches_sub_str("", "anything"));
    }

    #[test]
    fn parser_ids_come_from_the_official_registry() {
        // 这里的数字是官方注册表的顺序，生成器导出的是同一份数据。
        assert_eq!(ArgumentType::Bool.parser_id(), 0);
        assert_eq!(
            ArgumentType::Entity {
                single: false,
                players_only: false
            }
            .parser_id(),
            6
        );
        assert_eq!(ArgumentType::BlockPos.parser_id(), 8);
        assert_eq!(ArgumentType::Item.parser_id(), 14);
        assert_eq!(ArgumentType::Message.parser_id(), 20);
        assert_eq!(ArgumentType::Rotation.parser_id(), 29);
        assert_eq!(ArgumentType::Time { minimum: 0 }.parser_id(), 43);
        assert_eq!(ArgumentType::ResourceLocation.parser_id(), 36);
        assert_eq!(
            ArgumentType::Resource {
                registry: "minecraft:world_clock"
            }
            .parser_id(),
            46
        );
        assert_eq!(ArgumentType::Item.parser_name(), "minecraft:item_stack");
    }

    #[test]
    fn selectors_are_rejected_without_consuming_the_at_sign() {
        let mut reader = crate::StringReader::new("@a");
        let error = ArgumentType::Entity {
            single: false,
            players_only: true,
        }
        .parse_with(&mut reader, false)
        .unwrap_err();
        assert_eq!(error.key, "argument.entity.selector.not_allowed");
        assert_eq!(reader.cursor(), 0);
    }

    #[test]
    fn column_positions_take_two_integer_world_coordinates() {
        assert_eq!(ArgumentType::ColumnPos.parser_id(), 9);
        let mut reader = StringReader::new("~1 -20 rest");
        let Value::Vec2([x, z]) = ArgumentType::ColumnPos.parse(&mut reader).unwrap() else {
            panic!("a column position is a Vec2");
        };
        assert!(x.relative && x.value == 1.0);
        assert!(!z.relative && z.value == -20.0);
        assert_eq!(reader.remaining(), " rest");
        // 整数坐标不加 0.5，也不认小数。
        // Integer coordinates are not centred and reject decimals.
        let mut reader = StringReader::new("1.5 2");
        assert!(ArgumentType::ColumnPos.parse(&mut reader).is_err());
        let mut reader = StringReader::new("7");
        let error = ArgumentType::ColumnPos.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.pos2d.incomplete");
        assert_eq!(reader.cursor(), 0);
        let mut reader = StringReader::new("^ ^");
        assert_eq!(
            ArgumentType::ColumnPos.parse(&mut reader).unwrap_err().key,
            "argument.pos.mixed"
        );
    }

    #[test]
    fn swing_animations_parse_by_name_and_keep_the_cursor_after_a_bad_word() {
        assert_eq!(ArgumentType::SwingAnimation.parser_id(), 60);
        let mut reader = StringReader::new("stab 5");
        assert_eq!(
            ArgumentType::SwingAnimation.parse(&mut reader).unwrap(),
            Value::String("stab".to_owned())
        );
        assert_eq!(reader.remaining(), " 5");
        let mut reader = StringReader::new("poke");
        let error = ArgumentType::SwingAnimation.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.swing_animation.invalid");
        assert_eq!(error.args, [crate::ErrorArg::Text("poke".into())]);
        assert_eq!(reader.cursor(), 4);
        let mut out = Vec::new();
        ArgumentType::SwingAnimation.suggest("", &[], &mut out);
        assert_eq!(out, SWING_ANIMATIONS);
    }

    #[test]
    fn resource_selectors_read_a_wildcard_pattern_and_namespace_it() {
        let selector = ArgumentType::ResourceSelector {
            registry: "minecraft:test_instance",
        };
        assert_eq!(selector.parser_id(), 48);
        // `readPattern` 读标识符字符和 `*`、`?`，遇到空格停；没有冒号时补 `minecraft:`。
        // `readPattern` takes identifier characters, `*` and `?`, stopping at a space; without
        // a colon `minecraft:` is prepended.
        let mut reader = StringReader::new("*:*pas? 3");
        assert_eq!(
            selector.parse(&mut reader).unwrap(),
            Value::String("*:*pas?".to_owned())
        );
        assert_eq!(reader.remaining(), " 3");
        let mut reader = StringReader::new("always_*");
        assert_eq!(
            selector.parse(&mut reader).unwrap(),
            Value::String("minecraft:always_*".to_owned())
        );
        // 注册表里没有匹配时在解析期报错，游标留在模式后面（`createWithContext(reader)`）。
        // No match in the registry fails while parsing, the cursor left after the pattern
        // (`createWithContext(reader)`).
        let mut reader = StringReader::new("probe:* 3");
        let error = selector.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.resource_selector.not_found");
        assert_eq!(
            error.args,
            [
                crate::ErrorArg::Text("probe:*".into()),
                crate::ErrorArg::Text("minecraft:test_instance".into())
            ]
        );
        assert_eq!(reader.remaining(), " 3");
        // 空模式也照读（官方不拦），补上命名空间后没有匹配。
        // An empty pattern is read too (vanilla does not stop it) and matches nothing once
        // namespaced.
        let mut reader = StringReader::new("!x");
        let error = selector.parse(&mut reader).unwrap_err();
        assert_eq!(
            error.args[0],
            crate::ErrorArg::Text("minecraft:".to_owned())
        );
        assert_eq!(reader.cursor(), 0);
    }

    #[test]
    fn uuids_parse_like_java_from_string_and_keep_the_cursor_on_failure() {
        assert_eq!(ArgumentType::Uuid.parser_id(), 61);
        let mut reader = StringReader::new("dd12be42-52a9-4a91-a8a1-11c01849e498 x");
        assert_eq!(
            ArgumentType::Uuid.parse(&mut reader).unwrap(),
            Value::String("dd12be42-52a9-4a91-a8a1-11c01849e498".to_owned())
        );
        assert_eq!(reader.remaining(), " x");
        // `UUID.fromString` 不要求每段的长度。
        // `UUID.fromString` does not require group lengths.
        let mut reader = StringReader::new("1-2-3-4-5");
        assert_eq!(
            ArgumentType::Uuid.parse(&mut reader).unwrap(),
            Value::String("00000001-0002-0003-0004-000000000005".to_owned())
        );
        for bad in [
            "1-2-3-4",
            "1-2-3-4-5-6",
            "-1-2-3-4",
            "zz",
            "1-2-3-4-12345678901234567",
        ] {
            let mut reader = StringReader::new(bad);
            let error = ArgumentType::Uuid.parse(&mut reader).unwrap_err();
            assert_eq!(error.key, "argument.uuid.invalid", "{bad}");
            assert_eq!(reader.cursor(), 0, "{bad}");
        }
    }

    #[test]
    fn entity_anchors_parse_and_report_the_bad_word() {
        assert_eq!(ArgumentType::EntityAnchor.parser_id(), 38);
        assert_eq!(
            ArgumentType::EntityAnchor.parser_name(),
            "minecraft:entity_anchor"
        );

        let mut reader = StringReader::new("eyes rest");
        assert_eq!(
            ArgumentType::EntityAnchor.parse(&mut reader).unwrap(),
            Value::EntityAnchor(crate::EntityAnchor::Eyes)
        );
        assert_eq!(reader.remaining(), " rest");

        let mut reader = StringReader::new("head");
        let error = ArgumentType::EntityAnchor.parse(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.anchor.invalid");
        assert_eq!(error.args, [crate::ErrorArg::Text("head".into())]);
        assert_eq!(reader.cursor(), 0);
    }

    #[test]
    fn game_profiles_parse_names_and_players_only_selectors() {
        assert_eq!(
            ArgumentType::GameProfile.parser_name(),
            "minecraft:game_profile"
        );
        let mut reader = StringReader::new("Kitten some reason");
        assert_eq!(
            ArgumentType::GameProfile.parse(&mut reader).unwrap(),
            Value::GameProfile(GameProfileInput::Name("Kitten".to_owned()))
        );
        assert_eq!(reader.remaining(), " some reason");

        let mut reader = StringReader::new("@a rest");
        let Value::GameProfile(GameProfileInput::Selector(selector)) =
            ArgumentType::GameProfile.parse(&mut reader).unwrap()
        else {
            panic!("选择器应该解析成 GameProfileInput::Selector");
        };
        assert!(!selector.includes_entities);
        assert!(selector.uses_selectors);
        assert_eq!(reader.remaining(), " rest");

        // 官方 `GameProfileArgument.parse`：`includesEntities()` 就报错，`@s` 也是；光标不回退。
        // Vanilla `GameProfileArgument.parse` fails on `includesEntities()`, `@s` included,
        // without moving the cursor back.
        for (input, end) in [("@e", 2), ("@s", 2), ("@e[type=cow] x", 12)] {
            let mut reader = StringReader::new(input);
            assert_eq!(
                ArgumentType::GameProfile
                    .parse(&mut reader)
                    .unwrap_err()
                    .key,
                "argument.player.entities"
            );
            assert_eq!(reader.cursor(), end, "{input}");
        }
    }

    #[test]
    fn suggestions_filter_by_prefix() {
        let mut out = Vec::new();
        ArgumentType::GameMode.suggest("cr", &[], &mut out);
        assert_eq!(out, ["creative"]);
        let mut out = Vec::new();
        ArgumentType::Entity {
            single: true,
            players_only: true,
        }
        .suggest("", &["Steve", "Alex"], &mut out);
        assert_eq!(out, ["Steve", "Alex"]);
    }
}
