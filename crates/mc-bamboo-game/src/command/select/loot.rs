//! 掉落结算时岛已经分借，复用命令的候选过滤规则。
//! Apply the command filters to the tables borrowed during loot evaluation.

use super::{Facts, SortOrder, Target, matches_facts, result_limit, shuffle, volume_box};
use crate::block_drops::ChunkLevel;
use mc_bamboo_command::{SelectorFilter, StringReader, Value, argument::entity::parse_entity};
use mc_bamboo_core::Vec3;
use mc_bamboo_loot::EntityView;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

impl ChunkLevel<'_> {
    pub(crate) fn text_targets(&self, source: &EntityView, pattern: &str) -> Option<Vec<Target>> {
        let mut reader = StringReader::new(pattern);
        let Value::Entity(selector) = parse_entity(&mut reader, false, false).ok()? else {
            return None;
        };
        if reader.can_read() {
            return None;
        }
        let players = self.players?;
        let entities = self.entities?;
        if let Some(name) = &selector.player_name {
            return Some(
                players
                    .values()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
                    .map(|p| Target::Player(p.id))
                    .into_iter()
                    .collect(),
            );
        }
        if let Some(uuid) = selector.uuid {
            return Some(
                players
                    .values()
                    .find(|p| p.uuid == uuid)
                    .map(|p| Target::Player(p.id))
                    .or_else(|| entities.uid_by_uuid(uuid.as_bytes()).map(Target::World))
                    .into_iter()
                    .collect(),
            );
        }
        let board = &self.global?.scoreboard;
        let origin = selector.position(
            source
                .position
                .map_or(Vec3::new(0.0, 0.0, 0.0), |p| Vec3::new(p.x, p.y, p.z)),
        );
        let volume = volume_box(origin, &selector);
        let limit = result_limit(&selector);
        let mut found = Vec::new();
        let mut consider = |target, facts: Option<Facts<'_>>| {
            if found.len() >= limit
                || (selector.current_entity
                    && self.text_holder(target).as_deref() != source.scoreboard_name.as_deref())
            {
                return;
            }
            if let Some(facts) = facts
                && matches_facts(
                    facts,
                    &selector,
                    origin,
                    volume,
                    board,
                    |filter| match filter {
                        SelectorFilter::Nbt(tag, inverted) => {
                            self.text_tag(target)
                                .is_some_and(|nbt| mc_bamboo_loot::compare_nbt(tag, &nbt))
                                != *inverted
                        }
                        _ => false,
                    },
                )
            {
                found.push(target);
            }
        };
        for player in players.values() {
            consider(
                Target::Player(player.id),
                Facts::of(Some(player), None, None),
            );
        }
        if selector.includes_entities {
            for public in entities.iter_public().filter(|public| !public.removed) {
                let row = entities
                    .row_of(public.uid)
                    .and_then(|index| entities.row_at(index));
                consider(
                    Target::World(public.uid),
                    Facts::of(None, Some(public), row),
                );
            }
        }
        if found.len() > 1 {
            let distance = |target: &Target| {
                let pos = match target {
                    Target::Player(id) => players.get(id).map(crate::player::Player::position),
                    Target::World(uid) => entities.public_at(*uid).map(|public| public.position),
                };
                pos.map_or(u64::MAX, |p| p.distance_to_sqr(origin).to_bits())
            };
            match selector.order {
                SortOrder::Arbitrary => {}
                SortOrder::Nearest => found.sort_by_key(distance),
                SortOrder::Furthest => found.sort_by_key(|t| std::cmp::Reverse(distance(t))),
                SortOrder::Random => shuffle(&mut found),
            }
        }
        found.truncate(selector.max_results.max(0) as usize);
        Some(found)
    }

    pub(crate) fn text_tag(&self, target: Target) -> Option<Tag> {
        match target {
            Target::Player(id) => Some(crate::player_save::entity_tag(self.players?.get(&id)?)),
            Target::World(uid) => {
                let entities = self.entities?;
                mc_bamboo_blocks::archive::entity::predicate_tag(
                    entities.row_at(entities.row_of(uid)?)?,
                )
                .ok()
            }
        }
    }

    pub(crate) fn text_holder(&self, target: Target) -> Option<String> {
        match target {
            Target::Player(id) => Some(self.players?.get(&id)?.name.clone()),
            Target::World(uid) => Some(crate::scoreboard::entity_holder(
                self.entities?.public_at(uid)?,
            )),
        }
    }

    pub(crate) fn text_name(&self, target: Target) -> Option<Component> {
        let board = &self.global?.scoreboard;
        Some(match target {
            Target::Player(id) => {
                let player = self.players?.get(&id)?;
                crate::player_death::player_display_name(
                    board,
                    &player.name,
                    *player.uuid.as_bytes(),
                )
            }
            Target::World(uid) => {
                crate::vehicle_display_name::summoned(board, self.entities?.public_at(uid)?)
            }
        })
    }
}
