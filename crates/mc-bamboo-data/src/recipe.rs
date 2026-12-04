//! 配方的数据结构和官方数据包导出的那张表。
//!
//! 表在 [`crate::recipes`]，条目顺序就是官方注册表的顺序：查找时取第一条匹配的，先后由它决定。
//! 这里只放数据，匹配逻辑在 `mc-bamboo-recipes`。
//!
//! 物品组件在这个版本里还是不透明的字节。需要读组件的特殊配方只能记下结构，
//! 组件相关的判断留给以后，见 [`RecipeKind`] 各个变体的说明。

/// 一个配方原料：官方的 `Ingredient`，展开后的物品 ID。
///
/// 官方存的是 `HolderSet<Item>`，可以是一个物品列表，也可以是一个物品标签。
/// 标签已经展开成物品 ID，`tag` 留下名字：网络上的 `HolderSet` 编码对标签只写名字。
/// `items` 按 ID 升序排列、没有重复，查找用二分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ingredient<'a> {
    /// 原料本来是一个标签时才有，比如 `minecraft:planks`。
    pub tag: Option<&'a str>,
    pub items: &'a [i32],
    /// 和 `items` 同一批物品，按官方 `HolderSet` 自己的顺序：直接列出的按数据包里写的先后，
    /// 标签按展开的先后。网络编码和配方书显示按这个顺序写。
    ///
    /// The same items as `items`, in official `HolderSet` order: listed items in data pack
    /// order, tags in expansion order. Network encoding and recipe book displays use it.
    pub order: &'a [i32],
}

impl<'a> Ingredient<'a> {
    /// 官方的 `Ingredient.test`：物品在展开后的列表里。
    pub fn test(&self, item: i32) -> bool {
        self.items.binary_search(&item).is_ok()
    }

    /// 官方的 `Ingredient.isEmpty`：一个物品都没有的原料不参与放置。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// 默认物品栈带 `max_damage` 和 `damage` 组件的物品。
///
/// 官方的 `RepairItemRecipe` 要求两个输入都有这两个组件；原版物品里有 `max_damage`
/// 的都同时有 `damage`，所以查这张表就够了。表按 ID 升序。
pub fn is_damageable(item: i32) -> bool {
    crate::recipes::DAMAGEABLE.binary_search(&item).is_ok()
}

/// 默认物品栈带 `dye` 组件的物品。染色、烟花之星、烟花之星褪色都要求染料物品有它。
pub fn has_dye_component(item: i32) -> bool {
    crate::recipes::DYED.binary_search(&item).is_ok()
}

/// 一个配方的产物，官方的 `ItemStackTemplate`。
///
/// `components` 是模板自带组件补丁，按官方 `DataComponentPatch.STREAM_CODEC`
/// 编码的字节，由 `mc-bamboo-protocol` 解码；空切片表示没有组件改动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stack<'a> {
    pub item: i32,
    pub count: i32,
    pub components: &'a [u8],
}

/// 酿造原料和可选的药水内容条件。
/// A brewing ingredient and its optional potion contents predicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PotionIngredient<'a> {
    pub item: Ingredient<'a>,
    pub potions: PotionFilter<'a>,
}

/// 内置药水集合可直接按 ID 匹配。完整谓词还要求栈上存在药水内容组件。
/// Core potion sets can test the id directly. Full predicates require the contents component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PotionFilter<'a> {
    Any,
    Potions(&'a [i32]),
    Contents(&'a PotionContentsFilter<'a>),
}

/// 约束基础药水与其全部效果。
/// Constraints on the base potion and all of its effects.
#[derive(Debug, PartialEq, Eq)]
pub struct PotionContentsFilter<'a> {
    pub potions: Option<&'a [i32]>,
    pub contains: &'a [&'a [PotionEffectFilter]],
    pub counts: &'a [(&'a [PotionEffectFilter], (i32, i32))],
    pub size: (i32, i32),
}

/// 单个效果实例的匹配条件。
/// Match conditions for a single effect instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PotionEffectFilter {
    pub effect: i32,
    pub amplifier: (i32, i32),
    pub duration: (i32, i32),
    pub ambient: Option<bool>,
    pub visible: Option<bool>,
}

/// 烹饪类配方的种类，对应官方的四个 `RecipeType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CookingKind {
    Smelting,
    Blasting,
    Smoking,
    Campfire,
}

/// `FireworkExplosion.Shape` 的序列化名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FireworkShape {
    SmallBall,
    LargeBall,
    Star,
    Creeper,
    Burst,
}

impl FireworkShape {
    /// 官方的序列化名。
    pub const fn name(self) -> &'static str {
        match self {
            Self::SmallBall => "small_ball",
            Self::LargeBall => "large_ball",
            Self::Star => "star",
            Self::Creeper => "creeper",
            Self::Burst => "burst",
        }
    }
}

/// 一个配方。`id` 是官方的配方键，比如 `minecraft:oak_planks`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recipe<'a> {
    pub id: &'a str,
    /// 官方 `Recipe.group()`：配方书把同组的配方叠成一格。空串是不分组。
    ///
    /// Official `Recipe.group()`: the recipe book stacks a group into one button. Empty
    /// means no group.
    pub group: &'a str,
    /// 官方 `Recipe.recipeBookCategory()`。
    pub category: BookCategory,
    /// 官方 `Recipe.showNotification()`：学会时右上角弹不弹提示。
    ///
    /// Official `Recipe.showNotification()`: whether learning it shows a toast.
    pub notification: bool,
    pub kind: RecipeKind<'a>,
}

/// 官方的 `RecipeBookCategory`，判别值就是注册表 ID。
///
/// Official `RecipeBookCategory`; the discriminant is the registry id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BookCategory {
    CraftingBuildingBlocks = 0,
    CraftingRedstone = 1,
    CraftingEquipment = 2,
    CraftingMisc = 3,
    FurnaceFood = 4,
    FurnaceBlocks = 5,
    FurnaceMisc = 6,
    BlastFurnaceBlocks = 7,
    BlastFurnaceMisc = 8,
    SmokerFood = 9,
    Stonecutter = 10,
    Smithing = 11,
    Campfire = 12,
}

impl BookCategory {
    /// `minecraft:recipe_book_category` 注册表里的 ID。
    ///
    /// The id in the `minecraft:recipe_book_category` registry.
    pub const fn id(self) -> i32 {
        self as i32
    }
}

impl<'a> Recipe<'a> {
    /// 配方类型，对应官方的 `Recipe.getType()`。
    pub fn recipe_type(&self) -> RecipeType {
        self.kind.recipe_type()
    }

    /// 这个配方固定给出的产物。酿造的输出需要组件，只有物品和数量在这里。
    ///
    /// 修复物品、纹饰、地图放大的产物要看输入才知道，返回 `None`。
    pub fn result(&self) -> Option<Stack<'a>> {
        self.kind.result()
    }
}

/// 官方的 `RecipeType`。数字是注册表 ID，和客户端配方书无关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecipeType {
    Crafting,
    Smelting,
    Blasting,
    Smoking,
    CampfireCooking,
    Stonecutting,
    Smithing,
    Brewing,
}

/// 官方的 `RecipeSerializer` 分出来的配方种类。
///
/// 需要物品组件的特殊配方只做了结构检查：
/// 装饰罐、烟花火箭、烟花之星、淡色烟花之星、染色、浸染、转化是完整判断；
/// 旗帜复制、书复制、地图放大、修复物品、盾牌装饰读不到组件，见各变体的注释。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecipeKind<'a> {
    /// `ShapedRecipe`。`pattern` 已经按 `ShapedRecipePattern` 裁掉空行空列，
    /// `width * height == pattern.len()`，`None` 的格子必须空着。
    Shaped {
        width: u8,
        height: u8,
        pattern: &'a [Option<Ingredient<'a>>],
        result: Stack<'a>,
    },
    /// `ShapelessRecipe`。
    Shapeless {
        ingredients: &'a [Ingredient<'a>],
        result: Stack<'a>,
    },
    /// `TransmuteRecipe`（羊毛染色、床、箱子、陶罐……）。
    /// `result_item == None` 表示产物沿用输入物品（地图复制）。
    Transmute {
        input: Ingredient<'a>,
        material: Ingredient<'a>,
        min_material: i32,
        max_material: i32,
        result_item: Option<i32>,
        result_count: i32,
        result_components: &'a [u8],
        add_material_count: bool,
    },
    /// `DyeRecipe`：皮革盔甲染色。
    Dye {
        target: Ingredient<'a>,
        dye: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `ImbueRecipe`：药箭，3x3 摆满，中心是药水。
    Imbue {
        source: Ingredient<'a>,
        material: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// 烧炼、高炉、烟熏炉、营火。
    Cooking {
        kind: CookingKind,
        ingredient: Ingredient<'a>,
        result: Stack<'a>,
        experience: f32,
        time: i32,
    },
    /// `StonecutterRecipe`：同一输入可能有多个，按注册表顺序。
    Stonecutting {
        ingredient: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `SmithingTransformRecipe`：下界合金升级之类。
    SmithingTransform {
        template: Option<Ingredient<'a>>,
        base: Ingredient<'a>,
        addition: Option<Ingredient<'a>>,
        result: Stack<'a>,
    },
    /// `SmithingTrimRecipe`：产物要写纹饰组件，这里只记图案名。
    SmithingTrim {
        template: Ingredient<'a>,
        base: Ingredient<'a>,
        addition: Ingredient<'a>,
        pattern: &'a str,
    },
    /// `BrewingRecipe`。
    Brewing {
        input: PotionIngredient<'a>,
        reagent: PotionIngredient<'a>,
        result: Stack<'a>,
    },
    /// `FireworkRocketRecipe`：一个壳、最多三个燃料、若干烟花之星。
    FireworkRocket {
        shell: Ingredient<'a>,
        fuel: Ingredient<'a>,
        star: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `FireworkStarRecipe`。`shapes` 是形状 → 决定形状的原料。
    FireworkStar {
        shapes: &'a [(FireworkShape, Ingredient<'a>)],
        trail: Ingredient<'a>,
        twinkle: Ingredient<'a>,
        fuel: Ingredient<'a>,
        dye: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `FireworkStarFadeRecipe`：给烟花之星加褪色。
    FireworkStarFade {
        target: Ingredient<'a>,
        dye: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `MapExtendingRecipe`：地图书扩展。官方先找带 `MAP_ID` 的地图，再查存档的缩放等级。
    /// 原版 `filled_map` 没有默认的 `MAP_ID`，默认物品栈永远匹配不上，结果恒为 false。
    /// `result_item == None` 表示沿用输入的地图。
    MapExtending {
        map: Ingredient<'a>,
        material: Ingredient<'a>,
        result_item: Option<i32>,
        result_count: i32,
        result_components: &'a [u8],
    },
    /// `BannerDuplicateRecipe`：两个同色旗帜，一个带图案一个不带。
    /// 原版旗帜的 `BANNER_PATTERNS` 默认是空图案，所以默认物品栈永远凑不齐“带图案的源”，
    /// 匹配结果恒为 false；这里仍照官方结构写，等组件能读以后就是完整实现。
    BannerDuplicate {
        banner: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `BookCloningRecipe`：成书复制。原版成书的 `WRITTEN_BOOK_CONTENT` 没有默认值，
    /// 默认物品栈永远找不到源，匹配结果恒为 false；结构照官方保留。
    BookCloning {
        source: Ingredient<'a>,
        material: Ingredient<'a>,
        min_generation: i32,
        max_generation: i32,
        result: Stack<'a>,
    },
    /// `ShieldDecorationRecipe`：盾牌加旗帜图案。官方只要求另一格是空图案的盾牌，
    /// 默认物品栈的 `BANNER_PATTERNS` 都是空的，所以匹配可以完整做到。
    ShieldDecoration {
        banner: Ingredient<'a>,
        target: Ingredient<'a>,
        result: Stack<'a>,
    },
    /// `RepairItemRecipe`：两个同名、数量 1、带 `max_damage` 和 `damage` 的物品。
    /// 用 [`is_damageable`] 判断，默认物品栈上可以完整匹配。
    RepairItem,
    /// `DecoratedPotRecipe`：四块陶片放在田字格里。
    DecoratedPot {
        back: Ingredient<'a>,
        left: Ingredient<'a>,
        right: Ingredient<'a>,
        front: Ingredient<'a>,
        result: Stack<'a>,
    },
}

impl<'a> RecipeKind<'a> {
    /// 官方 `!Recipe.isSpecial()`：能进配方书的配方。动态合成（烟花、旗帜复制、修复……）和
    /// 酿造是特殊配方。
    ///
    /// Official `!Recipe.isSpecial()`: recipes that can enter the recipe book. Dynamic
    /// crafting (fireworks, banner copying, repair, ...) and brewing are special.
    pub const fn is_learnable(&self) -> bool {
        !matches!(
            self,
            Self::Brewing { .. }
                | Self::FireworkRocket { .. }
                | Self::FireworkStar { .. }
                | Self::FireworkStarFade { .. }
                | Self::MapExtending { .. }
                | Self::BannerDuplicate { .. }
                | Self::BookCloning { .. }
                | Self::ShieldDecoration { .. }
                | Self::RepairItem
                | Self::DecoratedPot { .. }
        )
    }

    /// 对应官方的 `Recipe.getType()`。
    pub fn recipe_type(&self) -> RecipeType {
        match self {
            Self::Shaped { .. }
            | Self::Shapeless { .. }
            | Self::Transmute { .. }
            | Self::Dye { .. }
            | Self::Imbue { .. }
            | Self::FireworkRocket { .. }
            | Self::FireworkStar { .. }
            | Self::FireworkStarFade { .. }
            | Self::MapExtending { .. }
            | Self::BannerDuplicate { .. }
            | Self::BookCloning { .. }
            | Self::ShieldDecoration { .. }
            | Self::RepairItem
            | Self::DecoratedPot { .. } => RecipeType::Crafting,
            Self::Cooking { kind, .. } => match kind {
                CookingKind::Smelting => RecipeType::Smelting,
                CookingKind::Blasting => RecipeType::Blasting,
                CookingKind::Smoking => RecipeType::Smoking,
                CookingKind::Campfire => RecipeType::CampfireCooking,
            },
            Self::Stonecutting { .. } => RecipeType::Stonecutting,
            Self::SmithingTransform { .. } | Self::SmithingTrim { .. } => RecipeType::Smithing,
            Self::Brewing { .. } => RecipeType::Brewing,
        }
    }

    /// 不看输入就能确定的产物。
    pub fn result(&self) -> Option<Stack<'a>> {
        match *self {
            Self::Shaped { result, .. }
            | Self::Shapeless { result, .. }
            | Self::Dye { result, .. }
            | Self::Imbue { result, .. }
            | Self::Cooking { result, .. }
            | Self::Stonecutting { result, .. }
            | Self::SmithingTransform { result, .. }
            | Self::Brewing { result, .. }
            | Self::FireworkRocket { result, .. }
            | Self::FireworkStar { result, .. }
            | Self::FireworkStarFade { result, .. }
            | Self::BannerDuplicate { result, .. }
            | Self::BookCloning { result, .. }
            | Self::ShieldDecoration { result, .. }
            | Self::DecoratedPot { result, .. } => Some(result),
            Self::Transmute { .. }
            | Self::MapExtending { .. }
            | Self::SmithingTrim { .. }
            | Self::RepairItem => None,
        }
    }
}
