//! Immutable display slots. The plugin owns the meaning of every icon.
use super::*;
use mc_bamboo_plugin::abi::{self, Status};
use std::sync::atomic::{AtomicI32, Ordering};

// Vanilla uses 1..=100. Use a separate VarInt range so an old close or
// click cannot address a new window when the vanilla counter wraps.
const FIRST: i32 = 1 << 20;
static NEXT: AtomicI32 = AtomicI32::new(FIRST);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Chest {
    owner: usize,
    user: u64,
    pub(super) icons: Vec<ItemStack>,
    clicking: bool,
    response: Option<String>,
}

impl Chest {
    pub(super) fn valid(&self, r: &Region, id: PlayerId) -> bool {
        r.players
            .get(&id)
            .is_some_and(|p| !p.health.is_dead_or_dying())
            && r.plugins
                .as_ref()
                .and_then(|p| p.session.hooks.plugins().get(self.owner))
                .is_some_and(|p| !p.disabled())
    }
}

pub(crate) fn active(r: &Region, id: PlayerId) -> bool {
    r.menus
        .get(&id)
        .is_some_and(|m| matches!(m.target, Target::Virtual(_)))
}

pub(crate) fn stale_close(r: &Region, id: PlayerId, container: i32) -> bool {
    (container >= FIRST || active(r, id))
        && !r
            .menus
            .get(&id)
            .is_some_and(|m| m.container_id == container)
}

pub(crate) fn open(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    title: &str,
    icons: Vec<ItemStack>,
    user: u64,
) -> Result<i32, Status> {
    if title.is_empty() || title.len() > 512 || title.chars().any(char::is_control) {
        return Err(Status::INVALID);
    }
    let size = icons.len();
    let kind = match size {
        9 => menu::GENERIC_9X1,
        18 => menu::GENERIC_9X2,
        27 => menu::GENERIC_9X3,
        36 => menu::GENERIC_9X4,
        45 => menu::GENERIC_9X5,
        54 => menu::GENERIC_9X6,
        _ => return Err(Status::INVALID),
    };
    // Never displace real crafting inputs or a carried item.
    if r.players[&id].health.is_dead_or_dying()
        || !r.players[&id].inventory_cursor.carried().is_empty()
        || crate::lectern::menu_open(r, id)
        || r.menus.get(&id).is_some_and(|m| {
            !matches!(&m.target, Target::Virtual(c) if c.owner == owner && !c.clicking)
                || !m.carried().is_empty()
        })
    {
        return Err(Status::REFUSED);
    }
    if r.hook_mask & (1 << abi::CONTAINER_OPEN) != 0 {
        let local = r.plugins.as_mut().ok_or(Status::UNAVAILABLE)?;
        if local.opening_chest {
            return Err(Status::REFUSED);
        }
        local.opening_chest = true;
        let veto = crate::plugin::container_open(r, id, kind);
        r.plugins.as_mut().ok_or(Status::UNAVAILABLE)?.opening_chest = false;
        if veto {
            return Err(Status::REFUSED);
        }
    }
    close_menu(r, id);
    let container_id = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| Status::UNAVAILABLE)?;
    let target = Target::Virtual(Box::new(Chest {
        owner,
        user,
        icons,
        clicking: false,
        response: None,
    }));
    let mut menu = Menu::new(container_id, ContainerKind::Chest, target, size);
    r.links.send(
        id,
        &OpenScreen {
            container_id,
            menu_type: kind,
            title: &Component::text(title),
        },
    );
    broadcast_full_state(r, id, &mut menu);
    r.menus.insert(id, menu);
    Ok(container_id)
}

fn owned(r: &mut Region, id: PlayerId, owner: usize, container: i32) -> Result<&mut Chest, Status> {
    if let Some(menu) = r.menus.get_mut(&id)
        && menu.container_id == container
        && let Target::Virtual(chest) = &mut menu.target
        && chest.owner == owner
    {
        return Ok(chest);
    }
    Err(Status::NOT_FOUND)
}

pub(crate) fn user(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    container: i32,
) -> Result<u64, Status> {
    Ok(owned(r, id, owner, container)?.user)
}

pub(crate) fn finish(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    container: i32,
    command: &str,
) -> Result<(), Status> {
    let chest = owned(r, id, owner, container)?;
    if !chest.clicking || chest.response.is_some() {
        return Err(Status::REFUSED);
    }
    if command.len() > 256
        || command.chars().any(char::is_control)
        || !command.is_empty() && (!command.starts_with('/') || command.trim().len() <= 1)
    {
        return Err(Status::INVALID);
    }
    chest.response = Some(command.to_owned());
    Ok(())
}

/// Consume all click modes here, never in the inventory transfer implementation.
/// Only direct clicks on configured icons dispatch. Client predictions are untrusted.
pub(crate) fn click(r: &mut Region, id: PlayerId, packet: &ClickPacket) -> Option<String> {
    let menu = r.menus.get_mut(&id)?;
    if menu.container_id != packet.container_id {
        return None;
    }
    let Target::Virtual(chest) = &mut menu.target else {
        return None;
    };
    if packet.state_id != menu.state_id
        || packet.input != ContainerInput::Pickup
        || !matches!(packet.button, 0 | 1)
        || chest
            .icons
            .get(packet.slot as usize)
            .is_none_or(ItemStack::is_empty)
        || !menu.carried.is_empty()
    {
        resend_current_menu(r, id);
        return None;
    }
    chest.clicking = true;
    let cancelled = crate::plugin::inventory_click(r, id, packet);
    let menu = r.menus.get_mut(&id)?;
    if menu.container_id != packet.container_id {
        return None;
    }
    let Target::Virtual(chest) = &mut menu.target else {
        return None;
    };
    chest.clicking = false;
    let response = chest.response.take();
    // Undo the vanilla client's predicted cursor and slot changes even if
    // the plugin was disabled or a later listener vetoed the action.
    resend_current_menu(r, id);
    if !still_valid(r, id, r.menus.get(&id)?) {
        close_menu(r, id);
        return None;
    }
    if cancelled {
        return None;
    }
    let command = response?;
    close_menu(r, id);
    command.strip_prefix('/').map(str::to_owned)
}
