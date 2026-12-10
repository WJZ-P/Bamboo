use super::*;
use mc_bamboo_core::{Hand, Vec3, sign::SignTextSlot};

#[cold]
#[inline(never)]
pub(crate) fn use_block(
    r: &mut Region,
    id: PlayerId,
    packet: &crate::interaction::UseItemOn,
) -> bool {
    dispatch(
        r,
        abi::UseBlock {
            header: header::<abi::UseBlock>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(packet.pos),
            face: packet.face as u8,
            hand: packet.hand as u8,
            item: r.players[&id].inventory.held(packet.hand).item,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn use_air(r: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let p = &r.players[&id];
    dispatch(
        r,
        abi::UseAir {
            header: header::<abi::UseAir>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(BlockPos::containing(p.position())),
            hand: hand as u8,
            item: p.inventory.held(hand).item,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn use_entity(r: &mut Region, id: PlayerId, entity: i32, pos: Vec3, hand: Hand) -> bool {
    dispatch(
        r,
        abi::UseEntity {
            header: header::<abi::UseEntity>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(BlockPos::containing(pos)),
            entity,
            hand: hand as u8,
            item: r.players[&id].inventory.held(hand).item,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn sign_edit(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    side: SignTextSlot,
    lines: &[String; 4],
) -> bool {
    dispatch(
        r,
        abi::SignEdit {
            header: header::<abi::SignEdit>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(pos),
            side: side as u8,
            first: abi::Str::borrowed(&lines[0]),
            second: abi::Str::borrowed(&lines[1]),
            third: abi::Str::borrowed(&lines[2]),
            fourth: abi::Str::borrowed(&lines[3]),
        },
    )
}
