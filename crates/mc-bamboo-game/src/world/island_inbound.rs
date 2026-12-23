//! 分离驱动下玩家的入站请求在岛自己的 tick 线程上处理（性能走查方案 17）。
//!
//! 主控以前在收包阶段按全局序号把所有玩家的请求逐条做完，移动校验、放置破坏引起的方块
//! 更新、容器点击都排在这一条串行段上。现在分离驱动（多岛的混合驱动和维度并行）下，主控
//! 收包时仍然按序号取出全部消息，但只自己做要它做的：进服、离开、聊天、命令、改规则、会话、
//! 客户端设置、改模式、重生、地图，以及主控那边还排着事的玩家。这一批里没有这些的玩家，他的
//! 请求原样放回他的队列交给岛（[`crate::inbound::PlayerInbox::hand_to_island`]），岛在自己
//! 这一刻的开头按序号做掉。所以聊天和命令还是在这一刻的收包阶段当场做，和齐步同一刻；
//! 同一名玩家的请求要么全在主控做、要么全在岛上做，先后不变。岛做的时候发现某条其实要主控
//! （比如前一条刚换上了地图），就把它和这名玩家后面的消息交还主控，下一刻做。
//!
//! 齐步驱动（精确模式）不走这里，和以前逐字节相同。分离驱动下的差别：交给岛的请求在主控
//! 这一刻收包之后的几步（按玩家新位置挂票、压测钩子）之后才做，挂票晚一刻（区块交付本来就
//! 晚一刻）；不同玩家的请求之间不再严格按全局序号交错（比如别人的命令先于这名玩家更早发出
//! 的移动生效）。玩家感觉不到。
//!
//! Inbound player requests handled on the island's own tick thread under the
//! detached drive (performance review, item 17). The master used to run every
//! player's requests in global order during its inbound phase, so movement
//! checks, block updates from placing and breaking, and container clicks all
//! sat on that one serial stretch. Under the detached drive (the hybrid drive
//! with several islands, and dimension-parallel) the master still drains every
//! message in order but only runs what needs it: joins, leaves, chat,
//! commands, game rules, chat sessions, client settings, game mode,
//! respawning, maps, and players it still holds work of. Players with none of
//! those in the batch get their requests put back on their queue for the
//! island ([`crate::inbound::PlayerInbox::hand_to_island`]), which runs them
//! in order at the start of its tick. Chat and commands therefore still run
//! in this tick's inbound phase, the same tick as lockstep; one player's
//! requests all run either on the master or on the island, in order. If the
//! island finds a request does need the master after all (a map was just put
//! in hand, say), it hands that one and the player's later messages back for
//! the next tick.
//!
//! The lockstep drive (exact mode) never comes here and is byte for byte as
//! before. Differences under the detached drive: island requests run after the
//! master's remaining tick-start steps (moving tickets to new positions, bench
//! hooks), so tickets follow a tick later (chunk delivery already lags a
//! tick); requests of different players no longer interleave strictly by
//! global number (another player's command can land before this player's
//! earlier move). Players cannot tell.

use std::collections::BTreeSet;

use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_core::Vec3;
use mc_bamboo_data::packets::play::serverbound;
use mc_bamboo_protocol::packet::play::{ClientCommandKind, PlayRequest};

use crate::{
    book, chat, chunk_tracking, entity_sync,
    inbound::{Inbound, PlayerId, Sequenced},
    interaction::{self, UseItemOn},
    inventory, lectern, menu, movement,
    region::Region,
    secure_chat, sign,
};

/// 这条请求要不要交给主控：要借别的岛的玩家（命令、聊天、会话、改规则、客户端设置、
/// 改模式）、可能换维度或者转旁观（重生）、或者写全局的地图表（拿着地图用、地图菜单）。
/// 其余的只碰这名玩家所在的岛。
///
/// Whether this request must go to the master: it borrows other islands'
/// players (commands, chat, chat sessions, game rules, client settings, game
/// mode), may change dimension or turn spectator (respawning), or writes the
/// global map store (using a map, the map menu). Everything else touches
/// only the player's island.
pub(crate) fn needs_master(region: &Region, player: PlayerId, request: &PlayRequest) -> bool {
    match request {
        // 测试实例方块的重置、保存、运行要放结构、碰全服的测试状态；查询留在岛上。
        // Resetting, saving and running a test instance block place structures and touch the
        // server-wide test state; queries stay on the island.
        PlayRequest::TestInstanceBlockAction(action) => {
            !crate::test_block_editor::is_query(action.action)
        }
        PlayRequest::SetStructureBlock(_)
        | PlayRequest::JigsawGenerate { .. }
        | PlayRequest::ChatCommand { .. }
        | PlayRequest::CommandSuggestion { .. }
        | PlayRequest::ChatSession(_)
        | PlayRequest::Chat { .. }
        | PlayRequest::SetGameRule { .. }
        | PlayRequest::ClientInformation(_)
        | PlayRequest::ChangeGameMode { .. }
        | PlayRequest::DebugSubscriptionRequest(_)
        | PlayRequest::ChangeDifficulty { .. }
        | PlayRequest::LockDifficulty { .. }
        // 旁观者传送要在全部维度里按 UUID 找实体，可能跨岛、跨维度。
        // A spectator teleport looks the UUID up in every dimension and may cross
        // islands and dimensions.
        | PlayRequest::TeleportToEntity { .. } => true,
        PlayRequest::ClientCommand { action } => *action == ClientCommandKind::PerformRespawn,
        PlayRequest::UseItemOn { hand, .. } => region
            .players
            .get(&player)
            .is_some_and(|p| crate::map::is_map_item(p.inventory.held(*hand).item)),
        PlayRequest::UseItem { hand, .. } => region
            .players
            .get(&player)
            .is_some_and(|p| p.inventory.held(*hand).item == mc_bamboo_data::items::MAP),
        PlayRequest::ContainerClick { container_id, .. } => {
            menu::is_map_menu_open(region, player, *container_id)
                || menu::virtual_chest::active(region, player)
        }
        _ => false,
    }
}

/// 岛这一刻的开头：按序号做主控交给它的请求。返回做了几条。
///
/// The start of an island's tick: run the requests the master handed it, in
/// order. Returns how many ran.
pub(crate) fn run(region: &mut Region) -> usize {
    let mut batch = Vec::new();
    for player in region.players.values() {
        player.inbox.take_for_island(&mut batch);
    }
    if batch.is_empty() {
        return 0;
    }
    crate::inbound::merge(&mut batch);
    let mut handled = 0;
    for Sequenced { seq, message } in batch {
        let Inbound::Request {
            player,
            request,
            in_flight,
        } = message
        else {
            // 主控只交请求。
            // The master hands over requests only.
            continue;
        };
        let Some(owner) = region.players.get(&player) else {
            continue;
        };
        // 前面有交还主控的，后面的也交还；这一条现在要主控了（前一条刚改了手里的东西），
        // 从它起交还。
        // After a hand-back the rest follows; a request that now needs the
        // master (an earlier one changed what is in hand) starts one.
        if owner.inbox.has_deferred() || needs_master(region, player, &request) {
            owner.inbox.defer(Sequenced {
                seq,
                message: Inbound::Request {
                    player,
                    request,
                    in_flight,
                },
            });
            continue;
        }
        // 被踢的玩家要等 `Leave` 才离开世界，这段时间它的请求都忽略（同主控）。
        // A kicked player stays until `Leave`; their requests are ignored meanwhile.
        if region.links.is_open(player) {
            crate::command::admin::note_action(region, player, &request);
            region.links.act_for(player);
            on_region_request(region, player, request);
            region.links.act_openly();
            handled += 1;
        }
        drop(in_flight);
    }
    handled
}

impl super::World {
    /// 分离驱动下收包：这一批里只有只碰本岛的请求的玩家（没有离开、没有要主控的请求、主控
    /// 那边也没排着他的事，人在停放着的岛上），他的请求放回他的队列交给岛；返回剩下要主控
    /// 自己做的，顺序不变。别的驱动下原样返回。
    ///
    /// Inbound under the detached drive: for players whose batch holds only
    /// island-only requests (no leave, nothing needing the master, no held
    /// work of theirs, on a parked island), put their requests back on their
    /// queue for the island; return what the master runs itself, in order.
    /// Other drives get the batch back untouched.
    pub(super) fn hand_requests_to_islands(&mut self, messages: Vec<Sequenced>) -> Vec<Sequenced> {
        if self.master.drive != crate::island::IslandDrive::Detached {
            return messages;
        }
        let mut master: BTreeSet<PlayerId> = BTreeSet::new();
        let mut island: BTreeSet<PlayerId> = BTreeSet::new();
        for Sequenced { message, .. } in &messages {
            match message {
                Inbound::Request {
                    player, request, ..
                } if !master.contains(player) => {
                    let local = !self.master.hybrid.holds(*player)
                        && self
                            .islands
                            .island_of_player(*player)
                            .filter(|&id| self.islands.is_parked(id))
                            .and_then(|id| self.islands.get(id))
                            .is_some_and(|parked| !needs_master(&parked.region, *player, request));
                    if local {
                        island.insert(*player);
                    } else {
                        island.remove(player);
                        master.insert(*player);
                    }
                }
                Inbound::Leave { player } => {
                    island.remove(player);
                    master.insert(*player);
                }
                _ => {}
            }
        }
        if island.is_empty() {
            return messages;
        }
        let mut rest = Vec::with_capacity(messages.len());
        for sequenced in messages {
            let target = match &sequenced.message {
                Inbound::Request { player, .. } if island.contains(player) => self
                    .islands
                    .island_of_player(*player)
                    .and_then(|id| self.islands.get(id))
                    .and_then(|parked| parked.region.players.get(player)),
                _ => None,
            };
            match target {
                Some(owner) => owner.inbox.hand_to_island(sequenced),
                None => rest.push(sequenced),
            }
        }
        rest
    }
}

/// 只碰这名玩家所在的岛的请求，主控和岛共用这一份。调用方先确认 [`needs_master`] 为假。
///
/// A request that touches only the player's island; the master and the
/// islands share this one copy. Callers check [`needs_master`] first.
pub(crate) fn on_region_request(region: &mut Region, player: PlayerId, request: PlayRequest) {
    region.blamed(Cause::Player, Some(player), |region| {
        take_request(region, player, request);
    });
}

fn take_request(region: &mut Region, player: PlayerId, request: PlayRequest) {
    debug_assert!(
        !needs_master(region, player, &request),
        "这条请求要交给主控"
    );
    match request {
        PlayRequest::CustomPayload { channel, data } => {
            crate::plugin::payload(region, player, &channel, &data)
        }
        PlayRequest::AcceptTeleportation {
            id,
            x,
            y,
            z,
            yaw,
            pitch,
        } => {
            let position = Vec3::new(x, y, z);
            movement::on_accept_teleportation(region, player, id, position, (yaw, pitch));
        }
        PlayRequest::MovePlayer {
            position,
            rotation,
            on_ground,
            horizontal_collision,
        } => movement::on_move_player(
            region,
            player,
            position,
            rotation,
            on_ground,
            horizontal_collision,
        ),
        PlayRequest::ChunkBatchReceived {
            desired_chunks_per_tick,
        } => chunk_tracking::on_chunk_batch_received(region, player, desired_chunks_per_tick),
        PlayRequest::ChatAck { offset } => secure_chat::on_ack(region, player, offset),
        // 这几种只有主控做得了（[`needs_master`]），走不到这里；这一行只是让匹配穷尽。
        //
        // Only the master can handle these ([`needs_master`]); they never get
        // here. This arm only makes the match exhaustive.
        PlayRequest::ChatSession(_)
        | PlayRequest::Chat { .. }
        | PlayRequest::SetGameRule { .. }
        | PlayRequest::ChatCommand { .. }
        | PlayRequest::CommandSuggestion { .. }
        | PlayRequest::ClientInformation(_)
        | PlayRequest::ChangeGameMode { .. }
        | PlayRequest::DebugSubscriptionRequest(_)
        | PlayRequest::ChangeDifficulty { .. }
        | PlayRequest::LockDifficulty { .. }
        | PlayRequest::TeleportToEntity { .. } => {}
        // 重生（`PERFORM_RESPAWN`）归主控，见 [`needs_master`]。
        // Respawning (`PERFORM_RESPAWN`) is the master's; see [`needs_master`].
        PlayRequest::ClientCommand { action } => {
            if action == ClientCommandKind::RequestGameRuleValues {
                crate::gamerules::on_request_values(region, player);
            } else {
                chat::on_client_command(region, player, action);
            }
        }
        PlayRequest::SetJigsawBlock(edit) => {
            crate::structure_editor::set_jigsaw(region, player, *edit)
        }
        PlayRequest::SetStructureBlock(edit) => {
            crate::structure_editor::set_structure(region, player, *edit)
        }
        PlayRequest::JigsawGenerate {
            pos,
            levels,
            keep_jigsaws,
        } => crate::structure_editor::generate(region, player, pos, levels, keep_jigsaws),
        PlayRequest::SetTestBlock { pos, mode, message } => {
            crate::test_block_editor::on_set_test_block(region, player, pos, mode, message);
        }
        PlayRequest::TestInstanceBlockAction(action) => {
            crate::test_block_editor::on_test_instance_action(region, player, *action);
        }
        PlayRequest::SetCommandBlock {
            pos,
            command,
            mode,
            track_output,
            conditional,
            automatic,
        } => crate::command_block::on_set(
            region,
            player,
            crate::command_block::CommandBlockEdit {
                pos,
                command,
                mode,
                track_output,
                conditional,
                automatic,
            },
        ),
        PlayRequest::SetCommandMinecart {
            entity_id,
            command,
            track_output,
        } => crate::minecart_command::on_set(region, player, entity_id, command, track_output),
        PlayRequest::PlayerInput { flags } => {
            entity_sync::on_player_input(region, player, flags);
        }
        PlayRequest::PlayerCommand { action, data } => {
            entity_sync::on_player_command(region, player, action, data);
        }
        PlayRequest::MoveVehicle {
            position,
            yaw,
            pitch,
            on_ground,
        } => crate::riding::on_move_vehicle(region, player, position, yaw, pitch, on_ground),
        PlayRequest::PaddleBoat { left, right } => {
            crate::riding::set_paddle(region, player, left, right);
        }
        PlayRequest::PlayerAbilities { flags } => {
            entity_sync::on_player_abilities(region, player, flags);
        }
        PlayRequest::Punch => entity_sync::on_punch(region, player),
        PlayRequest::Attack { entity_id } => {
            crate::player_hurt::on_attack(region, player, entity_id);
        }
        PlayRequest::Interact {
            entity_id,
            hand,
            location,
            using_secondary_action,
        } => interaction::on_interact_entity_at(
            region,
            player,
            entity_id,
            hand,
            using_secondary_action,
            location,
        ),
        PlayRequest::SetCarriedItem { slot } => {
            inventory::on_set_carried_item(region, player, slot);
        }
        PlayRequest::SetCreativeModeSlot { slot, stack } => {
            if menu::virtual_chest::plugin_menu(region, player) {
                return;
            }
            inventory::on_set_creative_mode_slot(region, player, slot, stack);
        }
        PlayRequest::PickItemFromBlock { pos, include_data } => {
            inventory::on_pick_item_from_block(region, player, pos, include_data);
        }
        PlayRequest::PickItemFromEntity {
            entity_id,
            include_data,
        } => {
            crate::entity_pick::on_pick_item_from_entity(region, player, entity_id, include_data);
        }
        PlayRequest::BlockEntityTagQuery {
            transaction_id,
            pos,
        } => crate::entity_pick::on_block_entity_tag_query(region, player, transaction_id, pos),
        PlayRequest::EntityTagQuery {
            transaction_id,
            entity_id,
        } => crate::entity_pick::on_entity_tag_query(region, player, transaction_id, entity_id),
        PlayRequest::PlayerAction {
            action,
            pos,
            face,
            sequence,
        } => interaction::on_player_action(region, player, action, pos, face, sequence),
        PlayRequest::UseItemOn {
            hand,
            pos,
            face,
            cursor,
            inside,
            sequence,
            ..
        } => {
            let packet = UseItemOn {
                hand,
                pos,
                face,
                cursor,
                inside,
                sequence,
            };
            interaction::on_use_item_on(region, player, packet);
        }
        PlayRequest::UseItem {
            hand,
            sequence,
            yaw,
            pitch,
        } => interaction::on_use_item(region, player, hand, sequence, (yaw, pitch)),
        PlayRequest::ContainerClick {
            container_id,
            state_id,
            slot,
            button,
            input,
            changed_slots,
            carried,
        } => {
            let packet = menu::ClickPacket {
                container_id,
                state_id,
                slot,
                button,
                input,
                changed_slots,
                carried,
            };
            menu::on_click(region, player, packet);
        }
        PlayRequest::SelectTrade { slot } => menu::on_select_trade(region, player, slot),
        PlayRequest::SpectatorAction { entity_id } => {
            crate::camera::on_spectator_action(region, player, entity_id);
        }
        PlayRequest::SelectBundleItem {
            slot_id,
            selected_item_index,
        } => menu::on_select_bundle_item(region, player, slot_id, selected_item_index),
        PlayRequest::SetBeacon { primary, secondary } => {
            menu::on_set_beacon(region, player, primary, secondary);
        }
        PlayRequest::ContainerClose { container_id } => {
            if menu::virtual_chest::stale_close(region, player, container_id) {
                return;
            }
            menu::on_close_request(region, player);
            lectern::on_player_close(region, player);
        }
        PlayRequest::RenameItem { name } => menu::on_rename(region, player, &name),
        PlayRequest::ContainerButtonClick {
            container_id,
            button_id,
        } => {
            menu::on_button(region, player, container_id, button_id);
            lectern::on_button(region, player, container_id, button_id);
        }
        PlayRequest::ContainerSlotStateChanged {
            container_id,
            slot_id,
            new_state,
        } => menu::on_slot_state_changed(region, player, container_id, slot_id, new_state),
        PlayRequest::SignUpdate { pos, lines, slot } => {
            sign::on_sign_update(region, player, pos, lines, slot);
        }
        PlayRequest::EditBook { slot, pages, title } => {
            book::on_edit_book(region, player, slot, pages, title);
        }
        // 连接任务把这两种转过来。其余 `Other` 它自己丢掉。
        //
        // The connection forwards these two. It drops every other `Other` packet.
        PlayRequest::Other(id) if id == serverbound::CLIENT_TICK_END => {
            movement::on_client_tick_end(region, player);
        }
        PlayRequest::Other(id) if id == serverbound::PLAYER_LOADED => {
            movement::on_player_loaded(region, player);
        }
        PlayRequest::SeenAdvancements(seen) => {
            crate::advancements::on_seen_advancements(region, player, &seen);
        }
        PlayRequest::PlaceRecipe {
            container_id,
            recipe,
            use_max_items,
        } => menu::on_place_recipe(region, player, container_id, recipe, use_max_items),
        PlayRequest::RecipeBookChangeSettings {
            book,
            open,
            filtering,
        } => crate::recipe_book::on_change_settings(region, player, book, open, filtering),
        PlayRequest::RecipeBookSeenRecipe { recipe } => {
            crate::recipe_book::on_seen_recipe(region, player, recipe);
        }
        // 连接层只转交有监听的回应。 / The connection forwards subscribed replies only.
        PlayRequest::ResourcePack { id, action } => {
            crate::plugin::resource_pack_status(region, player, id, action)
        }
        PlayRequest::CustomClickAction(action) => {
            crate::plugin::custom_click(region, player, &action)
        }
        PlayRequest::KeepAlive(_) | PlayRequest::PingRequest(_) | PlayRequest::Other(_) => {}
    }
}
