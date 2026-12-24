//! 玩家死亡消息按队伍的 `deathMessageVisibility` 分发。
//!
//! 官方 `ServerPlayer.die`：死者没有队伍或者规则是 `always` 时走
//! `PlayerList.broadcastSystemMessage`；`hideForOtherTeams` 走 `broadcastSystemToTeam`
//! （同队、不含死者自己）；`hideForOwnTeam` 走 `broadcastSystemToAllExceptTeam`（不在
//! 这一队的人）；`never` 谁都不发。
//!
//! Player death messages routed by the team's `deathMessageVisibility`, as in official
//! `ServerPlayer.die`: `PlayerList.broadcastSystemMessage` without a team or with
//! `always`; `broadcastSystemToTeam` (teammates, not the victim) for
//! `hideForOtherTeams`; `broadcastSystemToAllExceptTeam` (everyone outside the team) for
//! `hideForOwnTeam`; nobody for `never`.

use std::{collections::BTreeSet, sync::Arc};

use mc_bamboo_protocol::text::Component;

use super::{DeathAudience, Scoreboard};
use crate::{inbound::PlayerId, links::Links, region::Region};

/// 把一条死亡消息发给该看到它的玩家。
///
/// Send one death message to the players who should see it.
pub(crate) fn broadcast_death_message(
    players: &crate::player::PlayerMap,
    links: &mut Links,
    board: &Scoreboard,
    content: &Component,
    victim: PlayerId,
    victim_name: &str,
) {
    let audience = board.death_audience(victim_name);
    if audience == DeathAudience::Everyone {
        crate::chat::tell_everyone_in(players, links, content, None);
        return;
    }
    // 只给一部分人看的不进日志：`broadcastSystemToTeam` / `broadcastSystemToAllExceptTeam`
    // 逐个玩家发，不经过 `MinecraftServer.sendSystemMessage`。
    // What only some players see is not logged: `broadcastSystemToTeam` and
    // `broadcastSystemToAllExceptTeam` send to players without
    // `MinecraftServer.sendSystemMessage`.
    let frames = crate::chat::system_frames(content);
    let nobody = BTreeSet::new();
    send_to_audience(players, links, board, &frames, victim, &audience, &nobody);
    // 别的岛上的接收者：照同样的条件在他们自己的岛上发。
    // Receivers on other islands are sent to there under the same rule.
    let frames: Arc<[u8]> = frames.into();
    links.tell_others(
        players.keys().copied().collect(),
        move |region: &mut Region, heard| {
            let board = Arc::clone(&region.global.scoreboard);
            send_to_audience(
                &region.players,
                &mut region.links,
                &board,
                &frames,
                victim,
                &audience,
                heard,
            );
        },
    );
}

/// 官方 `ServerPlayer.sendSystemMessage`：聊天可见性是 `HIDDEN` 的玩家不收。
///
/// Official `ServerPlayer.sendSystemMessage`: a player with HIDDEN chat is skipped.
fn send_to_audience(
    players: &crate::player::PlayerMap,
    links: &mut Links,
    board: &Scoreboard,
    frames: &[u8],
    victim: PlayerId,
    audience: &DeathAudience,
    heard: &BTreeSet<PlayerId>,
) {
    let ids: Vec<PlayerId> = players
        .iter()
        .filter(|(id, player)| {
            !heard.contains(id)
                && sees(board, audience, **id == victim, &player.name)
                && crate::chat::accepts_system_messages(player.client.chat_visibility, false)
        })
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        links.send_frames(id, frames);
    }
}

pub(crate) fn sees(
    board: &Scoreboard,
    audience: &DeathAudience,
    is_victim: bool,
    name: &str,
) -> bool {
    match audience {
        DeathAudience::Everyone => true,
        DeathAudience::Team(team) => !is_victim && board.team_of(name) == Some(team),
        DeathAudience::OtherTeams(team) => board.team_of(name) != Some(team),
        DeathAudience::Nobody => false,
    }
}
