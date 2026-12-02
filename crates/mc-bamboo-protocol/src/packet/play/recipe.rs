//! 配方相关的网络包，官方 26.3：配方同步、配方书和点配方摆料。
//!
//! `SlotDisplay` / `RecipeDisplay` / `RecipeDisplayEntry` 的字节由 `mc-bamboo-recipes` 编好
//! 传进来，协议层只写外面那一层。
//!
//! Recipe packets of official 26.3: recipe sync, the recipe book and placing a recipe.
//! The `SlotDisplay` / `RecipeDisplay` / `RecipeDisplayEntry` bytes come encoded from
//! `mc-bamboo-recipes`; this layer writes only the wrapper.

use mc_bamboo_data::packets::play::clientbound;

use crate::{
    codec::{DecodeError, Reader, write_bool, write_varint},
    packet::ClientboundPacket,
};

/// 官方 `RecipeBookType`，序号就是网络上的枚举值。
///
/// Official `RecipeBookType`; the ordinal is the wire value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipeBookType {
    Crafting = 0,
    Furnace = 1,
    BlastFurnace = 2,
    Smoker = 3,
}

impl RecipeBookType {
    /// 四种，按序号。
    ///
    /// All four, by ordinal.
    pub const ALL: [Self; 4] = [
        Self::Crafting,
        Self::Furnace,
        Self::BlastFurnace,
        Self::Smoker,
    ];

    /// 官方 `FriendlyByteBuf.readEnum`：越界是解码错误。
    ///
    /// Official `FriendlyByteBuf.readEnum`: out of range is a decode error.
    pub fn from_id(id: i32) -> Result<Self, DecodeError> {
        usize::try_from(id)
            .ok()
            .and_then(|index| Self::ALL.get(index))
            .copied()
            .ok_or(DecodeError::InvalidEnum(id))
    }
}

/// 官方 `RecipeBookSettings`：每种配方书的“打开”和“只显示能做的”，下标是
/// [`RecipeBookType`] 的序号。
///
/// Official `RecipeBookSettings`: per book type, "open" and "show craftable only",
/// indexed by the [`RecipeBookType`] ordinal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecipeBookSettings {
    pub open: [bool; 4],
    pub filtering: [bool; 4],
}

impl RecipeBookSettings {
    /// 官方 `RecipeBookSettings.STREAM_CODEC`：四种依次写“打开”“过滤”两个布尔值。
    ///
    /// Official `RecipeBookSettings.STREAM_CODEC`: open and filtering for each type in order.
    pub fn write(&self, out: &mut Vec<u8>) {
        for (open, filtering) in self.open.iter().zip(&self.filtering) {
            write_bool(out, *open);
            write_bool(out, *filtering);
        }
    }
}

/// 官方 `ClientboundUpdateRecipesPacket`，包体已经编好。
///
/// Official `ClientboundUpdateRecipesPacket`, body already encoded.
#[derive(Debug, Clone, Copy)]
pub struct UpdateRecipes<'a> {
    pub body: &'a [u8],
}

impl ClientboundPacket for UpdateRecipes<'_> {
    const ID: i32 = clientbound::UPDATE_RECIPES;

    fn write_body(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.body);
    }
}

/// 官方 `ClientboundRecipeBookSettingsPacket`。
#[derive(Debug, Clone, Copy)]
pub struct RecipeBookSettingsPacket {
    pub settings: RecipeBookSettings,
}

impl ClientboundPacket for RecipeBookSettingsPacket {
    const ID: i32 = clientbound::RECIPE_BOOK_SETTINGS;

    fn write_body(&self, out: &mut Vec<u8>) {
        self.settings.write(out);
    }
}

/// `ClientboundRecipeBookAddPacket.Entry` 的提示位：学会时弹提示。
///
/// The `ClientboundRecipeBookAddPacket.Entry` flag: show a toast.
pub const RECIPE_FLAG_NOTIFICATION: u8 = 1;
/// `ClientboundRecipeBookAddPacket.Entry` 的高亮位：配方书里标成新的。
///
/// The `ClientboundRecipeBookAddPacket.Entry` flag: highlight as new in the book.
pub const RECIPE_FLAG_HIGHLIGHT: u8 = 2;

/// 一条 `ClientboundRecipeBookAddPacket.Entry`：编好的 `RecipeDisplayEntry` 和标志位。
///
/// One `ClientboundRecipeBookAddPacket.Entry`: an encoded `RecipeDisplayEntry` and its
/// flags.
#[derive(Debug, Clone, Copy)]
pub struct RecipeBookEntry<'a> {
    pub contents: &'a [u8],
    pub flags: u8,
}

/// 官方 `ClientboundRecipeBookAddPacket`。`replace` 为真时客户端先清空配方书。
///
/// Official `ClientboundRecipeBookAddPacket`; with `replace` the client clears its book
/// first.
#[derive(Debug, Clone, Copy)]
pub struct RecipeBookAdd<'a> {
    pub entries: &'a [RecipeBookEntry<'a>],
    pub replace: bool,
}

impl ClientboundPacket for RecipeBookAdd<'_> {
    const ID: i32 = clientbound::RECIPE_BOOK_ADD;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.entries.len() as i32);
        for entry in self.entries {
            out.extend_from_slice(entry.contents);
            out.push(entry.flags);
        }
        write_bool(out, self.replace);
    }
}

/// 官方 `ClientboundRecipeBookRemovePacket`：要删的显示 ID。
///
/// Official `ClientboundRecipeBookRemovePacket`: the display ids to remove.
#[derive(Debug, Clone, Copy)]
pub struct RecipeBookRemove<'a> {
    pub ids: &'a [i32],
}

impl ClientboundPacket for RecipeBookRemove<'_> {
    const ID: i32 = clientbound::RECIPE_BOOK_REMOVE;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.ids.len() as i32);
        for &id in self.ids {
            write_varint(out, id);
        }
    }
}

/// 官方 `ClientboundPlaceGhostRecipePacket`：材料不够时让客户端在格子里画虚影。
/// `display` 是编好的 `RecipeDisplay`。
///
/// Official `ClientboundPlaceGhostRecipePacket`: with too few ingredients the client draws
/// a ghost recipe. `display` is an encoded `RecipeDisplay`.
#[derive(Debug, Clone, Copy)]
pub struct PlaceGhostRecipe<'a> {
    pub container_id: i32,
    pub display: &'a [u8],
}

impl ClientboundPacket for PlaceGhostRecipe<'_> {
    const ID: i32 = clientbound::PLACE_GHOST_RECIPE;

    fn write_body(&self, out: &mut Vec<u8>) {
        write_varint(out, self.container_id);
        out.extend_from_slice(self.display);
    }
}

/// `ServerboundRecipeBookChangeSettingsPacket` 的解码：枚举、打开、过滤。
///
/// Decode `ServerboundRecipeBookChangeSettingsPacket`: the enum, open, filtering.
pub(super) fn read_change_settings(
    reader: &mut Reader<'_>,
) -> Result<(RecipeBookType, bool, bool), DecodeError> {
    let book = RecipeBookType::from_id(reader.varint()?)?;
    let open = reader.bool()?;
    let filtering = reader.bool()?;
    Ok((book, open, filtering))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::test_util::{body, hex};

    /// 规格 `chat-join.md` 8.3 节的最小包体。
    ///
    /// The minimal bodies from `chat-join.md` section 8.3.
    #[test]
    fn minimal_bodies_match_the_spec() {
        assert_eq!(
            body(&RecipeBookSettingsPacket {
                settings: RecipeBookSettings::default()
            }),
            hex("00 00 00 00 00 00 00 00")
        );
        assert_eq!(
            body(&RecipeBookAdd {
                entries: &[],
                replace: true
            }),
            hex("00 01")
        );
        assert_eq!(body(&UpdateRecipes { body: &[0, 0] }), hex("00 00"));
    }

    #[test]
    fn settings_write_open_then_filtering_per_type() {
        let settings = RecipeBookSettings {
            open: [true, false, false, true],
            filtering: [false, true, false, true],
        };
        assert_eq!(
            body(&RecipeBookSettingsPacket { settings }),
            hex("01 00 00 01 00 00 01 01")
        );
        assert_eq!(
            body(&RecipeBookRemove { ids: &[3, 300] }),
            hex("02 03 ac 02")
        );
        let entries = [RecipeBookEntry {
            contents: &[7, 8],
            flags: RECIPE_FLAG_NOTIFICATION | RECIPE_FLAG_HIGHLIGHT,
        }];
        assert_eq!(
            body(&RecipeBookAdd {
                entries: &entries,
                replace: false
            }),
            hex("01 07 08 03 00")
        );
        assert_eq!(
            body(&PlaceGhostRecipe {
                container_id: 2,
                display: &[9]
            }),
            hex("02 09")
        );
        assert_eq!(RecipeBookType::from_id(3), Ok(RecipeBookType::Smoker));
        assert_eq!(RecipeBookType::from_id(4), Err(DecodeError::InvalidEnum(4)));
        assert_eq!(
            RecipeBookType::from_id(-1),
            Err(DecodeError::InvalidEnum(-1))
        );
    }
}
