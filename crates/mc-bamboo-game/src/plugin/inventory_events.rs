use super::player_events::subject_event;
use super::*;

/// 菜单开在哪。 / Where a menu is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// 插件窗口、插件商人和物品栏。 / Plugin windows, plugin merchants and the inventory.
    Nowhere,
    /// 双箱报菜单里靠前的那一半。 / A double chest names the half listed first.
    Block(BlockPos),
    Entity(i32),
}
impl Place {
    pub(super) fn pos(self) -> abi::BlockPos {
        match self {
            Self::Block(pos) => position(pos),
            _ => abi::BlockPos::default(),
        }
    }
    pub(super) fn entity(self) -> Handle {
        match self {
            Self::Entity(id) => handle(PlayerId(id)),
            _ => 0,
        }
    }
}

#[cold]
#[inline(never)]
pub(crate) fn container_open(
    r: &mut Region,
    id: PlayerId,
    menu_type: i32,
    container: i32,
    place: Place,
) -> bool {
    dispatch(
        r,
        abi::ContainerOpen {
            header: header::<abi::ContainerOpen>(),
            player: handle(id),
            menu_type,
            dimension: r.dim.index() as u64,
            pos: place.pos(),
            container,
            entity: place.entity(),
        },
    )
}
#[cold]
#[inline(never)]
pub(crate) fn container_close(r: &mut Region, id: PlayerId, container: i32, place: Place) {
    let Some(p) = r.players.get(&id) else {
        return;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::ContainerClose {
            header: header::<abi::ContainerClose>(),
            player: handle(id),
            container,
            dimension: r.dim.index() as u64,
            pos: place.pos(),
            entity: place.entity(),
            ..Default::default()
        },
    );
}
#[cold]
#[inline(never)]
pub(crate) fn stonecutter_select(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    index: i32,
    item: i32,
    recipe: &str,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::StonecutterSelect {
            header: header::<abi::StonecutterSelect>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(pos),
            index,
            item,
            recipe: abi::Str::borrowed(recipe),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn loom_select(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    index: i32,
    pattern: i32,
    banner: i32,
    dye: i32,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::LoomSelect {
            header: header::<abi::LoomSelect>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(pos),
            index,
            pattern,
            banner,
            dye,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn rejects_trades(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    merchant: i32,
    offers: &[mc_bamboo_protocol::merchant::MerchantOffer],
    previous: &[i32],
    // 插件开的商人：开窗的插件和它给的值，别的插件看到 0。
    // A plugin merchant: the opening plugin and its cookie; others see zero.
    opener: Option<(usize, u64)>,
) -> bool {
    let Some(local) = local else { return false };
    offers
        .iter()
        .zip(previous)
        .enumerate()
        .any(|(index, (offer, before))| {
            (*before..offer.uses).any(|uses| {
                let a = &offer.base_cost_a;
                let (cost_b, count_b) = offer.cost_b.as_ref().map_or((0, 0), |b| (b.item, b.count));
                trade(
                    local,
                    now,
                    p,
                    opener.map(|(owner, _)| owner),
                    abi::PlayerTrade {
                        header: header::<abi::PlayerTrade>(),
                        player: handle(p.id),
                        merchant: handle(PlayerId(merchant)),
                        index: index as i32,
                        item: offer.result.item,
                        count: offer.result.count,
                        cost_a: a.item,
                        count_a: crate::merchant::cost_count(offer, a),
                        cost_b,
                        count_b,
                        uses,
                        user: opener.map_or(0, |(_, user)| user),
                    },
                )
            })
        })
}

fn trade(
    local: &IslandPlugins,
    now: i64,
    player: &Player,
    owner: Option<usize>,
    mut event: abi::PlayerTrade,
) -> bool {
    let mut call = Call {
        local: Some(&local.bridge),
        access: Access::Subject(player, None),
        now,
        chat: None,
        damage: None,
        server: None,
        stacks: None,
        effects: Vec::new(),
    };
    let to = |plugin, copy: &mut abi::PlayerTrade| {
        if Some(plugin) != owner {
            copy.user = 0;
        }
        true
    };
    unsafe {
        let hooks = &local.session.hooks;
        hooks.dispatch_to(to, &mut event, &mut call, local.lease.as_deref())
    };
    local.bridge.append(call.effects);
    event.header.flags & abi::CANCELLED != 0
}

#[cold]
#[inline(never)]
pub(crate) fn trade_select(
    r: &mut Region,
    id: PlayerId,
    merchant: i32,
    index: i32,
    result: &mc_bamboo_protocol::item::ItemStack,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::TradeSelect {
            header: header::<abi::TradeSelect>(),
            player: handle(id),
            merchant: handle(PlayerId(merchant)),
            index,
            item: result.item,
            count: result.count,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn enchant_item(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    item: i32,
    button: i32,
    required_level: i32,
    enchantments: usize,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::EnchantItem {
            header: header::<abi::EnchantItem>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(pos),
            item,
            button,
            required_level,
            enchantments: enchantments as i32,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn inventory_creative(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    slot: i16,
    stack: &mc_bamboo_protocol::item::ItemStack,
) -> bool {
    let (item, count) = if stack.is_empty() {
        (0, 0)
    } else {
        (stack.item, stack.count)
    };
    subject_event(
        local,
        now,
        p,
        abi::InventoryCreative {
            header: header::<abi::InventoryCreative>(),
            player: handle(p.id),
            slot: i32::from(slot),
            item,
            count,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn inventory_click(
    r: &mut Region,
    id: PlayerId,
    packet: &crate::menu::ClickPacket,
) -> bool {
    dispatch(
        r,
        abi::InventoryClick {
            header: header::<abi::InventoryClick>(),
            player: handle(id),
            container: packet.container_id,
            slot: i32::from(packet.slot),
            button: i32::from(packet.button),
            input: packet.input as i32,
        },
    )
}
#[cold]
#[inline(never)]
pub(crate) fn drop_item(r: &mut Region, id: PlayerId, item: i32, count: i32) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    drop_stack(&mut r.plugins, r.global.time.0, p, item, count)
}

#[cold]
#[inline(never)]
pub(crate) fn drop_stack(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    item: i32,
    count: i32,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::ItemDrop {
            header: header::<abi::ItemDrop>(),
            player: handle(p.id),
            item,
            count,
        },
    )
}
#[cold]
#[inline(never)]
pub(crate) fn pickup_item(
    r: &mut Region,
    id: PlayerId,
    entity: i32,
    item: i32,
    count: i32,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::ItemPickup {
            header: header::<abi::ItemPickup>(),
            player: handle(id),
            entity,
            item,
            count,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn held_slot_change(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    proposed: u8,
) -> bool {
    p.inventory.selected != proposed
        && subject_event(
            local,
            now,
            p,
            abi::HeldSlotChange {
                header: header::<abi::HeldSlotChange>(),
                player: handle(p.id),
                previous: p.inventory.selected,
                proposed,
            },
        )
}

#[cold]
#[inline(never)]
pub(crate) fn item_consume(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    hand: mc_bamboo_core::Hand,
    stack: &mc_bamboo_protocol::item::ItemStack,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::ItemConsume {
            header: header::<abi::ItemConsume>(),
            player: handle(p.id),
            hand: hand as u8,
            item: stack.item,
            count: stack.count,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn inventory_drag(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    container: i32,
    mode: i32,
    stack: &mc_bamboo_protocol::item::ItemStack,
    slots: &[u8],
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::InventoryDrag {
            header: header::<abi::InventoryDrag>(),
            player: handle(p.id),
            container,
            mode,
            item: stack.item,
            count: stack.count,
            slots: abi::Bytes::borrowed(slots),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn book_edit(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    slot: i32,
    pages: &[String],
    title: Option<&str>,
) -> bool {
    use mc_bamboo_protocol::components::book::MAX_PAGES;
    let mut views = [abi::Str::default(); MAX_PAGES];
    let Some(active) = views.get_mut(..pages.len()) else {
        return true;
    };
    for (view, text) in active.iter_mut().zip(pages) {
        *view = abi::Str::borrowed(text);
    }
    subject_event(
        local,
        now,
        p,
        abi::BookEdit {
            header: header::<abi::BookEdit>(),
            player: handle(p.id),
            slot,
            signing: u8::from(title.is_some()),
            title: abi::Str::borrowed(title.unwrap_or_default()),
            pages: active.as_ptr(),
            count: active.len(),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn lectern_take(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    item: i32,
    page: i32,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::LecternTake {
            header: header::<abi::LecternTake>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(pos),
            item,
            page,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn prepare_enchant(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    item: i32,
    data: &[i32],
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    let &[
        cost_0,
        cost_1,
        cost_2,
        _,
        clue_0,
        clue_1,
        clue_2,
        level_0,
        level_1,
        level_2,
    ] = data
    else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::PrepareEnchant {
            header: header::<abi::PrepareEnchant>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(pos),
            item,
            cost_0,
            cost_1,
            cost_2,
            clue_0,
            clue_1,
            clue_2,
            level_0,
            level_1,
            level_2,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn recipe_book_click(
    r: &mut Region,
    id: PlayerId,
    container: i32,
    display: i32,
    recipe: &str,
    use_max_items: bool,
) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::RecipeBookClick {
            header: header::<abi::RecipeBookClick>(),
            player: handle(id),
            container,
            display,
            recipe: abi::Str::borrowed(recipe),
            use_max_items: u8::from(use_max_items),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn recipe_discover(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    recipe: &str,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::RecipeDiscover {
            header: header::<abi::RecipeDiscover>(),
            player: handle(p.id),
            recipe: abi::Str::borrowed(recipe),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn swap_hands(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    main_slot: usize,
    off_slot: usize,
) -> bool {
    let main = &p.inventory.slots[main_slot];
    let off = &p.inventory.slots[off_slot];
    subject_event(
        local,
        now,
        p,
        abi::PlayerSwapHands {
            header: header::<abi::PlayerSwapHands>(),
            player: handle(p.id),
            main_hand: main.item,
            main_count: main.count,
            off_hand: off.item,
            off_count: off.count,
        },
    )
}
