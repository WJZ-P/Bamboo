//! `ChunkRedstone` 里对应官方方块实体的那几项 ⇄ NBT 键。
//!
//! 火把抖动表官方不存（`RedstoneTorchBlock.RECENT_TOGGLES` 是 static WeakHashMap，
//! 见 `docs/m3-storage.md` S9），所以这里不写 `torch_toggles`。

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::registries::block_entity_type as kinds;
use mc_bamboo_nbt::Tag;

use super::{
    block_entity::crafter_disabled_slots,
    tag::{self, Result, put},
};
use crate::{ArchiveRedstone, LecternFacts, RedstoneEntry};

/// 写合成器/唱片机时需要游戏层和方块状态补的两项。
#[derive(Debug, Clone, Copy, Default)]
pub struct RedstoneFacts {
    /// 唱片机第一格有没有唱片；没有唱片时官方不写 `ticks_since_song_started`。
    ///
    /// Whether the jukebox holds a disc; without one vanilla writes no
    /// `ticks_since_song_started`.
    pub jukebox_has_record: bool,
    /// 方块状态 `TRIGGERED`；官方 `CrafterBlockEntity.addTriggered` 写 0 或 1。
    pub crafter_triggered: bool,
}

/// 按位置排好的表里 `pos` 那一项，有几项时是最前面那个。
/// The entry of `pos` in a list sorted by position, the first of several.
fn at<T>(list: &[(BlockPos, T)], pos: BlockPos) -> Option<&T> {
    let index = list.partition_point(|(at, _)| *at < pos);
    list.get(index)
        .filter(|(at, _)| *at == pos)
        .map(|(_, value)| value)
}

/// 按位置把红石记忆写进方块实体条目。一个位置只写属于它那种方块实体的键。
pub fn write_redstone(
    pos: BlockPos,
    id: &str,
    memory: &ArchiveRedstone<'_>,
    facts: RedstoneFacts,
) -> Result<Vec<(String, Tag)>> {
    let mut out = Vec::new();
    let kind = kinds::by_name(id);
    if kind == Some(kinds::COMPARATOR) {
        let signal = at(memory.comparator_outputs, pos).map_or(0, |signal| *signal);
        put(&mut out, "OutputSignal", Tag::Int(signal));
    }
    if id == "minecraft:chiseled_bookshelf" {
        let slot =
            at(memory.bookshelf_slots, pos).map_or(-1, |slot| i32::try_from(*slot).unwrap_or(-1));
        put(&mut out, "last_interacted_slot", Tag::Int(slot));
    }
    if id == "minecraft:test_block" {
        let powered = memory.test_blocks_powered.binary_search(&pos).is_ok();
        put(&mut out, "powered", Tag::Byte(i8::from(powered)));
    }
    // `saveAdditional` 只在 `getSong() != null`（还在放）时写计时：放完了的唱片留在里面也不写。
    // `saveAdditional` writes the timer only while `getSong() != null` (still playing); a disc
    // left in after its song ended writes none.
    if id == "minecraft:jukebox"
        && facts.jukebox_has_record
        && let Some(&ticks) = at(memory.jukebox_playing, pos)
    {
        put(&mut out, "ticks_since_song_started", Tag::Long(ticks));
    }
    if id == "minecraft:crafter" {
        let mask = at(memory.crafter_disabled, pos).map_or(0, |mask| *mask);
        let remaining = at(memory.crafter_crafting, pos).map_or(0, |remaining| *remaining);
        put(&mut out, "crafting_ticks_remaining", Tag::Int(remaining));
        put(&mut out, "disabled_slots", crafter_disabled_slots(mask));
        put(
            &mut out,
            "triggered",
            Tag::Int(i32::from(facts.crafter_triggered)),
        );
    }
    Ok(out)
}

/// 从一条官方方块实体 NBT 还原红石记忆。没有可建模的状态时返回空列表。
pub fn read_redstone(pos: BlockPos, id: &str, tag: &Tag) -> Vec<RedstoneEntry> {
    let mut out = Vec::new();
    match id {
        "minecraft:comparator" => out.push(RedstoneEntry::Comparator {
            pos,
            signal: tag::int_or(tag, "OutputSignal", 0),
        }),
        "minecraft:chiseled_bookshelf" => {
            let slot = tag::int_or(tag, "last_interacted_slot", -1);
            if let Ok(slot) = usize::try_from(slot) {
                out.push(RedstoneEntry::Bookshelf { pos, slot });
            }
        }
        "minecraft:jukebox" => {
            // `loadAdditional`：存着 `ticks_since_song_started`、唱片又带 `JukeboxSong.fromStack`
            // 认得出的歌，才 `setSongWithoutPlaying`。
            // `loadAdditional`: only `ticks_since_song_started` together with a disc whose song
            // `JukeboxSong.fromStack` resolves resumes it through `setSongWithoutPlaying`.
            let ticks = match tag::field(tag, "ticks_since_song_started") {
                Some(Tag::Long(value)) => Some(*value),
                Some(Tag::Int(value)) => Some(i64::from(*value)),
                _ => None,
            };
            let playable = tag::field(tag, "RecordItem")
                .and_then(|record| {
                    mc_bamboo_protocol::components::archive::slots::decode_item(record).ok()
                })
                .is_some_and(|stack| crate::block_container::has_jukebox_playable(&stack));
            if let Some(ticks) = ticks
                && playable
            {
                out.push(RedstoneEntry::Jukebox { pos, ticks });
            }
        }
        "minecraft:test_block" => {
            if matches!(tag::field(tag, "powered"), Some(Tag::Byte(value)) if *value != 0) {
                out.push(RedstoneEntry::TestBlockPowered { pos });
            }
        }
        "minecraft:crafter" => {
            let mut mask = 0u16;
            for slot in tag::int_array(tag, "disabled_slots") {
                if (0..9).contains(&slot) {
                    mask |= 1 << slot;
                }
            }
            let remaining = tag::int_or(tag, "crafting_ticks_remaining", 0);
            out.push(RedstoneEntry::CrafterDisabled { pos, mask });
            out.push(RedstoneEntry::CrafterCrafting { pos, remaining });
        }
        "minecraft:lectern" => {
            let page = tag::int_or(tag, "Page", 0);
            if let Some(_book) = tag::field(tag, "Book") {
                out.push(RedstoneEntry::Lectern {
                    pos,
                    facts: LecternFacts {
                        page,
                        // 页数和是否有内容由书重新算，游戏层读入时补。
                        page_count: 0,
                        has_content: true,
                    },
                });
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{components::archive::slots::encode_item, item::ItemStack};

    use super::*;

    const POS: BlockPos = BlockPos::new(1, 64, 2);

    fn jukebox(item: Option<i32>, ticks: Option<i64>) -> Tag {
        let mut fields = Vec::new();
        if let Some(item) = item {
            let record = encode_item(&ItemStack::new(item, 1)).expect("唱片编得出");
            fields.push(("RecordItem".to_owned(), record));
        }
        if let Some(ticks) = ticks {
            fields.push(("ticks_since_song_started".to_owned(), Tag::Long(ticks)));
        }
        Tag::Compound(fields)
    }

    /// `JukeboxBlockEntity.loadAdditional`：唱片带歌、又存着计时才接着放；只有唱片（放完了存的盘）
    /// 或者唱片放不出歌时不在放。
    ///
    /// `JukeboxBlockEntity.loadAdditional`: only a disc with a song plus a saved timer resumes;
    /// a disc alone (saved after the song ended) or a stack without a song does not play.
    #[test]
    fn a_jukebox_resumes_only_a_song_with_a_saved_timer() {
        assert_eq!(
            read_redstone(
                POS,
                "minecraft:jukebox",
                &jukebox(Some(items::MUSIC_DISC_CAT), Some(42))
            ),
            vec![RedstoneEntry::Jukebox {
                pos: POS,
                ticks: 42
            }]
        );
        for tag in [
            jukebox(Some(items::MUSIC_DISC_CAT), None),
            jukebox(Some(items::STONE), Some(42)),
            jukebox(None, Some(42)),
        ] {
            assert!(read_redstone(POS, "minecraft:jukebox", &tag).is_empty());
        }
    }

    /// `saveAdditional`：在放时写当前计时，不在放（红石表里没有）时不写。
    ///
    /// `saveAdditional`: the current timer while playing, nothing once it stopped.
    #[test]
    fn a_jukebox_writes_its_timer_only_while_playing() {
        let facts = RedstoneFacts {
            jukebox_has_record: true,
            crafter_triggered: false,
        };
        let mut memory = crate::ChunkRedstone::default();
        let written = write_redstone(POS, "minecraft:jukebox", &memory.archive_entries(), facts)
            .expect("写得出");
        assert!(written.is_empty());
        memory.extend_from_archive([RedstoneEntry::Jukebox {
            pos: POS,
            ticks: 77,
        }]);
        let written = write_redstone(POS, "minecraft:jukebox", &memory.archive_entries(), facts)
            .expect("写得出");
        assert_eq!(
            written,
            vec![("ticks_since_song_started".to_owned(), Tag::Long(77))]
        );
    }

    /// 盘上的顺序是乱的也查得到，同一格有两项时用先来的。
    /// Entries are found whatever their order on disk, the first of two for one cell.
    #[test]
    fn entries_are_found_in_any_order() {
        let cell = |x| BlockPos::new(x, 64, 0);
        let signals = [(9, 1), (2, 2), (7, 3), (2, 4), (-5, 5)];
        let mut memory = crate::ChunkRedstone::default();
        memory.extend_from_archive(signals.map(|(x, signal)| RedstoneEntry::Comparator {
            pos: cell(x),
            signal,
        }));
        for (x, expected) in [(9, 1), (2, 2), (7, 3), (-5, 5), (0, 0), (10, 0)] {
            let written = write_redstone(
                cell(x),
                "minecraft:comparator",
                &memory.archive_entries(),
                RedstoneFacts::default(),
            )
            .unwrap();
            assert_eq!(written, [("OutputSignal".to_owned(), Tag::Int(expected))]);
        }
    }
}
