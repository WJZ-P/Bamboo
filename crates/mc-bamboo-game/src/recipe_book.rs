//! 玩家的配方书：官方 `ServerRecipeBook` 的已知配方、待高亮配方和四种配方书的开关，存进玩家
//! 存档的 `recipeBook`，并照官方发给客户端。
//!
//! - 进服和 `/reload` 之后：`recipe_book_settings`，再一个 `replace` 的 `recipe_book_add`
//!   （官方 `sendInitialRecipeBook`）。
//! - `/recipe`、进度奖励（`AdvancementRewards.grant` → `awardRecipesByKey`）、合成和熔炉取出
//!   往里加，解锁新配方时照官方触发 `recipe_unlocked` 并发 `recipe_book_add`；`/recipe take`
//!   删掉并发 `recipe_book_remove`。
//! - 客户端的 `recipe_book_change_settings` 改开关，`recipe_book_seen_recipe` 取消高亮。
//!
//! 已知和高亮是按配方表下标的位集。官方两份都是身份哈希集合，初始配方书的条目顺序每次启动都不
//! 一样；这里按显示 ID 升序发，客户端照样一条条收下。
//!
//! The player's recipe book: the known and highlighted recipes of official
//! `ServerRecipeBook` plus the four book types' flags, saved as `recipeBook` in the player
//! data and sent to the client as vanilla does. Known and highlighted recipes are bit sets
//! over the recipe table. Vanilla keeps identity hash sets, so its initial book lists
//! entries in a different order every launch; Bamboo sends them by ascending display id.

use mc_bamboo_data::Recipe;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::play::{
    RECIPE_FLAG_HIGHLIGHT, RECIPE_FLAG_NOTIFICATION, RecipeBookAdd, RecipeBookEntry,
    RecipeBookRemove, RecipeBookSettings, RecipeBookSettingsPacket, RecipeBookType, UpdateRecipes,
};
use mc_bamboo_recipes::{RecipeDisplays, RecipeManager, RecipeSource};

use crate::{inbound::PlayerId, links::Links, region::Region};

/// `RecipeBookSettings.MAP_CODEC` 的字段名，按 [`RecipeBookType`] 的序号：打开、过滤。
///
/// The field names of `RecipeBookSettings.MAP_CODEC` by [`RecipeBookType`] ordinal: open,
/// filtering.
const SETTING_KEYS: [(&str, &str); 4] = [
    ("isGuiOpen", "isFilteringCraftable"),
    ("isFurnaceGuiOpen", "isFurnaceFilteringCraftable"),
    (
        "isBlastingFurnaceGuiOpen",
        "isBlastingFurnaceFilteringCraftable",
    ),
    ("isSmokerGuiOpen", "isSmokerFilteringCraftable"),
];

/// 配方表下标的位集。
///
/// A bit set over recipe table indices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RecipeSet {
    words: Vec<u64>,
}

impl RecipeSet {
    pub(crate) fn contains(&self, index: usize) -> bool {
        self.words
            .get(index / 64)
            .is_some_and(|word| word & (1 << (index % 64)) != 0)
    }

    /// 放进去；原来没有时返回真。
    ///
    /// Insert; true when it was not there before.
    fn insert(&mut self, index: usize) -> bool {
        let word = index / 64;
        if self.words.len() <= word {
            self.words.resize(word + 1, 0);
        }
        let bit = 1 << (index % 64);
        let fresh = self.words[word] & bit == 0;
        self.words[word] |= bit;
        fresh
    }

    /// 拿掉；原来有时返回真。
    ///
    /// Remove; true when it was there.
    fn remove(&mut self, index: usize) -> bool {
        let Some(word) = self.words.get_mut(index / 64) else {
            return false;
        };
        let bit = 1 << (index % 64);
        let present = *word & bit != 0;
        *word &= !bit;
        present
    }

    /// 按配方 ID 建一个集合，配方表里没有的跳过。
    ///
    /// Build a set from recipe ids, skipping ids missing from the recipe table.
    pub(crate) fn of_ids(ids: &[String]) -> Self {
        let manager = RecipeManager::global();
        let mut set = Self::default();
        for id in ids {
            if let Some(index) = manager.index(id) {
                set.insert(index);
            }
        }
        set
    }

    /// 从小到大。
    ///
    /// In ascending order.
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(word, &bits)| {
            (0..64)
                .filter(move |bit| bits & (1 << bit) != 0)
                .map(move |bit| word * 64 + bit)
        })
    }
}

/// 一名玩家的配方书。
///
/// One player's recipe book.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RecipeBook {
    pub(crate) source: RecipeSource,
    missing_known: Vec<String>,
    missing_highlight: Vec<String>,
    known: RecipeSet,
    highlight: RecipeSet,
    pub(crate) settings: RecipeBookSettings,
}

/// 官方 `Recipe.isSpecial()`：动态合成（烟花、旗帜复制、修复……）和酿造不进配方书。
///
/// Official `Recipe.isSpecial()`: dynamic crafting (fireworks, banner copying, repair, ...)
/// and brewing never enter the recipe book.
pub(crate) fn is_special(recipe: &Recipe) -> bool {
    mc_bamboo_recipes::is_special(recipe)
}

/// 官方 `RecipeManager.listDisplaysForRecipe` 给这个配方的显示条目数：特殊配方没有，
/// `TransmuteRecipe` 每个材料数一条，别的一条。
///
/// How many display entries official `RecipeManager.listDisplaysForRecipe` gives this
/// recipe: none for special recipes, one per material count for `TransmuteRecipe`, one
/// otherwise.
#[cfg(test)]
pub(crate) fn display_count(recipe: &Recipe) -> i32 {
    mc_bamboo_recipes::display_count(recipe) as i32
}

/// 按 ID 找配方（官方 `RecipeManager.byKey`）。
///
/// Find a recipe by id (official `RecipeManager.byKey`).
#[cfg(test)]
pub(crate) fn recipe(id: &str) -> Option<&'static Recipe<'static>> {
    RecipeManager::global().recipe(id)
}

/// 官方 `RecipeManager.getLearnableRecipes()`：全部非特殊配方。
///
/// Official `RecipeManager.getLearnableRecipes()`: every non-special recipe.
#[cfg(test)]
pub(crate) fn learnable() -> impl Iterator<Item = &'static Recipe<'static>> {
    RecipeManager::global()
        .all()
        .iter()
        .filter(|recipe| !is_special(recipe))
}

impl RecipeBook {
    /// 官方 `ServerRecipeBook.contains`。
    ///
    /// Official `ServerRecipeBook.contains`.
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.source
            .manager()
            .index(id)
            .is_some_and(|index| self.known.contains(index))
    }

    /// 已知配方的位集，`limited_crafting` 打开时菜单拿一份去查。
    ///
    /// The known set; menus take a copy to check under `limited_crafting`.
    pub(crate) fn known(&self) -> &RecipeSet {
        &self.known
    }

    /// 官方 `RecipeBook.setBookSetting`。
    ///
    /// Official `RecipeBook.setBookSetting`.
    pub(crate) fn set_book_setting(&mut self, book: RecipeBookType, open: bool, filtering: bool) {
        self.settings.open[book as usize] = open;
        self.settings.filtering[book as usize] = filtering;
    }

    /// 读 `recipeBook`，照官方 `Packed.CODEC` 和 `loadUntrusted`：两份列表必须在、元素必须是
    /// 合法的 ID，开关是数字（缺省假）；任何一项读不出来整本配方书作废（官方 `input.read`
    /// 返回空）。配方表里没有的 ID 跳过。
    ///
    /// Read `recipeBook` as official `Packed.CODEC` plus `loadUntrusted` do: both lists are
    /// required with valid ids, the flags are numbers (default false); any field that fails
    /// to decode drops the whole book (official `input.read` yields nothing). Ids missing
    /// from the recipe table are skipped.
    pub(crate) fn from_tag(tag: Option<&Tag>) -> Self {
        Self::read(tag, RecipeSource::default())
    }

    pub(crate) fn read(tag: Option<&Tag>, source: RecipeSource) -> Self {
        let mut book = Self::decode(tag, source.manager()).unwrap_or_default();
        book.source = source;
        book
    }

    pub(crate) fn migrate(&mut self, source: RecipeSource) {
        if self.source == source {
            return;
        }
        let old = self.source.manager();
        let new = source.manager();
        let rebind = |set: &mut RecipeSet, missing: &mut Vec<String>| {
            let mut next = RecipeSet::default();
            let names = std::mem::take(missing);
            for name in set
                .iter()
                .filter_map(|i| old.all().get(i).map(|r| r.id))
                .chain(names.iter().map(String::as_str))
            {
                if let Some(i) = new.index(name) {
                    next.insert(i);
                } else {
                    missing.push(name.to_owned());
                }
            }
            *set = next;
        };
        rebind(&mut self.known, &mut self.missing_known);
        rebind(&mut self.highlight, &mut self.missing_highlight);
        self.source = source;
    }

    fn decode(tag: Option<&Tag>, manager: &RecipeManager) -> Option<Self> {
        let Some(Tag::Compound(entries)) = tag else {
            return None;
        };
        let field = |name: &str| {
            entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        let ids = |value: Option<&Tag>| -> Option<RecipeSet> {
            let Some(Tag::List(items)) = value else {
                return None;
            };
            let mut set = RecipeSet::default();
            for item in items {
                let Tag::String(raw) = item else {
                    return None;
                };
                // 存档里是配方表里的写法，直接就查得到；查不到的才照官方规则解析（省略了
                // 命名空间、写错了）。解锁了全部配方的玩家有一千四百多条。
                // Saves spell ids as the table does, so they are found directly; only the rest
                // are parsed by the vanilla rules (no namespace, malformed). A player with
                // everything unlocked has over 1,400 of them.
                let index = match manager.index(raw) {
                    Some(index) => Some(index),
                    None => {
                        let id =
                            mc_bamboo_protocol::components::cursor::parse_identifier(raw).ok()?;
                        manager.index(&id)
                    }
                };
                if let Some(index) = index {
                    set.insert(index);
                }
            }
            Some(set)
        };
        let mut settings = RecipeBookSettings::default();
        for (book, (open, filtering)) in SETTING_KEYS.iter().enumerate() {
            settings.open[book] = flag(field(open))?;
            settings.filtering[book] = flag(field(filtering))?;
        }
        Some(Self {
            known: ids(field("recipes"))?,
            highlight: ids(field("toBeDisplayed"))?,
            settings,
            ..Default::default()
        })
    }

    /// 官方 `ServerRecipeBook.pack()` 经 `Packed.CODEC` 写出的 `recipeBook`：先是开着的开关
    /// （`optionalFieldOf(..., false)` 不写假），再是两份列表。
    ///
    /// The `recipeBook` official `ServerRecipeBook.pack()` writes through `Packed.CODEC`:
    /// the flags that are on first (`optionalFieldOf(..., false)` omits false), then the
    /// two lists.
    pub(crate) fn to_tag(&self) -> Tag {
        let recipes = self.source.manager().all();
        let list = |set: &RecipeSet, missing: &[String]| {
            Tag::List(
                set.iter()
                    .filter_map(|index| recipes.get(index))
                    .map(|recipe| Tag::String(recipe.id.to_owned()))
                    .chain(missing.iter().cloned().map(Tag::String))
                    .collect(),
            )
        };
        let mut entries = Vec::new();
        for (book, (open, filtering)) in SETTING_KEYS.iter().enumerate() {
            if self.settings.open[book] {
                entries.push(((*open).to_owned(), Tag::Byte(1)));
            }
            if self.settings.filtering[book] {
                entries.push(((*filtering).to_owned(), Tag::Byte(1)));
            }
        }
        entries.push(("recipes".to_owned(), list(&self.known, &self.missing_known)));
        entries.push((
            "toBeDisplayed".to_owned(),
            list(&self.highlight, &self.missing_highlight),
        ));
        Tag::Compound(entries)
    }
}

/// `Codec.BOOL.optionalFieldOf(name, false)`：没有是假，数字取低八位非零，别的读不出来。
///
/// `Codec.BOOL.optionalFieldOf(name, false)`: absent is false, a number is its low byte
/// being non-zero, anything else fails.
fn flag(value: Option<&Tag>) -> Option<bool> {
    let Some(value) = value else {
        return Some(false);
    };
    let byte = match value {
        Tag::Byte(value) => *value,
        Tag::Short(value) => *value as i8,
        Tag::Int(value) => *value as i8,
        Tag::Long(value) => *value as i8,
        Tag::Float(value) => *value as i32 as i8,
        Tag::Double(value) => *value as i32 as i8,
        _ => return None,
    };
    Some(byte != 0)
}

/// `ClientboundUpdateRecipesPacket`，进服和重载后发。
///
/// `ClientboundUpdateRecipesPacket`, sent on join and after a reload.
pub(crate) fn send_update_recipes(links: &mut Links, id: PlayerId, source: &RecipeSource) {
    links.send(
        id,
        &UpdateRecipes {
            body: source.displays().update_recipes_body(),
        },
    );
}

/// 显示 ID 和标志位换成编好的添加包条目。
///
/// Display ids with flags turned into encoded add packet entries.
fn add_entries<'a>(displays: &'a RecipeDisplays, added: &[(u32, u8)]) -> Vec<RecipeBookEntry<'a>> {
    added
        .iter()
        .filter_map(|&(display, flags)| {
            displays.entry(display as i32).map(|entry| RecipeBookEntry {
                contents: entry.entry_bytes(),
                flags,
            })
        })
        .collect()
}

/// 初始配方书的条目：已知配方的每个显示条目，不弹提示，高亮跟着待高亮集合。
///
/// The initial book's entries: every display entry of the known recipes, no toast, the
/// highlight following the highlighted set.
fn initial_entries(book: &RecipeBook) -> Vec<RecipeBookEntry<'_>> {
    let displays = book.source.displays();
    let entries: Vec<(u32, u8)> = book
        .known
        .iter()
        .flat_map(|recipe| {
            let flags = if book.highlight.contains(recipe) {
                RECIPE_FLAG_HIGHLIGHT
            } else {
                0
            };
            displays.ids_of(recipe).map(move |display| (display, flags))
        })
        .collect();
    add_entries(displays, &entries)
}

/// `addRecipes` 循环里的一步：没学过的非特殊配方记成已知并高亮，它的显示条目（提示位按配方、
/// 高亮位总是开）记进 `added`。新学会时返回真。
///
/// One step of the `addRecipes` loop: an unknown non-special recipe becomes known and
/// highlighted and its display entries (toast per recipe, always highlighted) go into
/// `added`. True when it was newly learned.
fn learn(book: &mut RecipeBook, recipe: &Recipe, added: &mut Vec<(u32, u8)>) -> bool {
    if is_special(recipe) {
        return false;
    }
    let manager = book.source.manager();
    let Some(index) = manager
        .index_of(recipe)
        .or_else(|| manager.index(recipe.id))
    else {
        if book.missing_known.iter().any(|id| id == recipe.id) {
            return false;
        }
        book.missing_known.push(recipe.id.to_owned());
        if !book.missing_highlight.iter().any(|id| id == recipe.id) {
            book.missing_highlight.push(recipe.id.to_owned());
        }
        return true;
    };
    if book.known.contains(index) {
        return false;
    }
    book.known.insert(index);
    book.highlight.insert(index);
    let flags = RECIPE_FLAG_HIGHLIGHT
        | if recipe.notification {
            RECIPE_FLAG_NOTIFICATION
        } else {
            0
        };
    added.extend(
        book.source
            .displays()
            .ids_of(index)
            .map(|display| (display, flags)),
    );
    true
}

/// `removeRecipes` 循环里的一步：已知的配方忘掉（连同高亮），显示 ID 记进 `removed`。
///
/// One step of the `removeRecipes` loop: a known recipe is forgotten (with its highlight)
/// and its display ids go into `removed`.
fn forget(book: &mut RecipeBook, recipe: &Recipe, removed: &mut Vec<i32>) {
    if let Some(index) = book.source.manager().index_of(recipe)
        && book.known.remove(index)
    {
        book.highlight.remove(index);
        removed.extend(
            book.source
                .displays()
                .ids_of(index)
                .map(|display| display as i32),
        );
    }
}

/// 官方 `ServerRecipeBook.sendInitialRecipeBook`：开关，再一个 `replace` 的全量添加包。
///
/// Official `ServerRecipeBook.sendInitialRecipeBook`: the flags, then one full `replace`
/// add packet.
pub(crate) fn send_initial(links: &mut Links, id: PlayerId, book: &RecipeBook) {
    links.send(
        id,
        &RecipeBookSettingsPacket {
            settings: book.settings,
        },
    );
    links.send(
        id,
        &RecipeBookAdd {
            entries: &initial_entries(book),
            replace: true,
        },
    );
}

/// 官方 `ServerRecipeBook.addRecipes`：逐个学会，每学会一个触发一次 `recipe_unlocked`，
/// 最后一个添加包发出这一批的显示条目。返回显示条目数。
///
/// Official `ServerRecipeBook.addRecipes`: learn each in turn, firing `recipe_unlocked`
/// per newly learned recipe, then one add packet carries the batch's display entries.
/// Returns the display entry count.
pub(crate) fn add_recipes<'a>(
    region: &mut Region,
    id: PlayerId,
    recipes: impl IntoIterator<Item = &'a Recipe<'a>>,
) -> i32 {
    let mut added: Vec<(u32, u8)> = Vec::new();
    for recipe in recipes {
        let Some(player) = region.players.get_mut(&id) else {
            break;
        };
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::RECIPE_DISCOVER) != 0
            && !is_special(recipe)
            && !player.recipe_book.contains(recipe.id)
            && !player
                .recipe_book
                .missing_known
                .iter()
                .any(|key| key == recipe.id)
            && crate::plugin::recipe_discover(
                &mut region.plugins,
                region.global.time.0,
                player,
                recipe.id,
            )
        {
            continue;
        }
        if learn(&mut player.recipe_book, recipe, &mut added) {
            crate::advancement_triggers::fire(
                region,
                id,
                "minecraft:recipe_unlocked",
                &serde_json::json!({ "recipe": recipe.id }),
            );
        }
    }
    if !added.is_empty() {
        region.links.send(
            id,
            &RecipeBookAdd {
                entries: &add_entries(region.global.data.recipe_source().displays(), &added),
                replace: false,
            },
        );
    }
    added.len() as i32
}

/// 官方 `ServerRecipeBook.removeRecipes`：已知的配方忘掉，把它们的显示 ID 发给客户端删掉。
/// 返回显示条目数。
///
/// Official `ServerRecipeBook.removeRecipes`: known recipes are forgotten and their
/// display ids go to the client for removal. Returns the display entry count.
pub(crate) fn remove_recipes<'a>(
    region: &mut Region,
    id: PlayerId,
    recipes: impl IntoIterator<Item = &'a Recipe<'a>>,
) -> i32 {
    let Some(player) = region.players.get_mut(&id) else {
        return 0;
    };
    let mut removed: Vec<i32> = Vec::new();
    for recipe in recipes {
        forget(&mut player.recipe_book, recipe, &mut removed);
    }
    if !removed.is_empty() {
        region.links.send(id, &RecipeBookRemove { ids: &removed });
    }
    removed.len() as i32
}

/// 官方 `ServerPlayer.awardRecipesByKey`：按 ID 找到配方再 `addRecipes`，找不到的跳过。
///
/// Official `ServerPlayer.awardRecipesByKey`: find each recipe by id and `addRecipes`;
/// unknown ids are skipped.
pub(crate) fn award_by_key(region: &mut Region, id: PlayerId, keys: &[String]) {
    let source = region.global.data.recipe_source();
    add_recipes(
        region,
        id,
        keys.iter().filter_map(|key| source.manager().recipe(key)),
    );
}

/// 官方 `handleRecipeBookChangeSettingsPacket`。
///
/// Official `handleRecipeBookChangeSettingsPacket`.
pub(crate) fn on_change_settings(
    region: &mut Region,
    id: PlayerId,
    book: RecipeBookType,
    open: bool,
    filtering: bool,
) {
    if let Some(player) = region.players.get_mut(&id) {
        player.recipe_book.set_book_setting(book, open, filtering);
    }
}

/// 官方 `handleRecipeBookSeenRecipePacket`：显示 ID 找得到就取消那个配方的高亮。
///
/// Official `handleRecipeBookSeenRecipePacket`: if the display id resolves, drop that
/// recipe's highlight.
pub(crate) fn on_seen_recipe(region: &mut Region, id: PlayerId, display: i32) {
    if let Some(player) = region.players.get_mut(&id)
        && let Some(entry) = player.recipe_book.source.displays().entry(display)
    {
        player.recipe_book.highlight.remove(entry.recipe);
    }
}

/// 官方 `PlayerList.reloadResources` 的后半：每名玩家先收 `update_recipes`，再收一遍初始配方书。
///
/// The second half of official `PlayerList.reloadResources`: every player gets
/// `update_recipes`, then the initial recipe book again.
pub(crate) fn resend_after_reload(region: &mut Region) {
    let source = region.global.data.recipe_source();
    for menu in region.menus.values_mut() {
        if let Some(station) = &mut menu.station {
            station.reload_recipes(source.clone());
        }
    }
    let Region { players, links, .. } = region;
    for (&id, player) in players.iter_mut() {
        player.recipe_book.migrate(source.clone());
        send_update_recipes(links, id, &source);
        send_initial(links, id, &player.recipe_book);
    }
}

/// 配方书对拍的一道题：开局的配方书，再依次 `addRecipes`、`removeRecipes`。
///
/// One recipe book oracle case: the starting book, then `addRecipes` and `removeRecipes`.
#[derive(Debug, Clone, Default)]
pub struct RecipeBookScene {
    pub known: Vec<String>,
    pub highlight: Vec<String>,
    pub open: [bool; 4],
    pub filtering: [bool; 4],
    pub award: Vec<String>,
    pub take: Vec<String>,
}

/// 一道配方书题的结果：发出的包（包 ID、包体）和两次调用的返回值。
///
/// A recipe book case's result: the packets sent (id, body) and both calls' return values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecipeBookReplay {
    pub packets: Vec<(i32, Vec<u8>)>,
    pub award_count: i32,
    pub take_count: i32,
}

/// 重放一道配方书题：初始配方书、`addRecipes`、`removeRecipes`、再一次初始配方书，和真实
/// 世界走同一套条目和包。
///
/// Replay one recipe book case: the initial book, `addRecipes`, `removeRecipes` and the
/// initial book again, with the same entries and packets as the live world.
pub fn replay_recipe_book(scene: &RecipeBookScene) -> RecipeBookReplay {
    use mc_bamboo_protocol::packet::ClientboundPacket;
    fn body<P: ClientboundPacket>(packet: &P) -> (i32, Vec<u8>) {
        let mut out = Vec::new();
        packet.write_body(&mut out);
        (P::ID, out)
    }
    let manager = RecipeManager::global();
    let mut book = RecipeBook {
        settings: RecipeBookSettings {
            open: scene.open,
            filtering: scene.filtering,
        },
        ..RecipeBook::default()
    };
    for id in &scene.known {
        if let Some(index) = manager.index(id) {
            book.known.insert(index);
        }
    }
    for id in &scene.highlight {
        if let Some(index) = manager.index(id) {
            book.highlight.insert(index);
        }
    }
    let mut replay = RecipeBookReplay::default();
    let initial = |book: &RecipeBook, replay: &mut RecipeBookReplay| {
        replay.packets.push(body(&RecipeBookSettingsPacket {
            settings: book.settings,
        }));
        replay.packets.push(body(&RecipeBookAdd {
            entries: &initial_entries(book),
            replace: true,
        }));
    };
    initial(&book, &mut replay);
    let mut added = Vec::new();
    for id in &scene.award {
        if let Some(recipe) = manager.recipe(id) {
            learn(&mut book, recipe, &mut added);
        }
    }
    if !added.is_empty() {
        replay.packets.push(body(&RecipeBookAdd {
            entries: &add_entries(book.source.displays(), &added),
            replace: false,
        }));
    }
    replay.award_count = added.len() as i32;
    let mut removed = Vec::new();
    for id in &scene.take {
        if let Some(recipe) = manager.recipe(id) {
            forget(&mut book, recipe, &mut removed);
        }
    }
    if !removed.is_empty() {
        replay
            .packets
            .push(body(&RecipeBookRemove { ids: &removed }));
    }
    replay.take_count = removed.len() as i32;
    initial(&book, &mut replay);
    replay
}

/// 存档里的 `recipeBook` 读进来再写出去，`player-data` 对拍用。
///
/// Read a saved `recipeBook` and write it back, for the `player-data` oracle.
pub fn replay_round_trip(tag: &Tag) -> Tag {
    RecipeBook::from_tag(Some(tag)).to_tag()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_data::recipes::RECIPES;

    #[test]
    fn live_book_rebinds_keys_and_restores_missing_highlights() {
        use mc_bamboo_recipes::{RecipeFile, RecipeRegistry};
        let source = |names: &[&str]| {
            let files: Vec<_> = names.iter().map(|id| RecipeFile {
                id: (*id).to_owned(), pack: "probe".into(),
                contents: br#"{"type":"minecraft:crafting_shapeless","ingredients":["minecraft:stick"],"result":{"id":"minecraft:diamond"}}"#.to_vec(),
            }).collect();
            RecipeSource::new(std::sync::Arc::new(
                RecipeRegistry::load(&files, &Default::default()).unwrap(),
            ))
        };
        let original = source(&["probe:a", "probe:b"]);
        let replacement = source(&["probe:b", "probe:c"]);
        let mut book = RecipeBook {
            source: original.clone(),
            ..Default::default()
        };
        book.known.insert(0);
        book.known.insert(1);
        book.highlight.insert(0);
        book.settings.open[0] = true;
        let initial = book.to_tag();
        book.migrate(replacement.clone());
        assert!(book.contains("probe:b"));
        assert!(!book.contains("probe:c"));
        assert_eq!(initial_entries(&book).len(), 1);
        assert_eq!(initial_entries(&book)[0].flags, 0);
        assert!(book.settings.open[0]);
        let disk = book.to_tag();
        let mut joined = RecipeBook::read(Some(&disk), replacement);
        joined.migrate(original.clone());
        assert!(!joined.contains("probe:a"));
        book.migrate(original);
        assert_eq!(book.to_tag(), initial);
        assert_eq!(initial_entries(&book)[0].flags, RECIPE_FLAG_HIGHLIGHT);
    }

    /// 官方 26.3 实测：`RecipeManager` 2042 个配方里可学的 1739 个，显示条目共 1746 个
    /// （`map_cloning` 一个配方 8 条）。
    ///
    /// Measured on official 26.3: 1739 of the 2042 `RecipeManager` recipes are learnable and
    /// they have 1746 display entries (`map_cloning` alone has 8).
    #[test]
    fn learnable_recipes_and_display_counts_match_the_official_manager() {
        assert_eq!(RECIPES.len(), 2042);
        assert_eq!(learnable().count(), 1739);
        assert_eq!(learnable().map(display_count).sum::<i32>(), 1746);
        assert_eq!(recipe("minecraft:map_cloning").map(display_count), Some(8));
        assert_eq!(recipe("minecraft:repair_item").map(display_count), Some(0));
    }

    #[test]
    fn the_saved_book_drops_unknown_recipes_and_keeps_the_flags() {
        let tag = Tag::Compound(vec![
            (
                "recipes".to_owned(),
                Tag::List(vec![
                    Tag::String("minecraft:crafting_table".to_owned()),
                    Tag::String("bamboo:gone".to_owned()),
                    // 没有命名空间的按 `minecraft` 补上。
                    Tag::String("stick".to_owned()),
                ]),
            ),
            (
                "toBeDisplayed".to_owned(),
                Tag::List(vec![Tag::String("minecraft:stick".to_owned())]),
            ),
            ("isGuiOpen".to_owned(), Tag::Byte(1)),
            ("isSmokerFilteringCraftable".to_owned(), Tag::Int(1)),
            ("isFurnaceGuiOpen".to_owned(), Tag::Byte(0)),
            ("unknown".to_owned(), Tag::Byte(1)),
        ]);
        let book = RecipeBook::from_tag(Some(&tag));
        assert!(book.contains("minecraft:crafting_table"));
        assert!(book.contains("minecraft:stick"));
        assert!(!book.contains("bamboo:gone"));
        assert_eq!(book.settings.open, [true, false, false, false]);
        assert_eq!(book.settings.filtering, [false, false, false, true]);
        // `crafting_table` 在 `stick` 前面（注册表顺序）。
        assert_eq!(
            book.to_tag(),
            Tag::Compound(vec![
                ("isGuiOpen".to_owned(), Tag::Byte(1)),
                ("isSmokerFilteringCraftable".to_owned(), Tag::Byte(1)),
                (
                    "recipes".to_owned(),
                    Tag::List(vec![
                        Tag::String("minecraft:crafting_table".to_owned()),
                        Tag::String("minecraft:stick".to_owned()),
                    ])
                ),
                (
                    "toBeDisplayed".to_owned(),
                    Tag::List(vec![Tag::String("minecraft:stick".to_owned())])
                ),
            ])
        );
        assert_eq!(
            RecipeBook::default().to_tag(),
            Tag::Compound(vec![
                ("recipes".to_owned(), Tag::List(Vec::new())),
                ("toBeDisplayed".to_owned(), Tag::List(Vec::new())),
            ])
        );
    }

    /// 官方 `Packed.CODEC` 读不出来时整本作废：缺列表、列表里不是字符串、ID 非法、开关不是数字。
    ///
    /// A book official `Packed.CODEC` cannot decode is dropped whole.
    #[test]
    fn an_undecodable_book_is_dropped_whole() {
        let lists = |known: Tag| {
            vec![
                ("recipes".to_owned(), known),
                ("toBeDisplayed".to_owned(), Tag::List(Vec::new())),
            ]
        };
        let stick = Tag::List(vec![Tag::String("minecraft:stick".to_owned())]);
        let good = RecipeBook::from_tag(Some(&Tag::Compound(lists(stick.clone()))));
        assert!(good.contains("minecraft:stick"));
        let missing = Tag::Compound(vec![("recipes".to_owned(), stick.clone())]);
        let not_string = Tag::Compound(lists(Tag::List(vec![Tag::Int(3)])));
        let bad_id = Tag::Compound(lists(Tag::List(vec![Tag::String("Bad Id".to_owned())])));
        let mut bad_flag = lists(stick);
        bad_flag.push(("isGuiOpen".to_owned(), Tag::String("yes".to_owned())));
        for tag in [missing, not_string, bad_id, Tag::Compound(bad_flag)] {
            assert_eq!(RecipeBook::from_tag(Some(&tag)), RecipeBook::default());
        }
    }

    #[test]
    fn recipe_sets_iterate_in_index_order() {
        let mut set = RecipeSet::default();
        assert!(set.insert(130));
        assert!(set.insert(3));
        assert!(!set.insert(3));
        assert!(set.contains(130));
        assert_eq!(set.iter().collect::<Vec<_>>(), vec![3, 130]);
        assert!(set.remove(130));
        assert!(!set.remove(130));
        assert!(!set.contains(500));
    }
}
