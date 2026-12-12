//! `BaseCommandBlock.performCommand` 里命令方块和命令方块矿车共用的那一段：
//! 带着 `CloseableCommandBlockSource`（或 `CommandSource.NULL`）跑一条命令，
//! 收下发给来源的输出、数成功的分支。
//!
//! 来源用一个占位的 [`PlayerId`] 表示：矿车是它的实体 ID，命令方块是 [`BLOCK_SOURCE`]。
//! 命令框架在反馈、权限、显示名这几处问这里，认出正在执行的命令方块来源。
//!
//! The part of `BaseCommandBlock.performCommand` shared by command blocks and command
//! minecarts: run one command with a `CloseableCommandBlockSource` (or `CommandSource.NULL`),
//! capture the output sent to the source and count successful branches. The source is a
//! placeholder [`PlayerId`]: the cart's entity id, or [`BLOCK_SOURCE`] for a command block.
//! The command framework asks here for feedback, permission and display names.

use std::cell::RefCell;

use mc_bamboo_protocol::text::Component;

use crate::{command::source, inbound::PlayerId, region::Region};

/// 命令方块来源的占位 ID。玩家 ID 从 1 起、实体 ID 从 `FIRST_ENTITY_ID` 起、控制台是
/// `i32::MIN`，都取不到这个值；命令方块不会嵌套执行，一个就够。
///
/// The placeholder id of a command block source. Player ids start at 1, entity ids at
/// `FIRST_ENTITY_ID` and the console is `i32::MIN`, so none of them reach it; command blocks
/// never run nested, so one id is enough.
pub(crate) const BLOCK_SOURCE: PlayerId = PlayerId(i32::MIN + 1);

/// 谁在执行：决定 `getDisplayName` 怎么取。
///
/// Who is running: decides how `getDisplayName` is found.
#[derive(Clone)]
pub(crate) enum Owner {
    /// 命令方块矿车：按实体现取名字。
    ///
    /// A command minecart: the name is read from the entity.
    Minecart,
    /// 命令方块：`BaseCommandBlock.getName()`，自定义名或者 `@`。
    ///
    /// A command block: `BaseCommandBlock.getName()`, the custom name or `@`.
    Block(Component),
}

struct Output {
    id: PlayerId,
    owner: Owner,
    origin: mc_bamboo_core::BlockPos,
    track_output: bool,
    last: Option<Component>,
    successes: i32,
}

thread_local! {
    static OUTPUT: RefCell<Option<Output>> = const { RefCell::new(None) };
}

/// 跑完一条命令收下来的东西。
///
/// What one command run captured.
pub(crate) struct Captured {
    /// 回调里成功的次数（官方 `successCount++`）。
    ///
    /// Successful callbacks (official `successCount++`).
    pub(crate) successes: i32,
    /// 最后一条发给来源的消息，已经带上 `[HH:mm:ss] ` 前缀；`TrackOutput` 为假时没有。
    ///
    /// The last message sent to the source, already prefixed with `[HH:mm:ss] `; none
    /// when `TrackOutput` is false.
    pub(crate) last: Option<Component>,
}

/// 以 `id` 为来源、`source` 为位置朝向跑 `run`，期间这个来源的输出和成功都记在这里。
///
/// Run `run` as source `id` placed at `source`, recording that source's output and
/// successes meanwhile.
pub(crate) fn capture(
    id: PlayerId,
    owner: Owner,
    track_output: bool,
    source: source::Source,
    run: impl FnOnce(),
) -> Captured {
    let previous = OUTPUT.replace(Some(Output {
        id,
        owner,
        origin: mc_bamboo_core::BlockPos::containing(source.position),
        track_output,
        last: None,
        successes: 0,
    }));
    source::with_override(id, source, run);
    let output = OUTPUT.replace(previous);
    output.map_or(
        Captured {
            successes: 0,
            last: None,
        },
        |output| Captured {
            successes: output.successes,
            last: output.last,
        },
    )
}

/// 来源是不是正在执行的命令方块或命令矿车；是的话给出它的 `TrackOutput`。
///
/// Whether the source is a running command block or cart, and its `TrackOutput` if so.
pub(crate) fn tracks_output(id: PlayerId) -> Option<bool> {
    OUTPUT.with(|output| {
        output
            .borrow()
            .as_ref()
            .filter(|output| output.id == id)
            .map(|output| output.track_output)
    })
}

/// 来源经 execute 改过位置，结果仍写回最初的方块。
/// Execution can move the source while its output still belongs to the original block.
pub(crate) fn block_origin() -> Option<mc_bamboo_core::BlockPos> {
    OUTPUT.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|out| out.id == BLOCK_SOURCE)
            .map(|out| out.origin)
    })
}

/// 延迟完成的命令仍将输出交给发起它的方块或矿车。
/// Keep the output receiver of a block or cart command that will finish later.
pub(crate) fn output_receiver(id: PlayerId) -> Option<(Owner, bool)> {
    OUTPUT.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|output| output.id == id)
            .map(|output| (output.owner.clone(), output.track_output))
    })
}

/// `CloseableCommandBlockSource.sendSystemMessage`：收下发给来源的消息。`TrackOutput` 为假时
/// 来源是 `CommandSource.NULL`，消息丢掉。不是命令方块来源时返回 `false`。
///
/// `CloseableCommandBlockSource.sendSystemMessage`: accept a message sent to the source.
/// With `TrackOutput` false the source is `CommandSource.NULL` and the message is dropped.
/// Returns `false` when the source is not a command block source.
pub(crate) fn capture_output(id: PlayerId, message: &Component) -> bool {
    OUTPUT.with(|output| {
        let mut output = output.borrow_mut();
        let Some(output) = output.as_mut().filter(|output| output.id == id) else {
            return false;
        };
        if output.track_output {
            let stamp = chrono::Local::now().format("%H:%M:%S");
            output.last = Some(Component::text(format!("[{stamp}] ")).extra(message.clone()));
        }
        true
    })
}

/// 命令结果回调的 `successCount++`：数一个成功的分支。
///
/// The result callback's `successCount++`: count one successful branch.
pub(crate) fn record_success(id: PlayerId) {
    OUTPUT.with(|output| {
        if let Some(output) = output
            .borrow_mut()
            .as_mut()
            .filter(|output| output.id == id)
        {
            output.successes = output.successes.wrapping_add(1);
        }
    });
}

/// 分叉的后一条命令可以读到前一条的回调。只交出这一次，收尾时不重复计数。
/// A later fork can read the previous callback. Drain it once to avoid counting it again.
pub(crate) fn branch_succeeded(region: &mut Region, id: PlayerId) {
    OUTPUT.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(output) = slot.as_mut().filter(|output| output.id == id) else {
            return;
        };
        let captured = Captured {
            successes: 1,
            last: output.last.take(),
        };
        match output.owner {
            Owner::Block(_) => crate::command_block::finish_output(region, output.origin, captured),
            Owner::Minecart => {
                region.entities.with_mut(id.0, |entity| {
                    if let mc_bamboo_blocks::entity::EntityKind::Minecart(cart) = &mut entity.kind
                        && let Some(base) = &mut cart.command_block
                    {
                        crate::minecart_command::finish_output(base, captured);
                    }
                });
            }
        }
    });
}

/// 来源的 `getDisplayName`：矿车按实体取，命令方块是 `getName()`。
///
/// The source's `getDisplayName`: the cart's entity name, or the block's `getName()`.
pub(crate) fn display_name(region: &Region, id: PlayerId) -> Component {
    let block = OUTPUT.with(|output| {
        output
            .borrow()
            .as_ref()
            .filter(|output| output.id == id)
            .and_then(|output| match &output.owner {
                Owner::Block(name) => Some(name.clone()),
                Owner::Minecart => None,
            })
    });
    block.unwrap_or_else(|| crate::minecart_command::display_name(region, id))
}

/// `"Searge".equalsIgnoreCase(command)`。Java 逐个 UTF-16 单元比：相同，或者转大写后相同，
/// 或者大写再转小写后相同都算，所以 `ſearge`（U+017F 的大写是 `S`）也算。
///
/// `"Searge".equalsIgnoreCase(command)`. Java compares UTF-16 units one by one and accepts the
/// same unit, the same upper case, or the same lower case of the upper case, so `ſearge`
/// (U+017F upper-cases to `S`) matches too.
pub(crate) fn is_searge(command: &str) -> bool {
    const SEARGE: &str = "Searge";
    /// Java 的 `Character.toUpperCase` / `toLowerCase` 是一对一映射；映射成多个字符的不算。
    /// Java's single-unit case mapping; a mapping to several characters does not count.
    fn single(mut mapped: impl Iterator<Item = char>) -> Option<char> {
        match (mapped.next(), mapped.next()) {
            (Some(only), None) => Some(only),
            _ => None,
        }
    }
    command.chars().count() == SEARGE.len()
        && command.chars().zip(SEARGE.chars()).all(|(got, want)| {
            let upper = single(got.to_uppercase());
            got == want
                || upper == Some(want.to_ascii_uppercase())
                || upper.and_then(|upper| single(upper.to_lowercase()))
                    == Some(want.to_ascii_lowercase())
        })
}
