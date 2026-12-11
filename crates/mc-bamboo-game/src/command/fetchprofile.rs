//! `/fetchprofile`：官方 `FetchProfileCommand`。
//!
//! `entity` 读玩家或人偶自己的档案。`name` / `id` 官方在后台问 Mojang 的档案服务
//! （`ProfileResolver.Cached`），Bamboo 没有这个查询，只在本次启动见过的档案里找：
//! 在线玩家带皮肤属性，名单缓存里的只有名字和 UUID。找不到时照官方回失败。
//!
//! `/fetchprofile`: vanilla `FetchProfileCommand`. `entity` reads a player's or mannequin's
//! own profile. For `name` / `id` vanilla asks Mojang's profile service in the background
//! (`ProfileResolver.Cached`); Bamboo has no such lookup and searches the profiles seen since
//! startup: online players carry their skin properties, cached names only name and UUID. A
//! miss fails like vanilla.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::{Component, TranslateArg};
use uuid::Uuid;

use super::{
    CommandWorld,
    command_world::Dims,
    feedback::{self, CommandFail, fail, fail_with},
    select::{self, Target},
    source,
};
use crate::{global::Global, inbound::PlayerId};

/// 官方 `StringUtil.isValidPlayerName`：最多 16 个 UTF-16 单元，全是 `!` 到 `~`。
///
/// Vanilla `StringUtil.isValidPlayerName`: at most 16 UTF-16 units, all `!` to `~`.
fn valid_player_name(name: &str) -> bool {
    name.encode_utf16().count() <= 16 && name.chars().all(|c| ('!'..='~').contains(&c))
}

/// 本次启动见过的档案：在线玩家（带属性）优先，再看名单缓存。
///
/// A profile seen since startup: online players (with properties) first, then the cache.
fn known_profile(global: &Global, wanted: impl Fn(Uuid, &str) -> bool) -> Option<Tag> {
    if let Some((uuid, name, properties)) = global
        .roster_profiles()
        .find(|(uuid, name, _)| wanted(*uuid, name))
    {
        return Some(Tag::Compound(crate::block_items::resolved_profile_fields(
            uuid, name, properties,
        )));
    }
    let cached = global
        .admin
        .known_players
        .values()
        .find(|known| wanted(known.uuid, &known.name))?;
    Some(Tag::Compound(crate::block_items::resolved_profile_fields(
        cached.uuid,
        &cached.name,
        &[],
    )))
}

/// `fetchprofile name <name>`。 / `fetchprofile name <name>`.
pub(super) fn name(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = parsed
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let subject = TranslateArg::from(Component::text(name));
    // 官方 `CachedUserNameToIdResolver` 按 `toLowerCase(Locale.ROOT)` 查。
    // Vanilla `CachedUserNameToIdResolver` looks names up lower-cased.
    let profile = valid_player_name(name)
        .then(|| known_profile(global, |_, known| known.eq_ignore_ascii_case(name)))
        .flatten();
    report(region, id, profile, "name", subject);
    Ok(())
}

/// `fetchprofile id <uuid>`。 / `fetchprofile id <uuid>`.
pub(super) fn id(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let uuid = parsed
        .get("id")
        .and_then(Value::as_str)
        .and_then(|text| Uuid::parse_str(text).ok())
        .ok_or_else(|| fail("command.failed"))?;
    // 官方 `Component.translationArg(UUID)`：UUID 的文本。
    // Vanilla `Component.translationArg(UUID)`: the UUID's text.
    let subject = TranslateArg::from(uuid.hyphenated().to_string());
    let profile = known_profile(global, |known, _| known == uuid);
    report(region, id, profile, "id", subject);
    Ok(())
}

/// 官方在后台查完后回到主线程发结果：成功走 `reportResolvedProfile`，失败 `sendFailure`。
/// 命令本身返回 1。
///
/// Vanilla sends the result back on the main thread after the lookup: success goes through
/// `reportResolvedProfile`, a miss through `sendFailure`. The command itself returns 1.
fn report(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    profile: Option<Tag>,
    kind: &str,
    subject: TranslateArg,
) {
    match profile {
        Some(profile) => {
            let message = crate::entity_pick::profile_report(
                &format!("commands.fetchprofile.{kind}.success"),
                subject,
                profile,
            );
            feedback::success(region, id, message, false);
        }
        None => {
            let message =
                Component::translate(format!("commands.fetchprofile.{kind}.failure"), [subject]);
            feedback::send_failure(region, id, &message);
        }
    }
    feedback::set_result(1);
}

/// `fetchprofile entity <entity>`：玩家和人偶（官方 `Avatar`）有档案，别的实体报
/// `commands.fetchprofile.no_profile`。
///
/// `fetchprofile entity <entity>`: players and mannequins (vanilla `Avatar`) have a profile;
/// any other entity reports `commands.fetchprofile.no_profile`.
pub(super) fn entity(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get("entity")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let level = source::level(region, id);
    let target = select::one_target(region, id, level, selector)?;
    let (subject, profile) = match target {
        Target::Player(player) => {
            let Some((uuid, name, properties)) = global.roster_profile(player) else {
                return Err(fail("command.failed"));
            };
            let subject = crate::player_death::player_display_name(
                global.scoreboard(),
                name,
                *uuid.as_bytes(),
            );
            let profile = Tag::Compound(crate::block_items::resolved_profile_fields(
                uuid, name, properties,
            ));
            (subject, profile)
        }
        Target::World(uid) => {
            let name = source::display_name(region, target)
                .unwrap_or_else(|| Component::text(String::new()));
            let mannequin = region
                .holder(target)
                .entities
                .public_at(uid)
                .and_then(|public| match &public.kind {
                    mc_bamboo_blocks::entity::KindPublic::Mob(mob) => mob.mannequin.clone(),
                    _ => None,
                });
            let Some(mannequin) = mannequin else {
                return Err(fail_with(
                    "commands.fetchprofile.no_profile",
                    [TranslateArg::from(name)],
                ));
            };
            let profile =
                mc_bamboo_protocol::components::archive::encode_profile_tag(&mannequin.profile)
                    .map_err(|_| fail("command.failed"))?;
            (name, profile)
        }
    };
    let message = crate::entity_pick::profile_report(
        "commands.fetchprofile.entity.success",
        subject.into(),
        profile,
    );
    feedback::success(region, id, message, false);
    feedback::set_result(1);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::test_support::Scene;

    #[test]
    fn player_names_follow_the_vanilla_check() {
        assert!(valid_player_name("Kitten_01"));
        assert!(valid_player_name("~!~"));
        assert!(!valid_player_name("seventeen_chars__"));
        assert!(!valid_player_name("has space"));
        assert!(!valid_player_name("é"));
    }

    #[test]
    fn fetchprofile_reports_known_players_and_fails_for_unknown_ones() {
        let mut scene = Scene::new(&[("Admin", 2), ("Guest", 0)]);
        let entries: Vec<_> = scene
            .players
            .iter()
            .map(|(player, _)| {
                let p = &scene.region.players[player];
                (*player, p.uuid, p.name.clone())
            })
            .collect();
        let key = |keys: Vec<String>| -> Vec<String> {
            keys.iter()
                .map(|line| line.split('(').next().unwrap_or("").to_owned())
                .collect()
        };
        for (player, uuid, name) in entries {
            scene.global.add_player(
                player,
                crate::global::RosterEntry {
                    uuid,
                    name,
                    properties: Vec::new(),
                    game_mode: mc_bamboo_protocol::packet::play::GameMode::Survival,
                    latency: 0,
                    permission_level: 0,
                    show_hat: true,
                    chat_session: None,
                },
            );
        }
        let (keys, _) = scene.run("fetchprofile name guest");
        // 名字参数是原样的字面文本，档案里是名单上的名字。
        // The name argument is the literal input; the profile holds the roster name.
        assert!(keys[0].starts_with("commands.fetchprofile.name.success(guest, "));
        assert_eq!(key(keys), ["commands.fetchprofile.name.success"]);
        let (keys, _) = scene.run("fetchprofile name Nobody");
        assert_eq!(key(keys), ["commands.fetchprofile.name.failure"]);
        let (keys, _) = scene.run("fetchprofile name not a name");
        assert_eq!(key(keys), ["commands.fetchprofile.name.failure"]);
        let guest = scene.region.players[&scene.players[1].0].uuid;
        let (keys, _) = scene.run(&format!("fetchprofile id {guest}"));
        assert_eq!(key(keys), ["commands.fetchprofile.id.success"]);
        let (keys, _) = scene.run("fetchprofile id 1-2-3-4-5");
        assert_eq!(key(keys), ["commands.fetchprofile.id.failure"]);
        let (keys, _) = scene.run("fetchprofile entity Guest");
        assert_eq!(key(keys), ["commands.fetchprofile.entity.success"]);
    }
}
