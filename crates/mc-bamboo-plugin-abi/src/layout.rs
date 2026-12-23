use super::*;
use core::mem::{align_of, offset_of, size_of};

const P: usize = size_of::<usize>();
const U: usize = align_of::<u64>();
const fn aligned(n: usize, a: usize) -> usize {
    n.next_multiple_of(a)
}

macro_rules! layout {
    ($ty:ty, $size:expr, $align:expr; $($field:tt: $offset:expr),+) => {
        const _: () = {
            assert!(size_of::<$ty>() == $size);
            assert!(align_of::<$ty>() == $align);
            $(assert!(offset_of!($ty, $field) == $offset);)+
        };
    };
}

layout!(Status, 4, 4; 0: 0);
layout!(Str, P * 2, P; ptr: 0, len: P);
layout!(Bytes, P * 2, P; ptr: 0, len: P);
layout!(EventHeader, 8, 4; size: 0, kind: 4, flags: 6);
layout!(BlockPos, 12, 4; x: 0, y: 4, z: 8);
layout!(PlayerJoin, 16, U; header: 0, player: 8);
layout!(PlayerQuit, 16, U; header: 0, player: 8);
layout!(PlayerChat, 16 + 2 * P, U; header: 0, player: 8, text: 16);
layout!(PlayerCommand, 16 + 2 * P, U; header: 0, player: 8, text: 16);
const STATE: usize = aligned(36, U);
layout!(BlockBreak, STATE + 8, U; header: 0, player: 8, dimension: 16, pos: 24, previous: STATE);
layout!(BlockPlace, STATE + 16, U; header: 0, player: 8, dimension: 16, pos: 24, previous: STATE, placed: STATE + 8);
layout!(Uuid, 16, U; high: 0, low: 8);
layout!(PlayerInfo, aligned(49, U), U; uuid: 0, dimension: 16, x: 24, y: 32, z: 40, game_mode: 48);
layout!(ByteBuffer, 3 * P, P; ptr: 0, capacity: P, len: 2 * P);
layout!(TextBuffer, 3 * P, P; ptr: 0, capacity: P, len: 2 * P);
layout!(Task, 2 * P + 8, U; call: 0, retired: P, user: 2 * P);
layout!(Area, 32, U; dimension: 0, min: 8, max: 20);
layout!(SlotEdit, aligned(20, U), U; expected: 0, replacement: 8, slot: 16);
layout!(TaskPlan, aligned(41, U), U; dimension: 0, uuid: 8, chunk_x: 24, chunk_z: 28, delay: 32, period: 36, kind: 40);
layout!(HostTable, 8 + 349 * P, P; size: 0, abi_minor: 4, log: 8, listen: 8 + P, command: 8 + 2 * P, player_info: 8 + 3 * P, player_name: 8 + 4 * P, message: 8 + 5 * P, read_block: 8 + 6 * P, write_block: 8 + 7 * P, find_block: 8 + 8 * P, block_name: 8 + 9 * P, game_tick: 8 + 10 * P, run_global: 8 + 11 * P, run_at: 8 + 12 * P, run_on_player: 8 + 13 * P, inventory_slot: 8 + 14 * P, set_inventory_slot: 8 + 15 * P, health: 8 + 16 * P, set_health: 8 + 17 * P, food: 8 + 18 * P, set_food: 8 + 19 * P, experience: 8 + 20 * P, set_experience: 8 + 21 * P, set_game_mode: 8 + 22 * P, effect: 8 + 23 * P, add_effect: 8 + 24 * P, remove_effect: 8 + 25 * P, kick: 8 + 26 * P, title: 8 + 27 * P, action_bar: 8 + 28 * P, sound: 8 + 29 * P, particles: 8 + 30 * P, request_teleport: 8 + 31 * P, run_on_entity: 8 + 32 * P, entity_by_uuid: 8 + 33 * P, entity_by_id: 8 + 34 * P, entity_subject: 8 + 35 * P, entity_velocity: 8 + 36 * P, set_entity_velocity: 8 + 37 * P, set_entity_position: 8 + 38 * P, set_entity_type: 8 + 39 * P, entity_health: 8 + 40 * P, set_entity_health: 8 + 41 * P, entity_name: 8 + 42 * P, set_entity_name: 8 + 43 * P, entity_tags: 8 + 44 * P, set_entity_tag: 8 + 45 * P, spawn_entity: 8 + 46 * P, remove_entity: 8 + 47 * P, ride_entity: 8 + 48 * P, island_random: 8 + 49 * P, island_value: 8 + 50 * P, set_island_value: 8 + 51 * P, item_from_slot: 8 + 52 * P, item_to_slot: 8 + 53 * P, item_new: 8 + 54 * P, item_info: 8 + 55 * P, item_count: 8 + 56 * P, item_encode: 8 + 57 * P, item_decode: 8 + 58 * P, item_component: 8 + 59 * P, set_item_component: 8 + 60 * P, persistent_get: 8 + 61 * P, persistent_set: 8 + 62 * P, persistent_remove: 8 + 63 * P, persistent_has: 8 + 64 * P, persistent_keys: 8 + 65 * P, read_block_entity: 8 + 66 * P, write_block_entity: 8 + 67 * P, container_slot: 8 + 68 * P, set_container_slot: 8 + 69 * P, biome: 8 + 70 * P, heightmap: 8 + 71 * P, command_tree: 8 + 72 * P, run_exclusive: 8 + 73 * P, acquire_chunk_ticket: 8 + 74 * P, release_chunk_ticket: 8 + 75 * P, world_stats: 8 + 76 * P, chat_replace: 8 + 77 * P, chat_decorate: 8 + 78 * P, scoreboard_read: 8 + 79 * P, scoreboard_write: 8 + 80 * P, tab_header_footer: 8 + 81 * P, tab_display_name: 8 + 82 * P, boss_bar_read: 8 + 83 * P, boss_bar_write: 8 + 84 * P, chat_decorate_inline: 8 + 85 * P, permission_node: 8 + 86 * P, permission_provider: 8 + 87 * P, has_permission: 8 + 88 * P, permission_tree: 8 + 89 * P, run_async: 8 + 90 * P, register_channel: 8 + 91 * P, send_payload: 8 + 92 * P, player_channel: 8 + 93 * P, event_blocks: 8 + 94 * P, set_event_blocks: 8 + 95 * P, event_amount: 8 + 96 * P, set_event_amount: 8 + 97 * P, event_items: 8 + 98 * P, set_event_items: 8 + 99 * P, context_kind: 8 + 100 * P, owns_chunk: 8 + 101 * P, players_in: 8 + 102 * P, registry_id: 8 + 103 * P, registry_key: 8 + 104 * P, in_tag: 8 + 105 * P, parse_state: 8 + 106 * P, format_state: 8 + 107 * P, snapshot_blocks: 8 + 108 * P, item_matches: 8 + 109 * P, commit_slots: 8 + 110 * P, schedule: 8 + 111 * P, cancel_task: 8 + 112 * P, show_dialog: 8 + 113 * P, entity_ai: 8 + 114 * P, set_entity_ai: 8 + 115 * P, open_chest: 8 + 116 * P, chest_user: 8 + 117 * P, finish_chest: 8 + 118 * P, entity_target: 8 + 119 * P, set_entity_target: 8 + 120 * P, clear_entity_target: 8 + 121 * P, entities_in: 8 + 122 * P, raycast_entity: 8 + 123 * P, attribute: 8 + 124 * P, set_attribute_base: 8 + 125 * P, reset_attribute_base: 8 + 126 * P, attribute_modifier: 8 + 127 * P, set_attribute_modifier: 8 + 128 * P, remove_attribute_modifier: 8 + 129 * P, clear_attribute_modifiers: 8 + 130 * P, equipment_drop_chance: 8 + 131 * P, set_equipment_drop_chance: 8 + 132 * P, reset_equipment_drop_chance: 8 + 133 * P, mob_flags: 8 + 134 * P, set_mob_flag: 8 + 135 * P, air_supply: 8 + 136 * P, set_air_supply: 8 + 137 * P, freeze_ticks: 8 + 138 * P, set_freeze_ticks: 8 + 139 * P, fire_ticks: 8 + 140 * P, set_fire_ticks: 8 + 141 * P, damage_cooldown: 8 + 142 * P, set_damage_cooldown: 8 + 143 * P, absorption: 8 + 144 * P, set_absorption: 8 + 145 * P, fall_distance: 8 + 146 * P, set_fall_distance: 8 + 147 * P, is_grounded: 8 + 148 * P, hurt_ticks: 8 + 149 * P, last_damage: 8 + 150 * P, eye_location: 8 + 151 * P, entity_bounds: 8 + 152 * P, player_exhaustion: 8 + 153 * P, set_player_exhaustion: 8 + 154 * P, event_damage: 8 + 155 * P, set_event_damage: 8 + 156 * P, damage_source: 8 + 157 * P, can_navigate_to: 8 + 158 * P, navigate_to: 8 + 159 * P, navigation: 8 + 160 * P, navigation_node: 8 + 161 * P, stop_navigation: 8 + 162 * P, pause_navigation: 8 + 163 * P, resume_navigation: 8 + 164 * P, set_navigation_speed: 8 + 165 * P, set_home: 8 + 166 * P, home: 8 + 167 * P, clear_home: 8 + 168 * P, return_home: 8 + 169 * P, look_at: 8 + 170 * P, mob_jump: 8 + 171 * P, add_goal: 8 + 172 * P, goal: 8 + 173 * P, set_goal_enabled: 8 + 174 * P, set_goal_priority: 8 + 175 * P, remove_goal: 8 + 176 * P, goal_count: 8 + 177 * P, clear_goals: 8 + 178 * P, world_clock: 8 + 179 * P, set_world_time: 8 + 180 * P, add_world_time: 8 + 181 * P, set_clock_rate: 8 + 182 * P, set_clock_paused: 8 + 183 * P, world_weather: 8 + 184 * P, set_weather: 8 + 185 * P, world_border: 8 + 186 * P, set_border_center: 8 + 187 * P, set_border_size: 8 + 188 * P, set_border_damage: 8 + 189 * P, set_border_warning: 8 + 190 * P, hide_from: 8 + 191 * P, show_to: 8 + 192 * P, is_hidden_from: 8 + 193 * P, is_hidden_by_me: 8 + 194 * P, hidden_count: 8 + 195 * P, clear_hidden: 8 + 196 * P, plugin_count: 8 + 197 * P, plugin_id: 8 + 198 * P, plugin_enabled: 8 + 199 * P, register_service: 8 + 200 * P, unregister_service: 8 + 201 * P, service_provider: 8 + 202 * P, service_version: 8 + 203 * P, service_request: 8 + 204 * P, service_next: 8 + 205 * P, service_sender: 8 + 206 * P, service_payload: 8 + 207 * P, service_reply: 8 + 208 * P, service_response: 8 + 209 * P, service_cancel: 8 + 210 * P, service_pending: 8 + 211 * P, open_currency: 8 + 212 * P, currency_provider: 8 + 213 * P, currency_decimals: 8 + 214 * P, account: 8 + 215 * P, balance: 8 + 216 * P, can_afford: 8 + 217 * P, deposit: 8 + 218 * P, withdraw: 8 + 219 * P, transfer: 8 + 220 * P, transaction_id: 8 + 221 * P, currency_accounts: 8 + 222 * P, currency_supply: 8 + 223 * P, player_view: 8 + 224 * P, player_text: 8 + 225 * P, online_players: 8 + 226 * P, find_player: 8 + 227 * P, player_by_uuid: 8 + 228 * P, known_name: 8 + 229 * P, set_held_slot: 8 + 230 * P, set_flight: 8 + 231 * P, respawn: 8 + 232 * P, effects: 8 + 233 * P, capture_player: 8 + 234 * P, restore_player: 8 + 235 * P, player_spawn: 8 + 236 * P, set_player_spawn: 8 + 237 * P, set_hidden: 8 + 238 * P, set_sees_hidden: 8 + 239 * P, set_name_tag: 8 + 240 * P, set_tab_order: 8 + 241 * P, open_player: 8 + 242 * P, close_player: 8 + 243 * P, title_json: 8 + 244 * P, clear_title: 8 + 245 * P, action_bar_json: 8 + 246 * P, kick_json: 8 + 247 * P, set_sidebar: 8 + 248 * P, show_experience: 8 + 249 * P, show_blocks: 8 + 250 * P, particles_at: 8 + 251 * P, sound_at: 8 + 252 * P, send_resource_pack: 8 + 253 * P, remove_resource_pack: 8 + 254 * P, spawn_entity_data: 8 + 255 * P, entity_data: 8 + 256 * P, merge_entity_data: 8 + 257 * P, set_entity_rotation: 8 + 258 * P, damage: 8 + 259 * P, push: 8 + 260 * P, raycast_block: 8 + 261 * P, is_free: 8 + 262 * P, teleport: 8 + 263 * P, mount: 8 + 264 * P, vehicle_of: 8 + 265 * P, passengers_of: 8 + 266 * P, leashed_by: 8 + 267 * P, give_item: 8 + 268 * P, take_items: 8 + 269 * P, count_items: 8 + 270 * P, drop_item: 8 + 271 * P, set_cooldown: 8 + 272 * P, cooldown: 8 + 273 * P, give_experience: 8 + 274 * P, damage_item: 8 + 275 * P, roll_loot: 8 + 276 * P, event_weapon: 8 + 277 * P, event_item_copy: 8 + 278 * P, set_event_item_copies: 8 + 279 * P, event_grid: 8 + 280 * P, set_event_result: 8 + 281 * P, set_event_sign_lines: 8 + 282 * P, set_event_vector: 8 + 283 * P, set_death_outcome: 8 + 284 * P, chat_recipients: 8 + 285 * P, chat_content: 8 + 286 * P, set_event_text: 8 + 287 * P, deny_login_json: 8 + 288 * P, open_window: 8 + 289 * P, window_item: 8 + 290 * P, set_window_slots: 8 + 291 * P, window_text: 8 + 292 * P, close_window: 8 + 293 * P, open_merchant: 8 + 294 * P, dimension_key: 8 + 295 * P, find_dimension: 8 + 296 * P, dimensions: 8 + 297 * P, dimension_info: 8 + 298 * P, game_rule: 8 + 299 * P, set_game_rule: 8 + 300 * P, world_spawn: 8 + 301 * P, set_world_spawn: 8 + 302 * P, block_info: 8 + 303 * P, turn_state: 8 + 304 * P, block_entities_in: 8 + 305 * P, fill_blocks: 8 + 306 * P, write_area: 8 + 307 * P, write_blocks: 8 + 308 * P, capture_structure: 8 + 309 * P, decode_structure: 8 + 310 * P, encode_structure: 8 + 311 * P, structure_info: 8 + 312 * P, free_structure: 8 + 313 * P, place_structure: 8 + 314 * P, set_biome: 8 + 315 * P, when_loaded: 8 + 316 * P, acquire_chunk_ticket_at: 8 + 317 * P, chunk_tickets: 8 + 318 * P, watch_region: 8 + 319 * P, unwatch_region: 8 + 320 * P, listen_in: 8 + 321 * P, watch_blocks: 8 + 322 * P, create_map: 8 + 323 * P, paint_map: 8 + 324 * P, send_map: 8 + 325 * P, island_time_left: 8 + 326 * P, server_metrics: 8 + 327 * P, read_chunk: 8 + 328 * P, regenerate_chunk: 8 + 329 * P, reply: 8 + 330 * P, sender_info: 8 + 331 * P, run_command: 8 + 332 * P, permission_node_at: 8 + 333 * P, refresh_commands: 8 + 334 * P, override_command: 8 + 335 * P, share_currency: 8 + 336 * P, currency_top: 8 + 337 * P, sync_currency: 8 + 338 * P, provide_call: 8 + 339 * P, call_service: 8 + 340 * P, remote: 8 + 341 * P, remote_schedule: 8 + 342 * P, remote_log: 8 + 343 * P, run_together: 8 + 344 * P, retire_reason: 8 + 345 * P, last_error: 8 + 346 * P, on_islands_merged: 8 + 347 * P, world_directory: 8 + 348 * P);
layout!(Velocity, 24, U; x: 0, y: 8, z: 16);
layout!(LoadInfo, 3 * P, P; size: 0, plugin_dir: P);
layout!(PluginDescriptor, 8 + 3 * P, P; size: 0, abi_major: 4, abi_minor: 6, on_load: 8, on_enable: 8 + P, on_disable: 8 + 2 * P);

macro_rules! record_layout {
    ($ty:ty; $($field:ident: $t:ty),+) => {
        const _: () = {
            let mut end = 0;
            $(
                let offset = aligned(end, align_of::<$t>());
                assert!(offset_of!($ty, $field) == offset);
                end = offset + size_of::<$t>();
            )+
            assert!(size_of::<$ty>() == aligned(end, align_of::<$ty>()));
        };
    };
}

record_layout!(BucketFill; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle, item: i32, hand: u8);

record_layout!(BucketEmpty; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle, item: i32, hand: u8);

record_layout!(UseBlock; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, face: u8, hand: u8, item: i32);

record_layout!(UseAir; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, hand: u8, item: i32);

record_layout!(UseEntity; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, entity: i32, hand: u8, item: i32, target: DataTarget);

record_layout!(SignEdit; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, side: u8, first: Str, second: Str, third: Str, fourth: Str);

record_layout!(Item; id: i32, count: i32);

record_layout!(Location; dimension: Handle, x: f64, y: f64, z: f64);

record_layout!(MoveBlock; header: EventHeader, player: Handle, from: Location, to: Location);

record_layout!(MoveChunk; header: EventHeader, player: Handle, from: Location, to: Location);

record_layout!(PlayerTeleport; header: EventHeader, player: Handle, from: Location, to: Location, cause: u32, reserved: u32);

record_layout!(ChangeDimension; header: EventHeader, player: Handle, from: Location, to: Location);

record_layout!(PlayerRespawn; header: EventHeader, player: Handle, location: Location);

record_layout!(ChangeGameMode; header: EventHeader, player: Handle, previous: u8, proposed: u8);

record_layout!(PlayerDeath; header: EventHeader, player: Handle, damage_type: i32, attacker: Handle, attacker_uuid: Uuid);

record_layout!(PlayerHurt; header: EventHeader, player: Handle, damage_type: i32, amount: f32);

record_layout!(FoodChange; header: EventHeader, player: Handle, previous: i32, proposed: i32, previous_saturation: f32, saturation: f32);

record_layout!(ExperienceChange; header: EventHeader, player: Handle, old_level: i32, old_progress: f32, level: i32, progress: f32, old_total: i32, total: i32);

record_layout!(InventoryClick; header: EventHeader, player: Handle, container: i32, slot: i32, button: i32, input: i32);

record_layout!(ContainerOpen; header: EventHeader, player: Handle, menu_type: i32, dimension: Handle, pos: BlockPos, container: i32, entity: Handle);

record_layout!(ContainerClose; header: EventHeader, player: Handle, container: i32, dimension: Handle, pos: BlockPos, reserved: u32, entity: Handle);

record_layout!(ItemDrop; header: EventHeader, player: Handle, item: i32, count: i32);

record_layout!(ItemPickup; header: EventHeader, player: Handle, entity: i32, item: i32, count: i32);

record_layout!(Food; level: i32, saturation: f32);
record_layout!(Experience; level: i32, total: i32, progress: f32);
record_layout!(MobEffect; id: i32, duration: i32, amplifier: u8, ambient: u8, particles: u8, icon: u8);

record_layout!(EntityHit; subject: EntitySubject, point: Location, distance: f64);
record_layout!(AttackTarget; entity: Handle, uuid: Uuid, kind: u8);
record_layout!(DataTarget; owner: Handle, pos: BlockPos, kind: u8);

record_layout!(CommandTarget; handle: Handle, dimension: Handle, flags: u8);
record_layout!(CommandArgument; name: Str, kind: u8, integer: i64, number: f64, text: Str, location: Location, targets: *const CommandTarget, target_count: usize);
record_layout!(CommandArguments; ptr: *const CommandArgument, len: usize);
record_layout!(SuggestionRequest; player: Str, uuid: Uuid, level: u8, input: Str, cursor: u32, remaining: Str, arguments: CommandArguments);
record_layout!(CommandTreeNode; parent: u32, name: Str, kind: u8, level: u8, flags: u8, min: i64, max: i64, execute: Option<ParsedCommandFn>, suggest: Option<SuggestionFn>, user: u64, suggest_user: u64);

layout!(WorldStats, 24, U; players: 0, entities: 8, chunks: 16);
record_layout!(ChunkDelivered; header: EventHeader, dimension: Handle, island: u32, x: i32, z: i32, generation: u64);
record_layout!(ChunkReclaimed; header: EventHeader, dimension: Handle, island: u32, x: i32, z: i32, generation: u64);
record_layout!(WeatherChange; header: EventHeader, dimension: Handle, previous: u8, weather: u8);
record_layout!(TimeJump; header: EventHeader, dimension: Handle, previous: i64, time: i64);
record_layout!(WorldSave; header: EventHeader, game_tick: i64, reason: u8, flush: u8);
record_layout!(DatapackReload; header: EventHeader, previous: u64, generation: u64);

record_layout!(HeldSlotChange; header: EventHeader, player: Handle, previous: u8, proposed: u8);

record_layout!(ItemConsume; header: EventHeader, player: Handle, hand: u8, item: i32, count: i32);

record_layout!(InventoryDrag; header: EventHeader, player: Handle, container: i32, mode: i32, item: i32, count: i32, slots: Bytes);

record_layout!(CraftResult; header: EventHeader, player: Handle, container: i32, menu_type: i32, slot: i32, item: i32, count: i32);

record_layout!(EntityTame; header: EventHeader, player: Handle, subject: EntitySubject, owner_uuid: Uuid);

record_layout!(EntityBreed; header: EventHeader, player: Handle, subject: EntitySubject, parent: Handle, partner: Handle);

record_layout!(ProjectileHit; header: EventHeader, player: Handle, subject: EntitySubject, target: Handle, pos: BlockPos, face: i32);

record_layout!(TargetChange; header: EventHeader, player: Handle, subject: EntitySubject, previous: Handle, proposed: Handle);

record_layout!(EntityRide; header: EventHeader, player: Handle, rider: Handle, vehicle: Handle, mounting: u8, can_cancel: u8, reason: u8);

record_layout!(ConsoleCommand; header: EventHeader, text: Str);

record_layout!(PreLogin; header: EventHeader, uuid: Uuid, name: Str, address: Str, reason: Str, reply: Option<NetworkReplyFn>);
record_layout!(ServerListPing; header: EventHeader, listing: Str, reply: Option<NetworkReplyFn>);

record_layout!(PluginMessage; header: EventHeader, player: Handle, channel: Str, data: Bytes);

record_layout!(BlockExplode; header: EventHeader, location: Location, power: f32, source_type: i32, source: Handle);
record_layout!(PistonMove; header: EventHeader, dimension: Handle, pos: BlockPos, direction: u8, extending: u8, moved: Bytes, destroyed: Bytes);
record_layout!(FluidFlow; header: EventHeader, dimension: Handle, from: BlockPos, to: BlockPos, direction: u8, previous: Handle, proposed: Handle);
record_layout!(BlockBurn; header: EventHeader, dimension: Handle, fire: BlockPos, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(FireSpread; header: EventHeader, dimension: Handle, fire: BlockPos, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(BlockGrow; header: EventHeader, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(BlockSpread; header: EventHeader, dimension: Handle, source: BlockPos, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(LeavesDecay; header: EventHeader, dimension: Handle, pos: BlockPos, state: Handle);
record_layout!(BlockForm; header: EventHeader, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle, entity: Handle);
record_layout!(BlockFade; header: EventHeader, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(EntityChangeBlock; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(BlockFertilize; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos);
record_layout!(MoistureChange; header: EventHeader, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(SpongeAbsorb; header: EventHeader, dimension: Handle, pos: BlockPos);
record_layout!(CauldronLevelChange; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle, reason: u8);
record_layout!(BlockTeleport; header: EventHeader, dimension: Handle, from: BlockPos, to: BlockPos, state: Handle);
record_layout!(BlockIgnite; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle, cause: u8);
record_layout!(TntPrime; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, cause: u8);
record_layout!(StructureGrow; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, previous: Handle, bonemeal: u8);
record_layout!(FluidLevelChange; header: EventHeader, dimension: Handle, pos: BlockPos, previous: Handle, proposed: Handle);
record_layout!(BlockDispense; header: EventHeader, dimension: Handle, pos: BlockPos, item: i32, count: i32, slot: u8, direction: u8, dropper: u8);
record_layout!(FurnaceBurn; header: EventHeader, dimension: Handle, pos: BlockPos, fuel: i32, burn_time: i32, station: u8);
record_layout!(BlockCook; header: EventHeader, dimension: Handle, pos: BlockPos, source: i32, result: i32, count: i32, station: u8, slot: u8);
record_layout!(Brew; header: EventHeader, dimension: Handle, pos: BlockPos, ingredient: i32, fuel: i32);
record_layout!(InventoryMoveItem; header: EventHeader, dimension: Handle, from: BlockPos, to: BlockPos, from_entity: Handle, to_entity: Handle, item: i32, count: i32, source_initiated: u8);
record_layout!(NotePlay; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, instrument: u8, note: u8);
record_layout!(BellRing; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, direction: u8);
record_layout!(BlockReceiveGameEvent; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, x: f64, y: f64, z: f64, game_event: u8);
record_layout!(BlockExp; header: EventHeader, dimension: Handle, pos: BlockPos, state: Handle, experience: i32);
record_layout!(PortalCreate; header: EventHeader, entity: Handle, dimension: Handle, min: BlockPos, max: BlockPos, reason: u8);
record_layout!(BlockDropItem; header: EventHeader, player: Handle, entity: Handle, dimension: Handle, pos: BlockPos, state: Handle, cause: u8);
record_layout!(CookStart; header: EventHeader, dimension: Handle, pos: BlockPos, station: u8, item: i32, total: i32);
record_layout!(FurnaceExtract; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, station: u8, experience: i32);
record_layout!(BrewingFuel; header: EventHeader, dimension: Handle, pos: BlockPos, fuel: i32, uses: i32);
record_layout!(InventoryPickupItem; header: EventHeader, dimension: Handle, pos: BlockPos, cart: Handle, item_entity: Handle, item: i32, count: i32);
record_layout!(BlockDispenseArmor; header: EventHeader, dimension: Handle, pos: BlockPos, entity: Handle, item: i32, slot: u8);
record_layout!(BlockShearEntity; header: EventHeader, dimension: Handle, pos: BlockPos, entity: Handle, tool: i32);
record_layout!(CrafterCraft; header: EventHeader, dimension: Handle, pos: BlockPos, item: i32, count: i32);
record_layout!(CompostItem; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, item: i32, layers: i32);
record_layout!(SpawnerSpawn; header: EventHeader, dimension: Handle, pos: BlockPos, entity: Handle, entity_type: i32, location: Location, trial: u8);
record_layout!(BeaconEffect; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, effect: i32, amplifier: i32, duration: i32, primary: u8);
record_layout!(BlockDispenseLoot; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, trial: u8);
record_layout!(VaultChangeState; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, from: u8, to: u8);
record_layout!(EntityReceiveGameEvent; header: EventHeader, entity: Handle, dimension: Handle, source_entity: Handle, event: u8, location: Location);
record_layout!(BlockDamage; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, state: Handle, face: u8, item: i32, insta_break: u8);
record_layout!(BlockDamageAbort; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, state: Handle, item: i32);
record_layout!(BlockCanBuild; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, state: Handle, buildable: u8);
record_layout!(PlayerHarvestBlock; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, state: Handle, hand: u8);
record_layout!(PlayerShearEntity; header: EventHeader, player: Handle, entity: Handle, dimension: Handle, tool: i32, hand: u8);
record_layout!(PlayerFish; header: EventHeader, player: Handle, hook: Handle, caught: Handle, dimension: Handle, state: u8, hand: u8);
record_layout!(PlayerBedEnter; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, result: u8);
record_layout!(PlayerBedLeave; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, forced: u8);
record_layout!(ExplosionPrime; header: EventHeader, source: Handle, source_type: i32, location: Location, power: f32, fire: u8);
record_layout!(EntityPortal; header: EventHeader, entity: Handle, entity_type: i32, location: Location, to: Handle, portal: u8);
record_layout!(PlayerToggle; header: EventHeader, player: Handle, toggle: u8, state: u8);
record_layout!(PlayerSwapHands; header: EventHeader, player: Handle, main_hand: i32, main_count: i32, off_hand: i32, off_count: i32);
record_layout!(PlayerItemDamage; header: EventHeader, player: Handle, item: i32, hand: u8, original: i32);
record_layout!(PlayerItemBreak; header: EventHeader, player: Handle, item: i32, hand: u8);
record_layout!(EntityPickupItem; header: EventHeader, subject: EntitySubject, item: Handle, item_id: i32, count: i32);
record_layout!(EntityTeleport; header: EventHeader, subject: EntitySubject, to: Location);
record_layout!(EntityCombust; header: EventHeader, subject: EntitySubject, combuster: Handle, ticks: i32, cause: u8);
record_layout!(ItemDespawn; header: EventHeader, subject: EntitySubject, item_id: i32, count: i32);
record_layout!(ItemMerge; header: EventHeader, subject: EntitySubject, target: Handle, item_id: i32, count: i32, target_count: i32);
record_layout!(EntityResurrect; header: EventHeader, subject: EntitySubject, player: Handle, item_id: i32, hand: u8);
record_layout!(PlayerItemMend; header: EventHeader, player: Handle, orb: Handle, item: i32, experience: i32, original: i32, slot: u8);
record_layout!(InventoryCreative; header: EventHeader, player: Handle, slot: i32, item: i32, count: i32);
record_layout!(PlayerAnimation; header: EventHeader, player: Handle, item: i32, hand: u8);
record_layout!(EnchantItem; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, item: i32, button: i32, required_level: i32, enchantments: i32);
record_layout!(TradeSelect; header: EventHeader, player: Handle, merchant: Handle, index: i32, item: i32, count: i32);
record_layout!(PlayerTrade; header: EventHeader, player: Handle, merchant: Handle, index: i32, item: i32, count: i32, cost_a: i32, count_a: i32, cost_b: i32, count_b: i32, uses: i32, user: u64);
record_layout!(StonecutterSelect; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, index: i32, item: i32, recipe: Str);
record_layout!(LoomSelect; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, index: i32, pattern: i32, banner: i32, dye: i32);
record_layout!(PrepareResult; header: EventHeader, player: Handle, container: i32, menu_type: i32, slot: i32, item: i32, count: i32, cost: i32, addition: i32, map_id: i32, recipe: Str);
record_layout!(RecipeDiscover; header: EventHeader, player: Handle, recipe: Str);
record_layout!(RecipeBookClick; header: EventHeader, player: Handle, container: i32, display: i32, recipe: Str, use_max_items: u8);
record_layout!(PrepareEnchant; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, item: i32, cost_0: i32, cost_1: i32, cost_2: i32, clue_0: i32, clue_1: i32, clue_2: i32, level_0: i32, level_1: i32, level_2: i32);
record_layout!(LecternTake; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, item: i32, page: i32);
record_layout!(BookEdit; header: EventHeader, player: Handle, slot: i32, signing: u8, title: Str, pages: *const Str, count: usize);
record_layout!(PlayerMove; header: EventHeader, player: Handle, from: Location, to: Location, from_yaw: f32, from_pitch: f32, yaw: f32, pitch: f32, on_ground: u8);
record_layout!(InventorySearch; header: EventHeader, dimension: Handle, origin: BlockPos, target: BlockPos, cart: Handle, container: Handle, found: u8, pull: u8, dropper: u8);
record_layout!(ClientOptions; header: EventHeader, player: Handle, language: Str, view_distance: i32, chat_visibility: u8, chat_colors: u8, model_customisation: u8, main_hand: u8, text_filtering: u8, allows_listing: u8, particle_status: u8);
record_layout!(LocaleChange; header: EventHeader, player: Handle, previous: Str, language: Str);
record_layout!(ResourcePackStatus; header: EventHeader, player: Handle, pack: Uuid, action: u8);
record_layout!(PlayerInput; header: EventHeader, player: Handle, previous: u8, flags: u8);
record_layout!(PlayerJump; header: EventHeader, player: Handle, from: Location, to: Location);
record_layout!(PlayerKick; header: EventHeader, player: Handle, reason: Bytes);
record_layout!(AdvancementCriterion; header: EventHeader, player: Handle, advancement: Str, criterion: Str);
record_layout!(AdvancementDone; header: EventHeader, player: Handle, advancement: Str);
record_layout!(PlayerOpenSign; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, side: u8);
record_layout!(PlayerItemCooldown; header: EventHeader, player: Handle, item: i32, ticks: i32, group: Str);
record_layout!(PlayerLeashEntity; header: EventHeader, player: Handle, entity: Handle, holder: Handle, dimension: Handle);
record_layout!(PlayerUnleashEntity; header: EventHeader, player: Handle, entity: Handle, holder: Handle, dimension: Handle);
record_layout!(EntityUnleash; header: EventHeader, subject: EntitySubject, holder: Handle, reason: u8);
record_layout!(EntityPotionEffect; header: EventHeader, subject: EntitySubject, previous: MobEffect, proposed: MobEffect, action: u8);
record_layout!(EntityKnockback; header: EventHeader, subject: EntitySubject, strength: f64, x: f64, y: f64, z: f64);
record_layout!(EntityDropItem; header: EventHeader, subject: EntitySubject, item_id: i32, count: i32);
record_layout!(EntityToggleGlide; header: EventHeader, subject: EntitySubject, enabled: u8);
record_layout!(EntityToggleSwim; header: EventHeader, subject: EntitySubject, enabled: u8);
record_layout!(EntityInteract; header: EventHeader, entity: Handle, dimension: Handle, pos: BlockPos, state: Handle);
record_layout!(PlayerItemFrameChange; header: EventHeader, player: Handle, frame: Handle, item_id: i32, action: u8);
record_layout!(PlayerNameEntity; header: EventHeader, player: Handle, entity: Handle, name: Str);
record_layout!(PlayerRiptide; header: EventHeader, player: Handle, hand: u8, strength: f32);
record_layout!(PlayerElytraBoost; header: EventHeader, player: Handle, hand: u8, count: i32);
record_layout!(PlayerArmorChange; header: EventHeader, player: Handle, slot: u8, previous: i32, current: i32);
record_layout!(PlayerSetSpawn; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, yaw: f32, pitch: f32, cause: u8, forced: u8);
record_layout!(PlayerStopUsingItem; header: EventHeader, player: Handle, hand: u8, item_id: i32, ticks: i32);
record_layout!(PotionSplash; header: EventHeader, subject: EntitySubject, owner: Handle, potion: i32);
record_layout!(LingeringPotionSplash; header: EventHeader, subject: EntitySubject, owner: Handle, potion: i32);
record_layout!(AreaEffectCloudApply; header: EventHeader, subject: EntitySubject, target: Handle, radius: f32);
record_layout!(ExpBottle; header: EventHeader, subject: EntitySubject, experience: i32);
record_layout!(FireworkExplode; header: EventHeader, subject: EntitySubject, owner: Handle);
record_layout!(EntityPlace; header: EventHeader, player: Handle, location: Location, entity_type: i32);
record_layout!(SheepDyeWool; header: EventHeader, subject: EntitySubject, player: Handle, previous: i32, proposed: i32);
record_layout!(SheepRegrowWool; header: EventHeader, subject: EntitySubject);
record_layout!(SlimeSplit; header: EventHeader, subject: EntitySubject, size: i32, count: i32);
record_layout!(CreeperPower; header: EventHeader, subject: EntitySubject, bolt: Handle);
record_layout!(PigZap; header: EventHeader, subject: EntitySubject, bolt: Handle);
record_layout!(StriderTemperatureChange; header: EventHeader, subject: EntitySubject, cold: u8);
record_layout!(BatToggleSleep; header: EventHeader, subject: EntitySubject, resting: u8);
record_layout!(PiglinBarter; header: EventHeader, subject: EntitySubject, stacks: i32);
record_layout!(VillagerCareerChange; header: EventHeader, subject: EntitySubject, previous: i32, proposed: i32);
record_layout!(VillagerAcquireTrade; header: EventHeader, subject: EntitySubject, cost: i32, result: i32, count: i32, uses: i32, max_uses: i32);
record_layout!(VillagerReplenishTrade; header: EventHeader, subject: EntitySubject, cost: i32, result: i32, count: i32, uses: i32, max_uses: i32);
record_layout!(HorseJump; header: EventHeader, subject: EntitySubject, rider: Handle, scale: i32);
record_layout!(EntityEnterLoveMode; header: EventHeader, subject: EntitySubject, player: Handle, ticks: i32);
record_layout!(EntitySpellCast; header: EventHeader, subject: EntitySubject, spell: i32);
record_layout!(PlayerChangedMainHand; header: EventHeader, player: Handle, previous: u8, current: u8);
record_layout!(PlayerReadyArrow; header: EventHeader, player: Handle, hand: u8, weapon: i32, ammo: i32, count: i32);
record_layout!(PlayerVelocity; header: EventHeader, player: Handle, x: f64, y: f64, z: f64);
record_layout!(PlayerFlowerPotManipulate; header: EventHeader, player: Handle, dimension: Handle, pos: BlockPos, previous: Handle, current: Handle, planting: u8);
record_layout!(PlayerHealthChange; header: EventHeader, player: Handle, previous: f32, current: f32);
record_layout!(PlayerAbsorptionChange; header: EventHeader, player: Handle, previous: f32, current: f32);
record_layout!(PlayerAirChange; header: EventHeader, player: Handle, previous: i32, current: i32);
record_layout!(PlayerFreezeChange; header: EventHeader, player: Handle, previous: i32, current: i32);
record_layout!(PlayerBurningChange; header: EventHeader, player: Handle, previous: u8, current: u8);
record_layout!(PlayerLevelChange; header: EventHeader, player: Handle, previous: i32, current: i32);
record_layout!(PlayerSaturationChange; header: EventHeader, player: Handle, previous: f32, current: f32);
record_layout!(PlayerExhaustionChange; header: EventHeader, player: Handle, previous: f32, current: f32);
record_layout!(PlayerGroundChange; header: EventHeader, player: Handle, previous: u8, current: u8);
record_layout!(PlayerHandChange; header: EventHeader, player: Handle, slot: i32, previous: Item, current: Item);
record_layout!(PlayerAttributeChange; header: EventHeader, player: Handle, attribute: i32, old_base: f64, base: f64, previous: f64, current: f64);
record_layout!(EntityHealthChange; header: EventHeader, subject: EntitySubject, previous: f32, current: f32);
record_layout!(EntityAirChange; header: EventHeader, subject: EntitySubject, previous: i32, current: i32);
record_layout!(EntityFreezeChange; header: EventHeader, subject: EntitySubject, previous: i32, current: i32);
record_layout!(EntityBurningChange; header: EventHeader, subject: EntitySubject, previous: u8, current: u8);
record_layout!(EntityGroundChange; header: EventHeader, subject: EntitySubject, previous: u8, current: u8);
record_layout!(EntityAggressionChange; header: EventHeader, subject: EntitySubject, previous: u8, current: u8);
record_layout!(EntityBabyChange; header: EventHeader, subject: EntitySubject, previous: u8, current: u8);
record_layout!(EntityWaterChange; header: EventHeader, subject: EntitySubject, previous: u8, current: u8);
record_layout!(EntityArrowCountChange; header: EventHeader, subject: EntitySubject, previous: i32, current: i32);
record_layout!(EntityStingerCountChange; header: EventHeader, subject: EntitySubject, previous: i32, current: i32);
record_layout!(EntityFlagsChange; header: EventHeader, subject: EntitySubject, previous: u32, current: u32);
record_layout!(EntityEquipmentChange; header: EventHeader, subject: EntitySubject, slot: i32, previous: Item, current: Item);
record_layout!(EntityAttributeChange; header: EventHeader, subject: EntitySubject, attribute: i32, old_base: f64, base: f64, previous: f64, current: f64);
record_layout!(AttributeInfo; base: f64, value: f64, default_base: f64, min: f64, max: f64, modifiers: u32);
record_layout!(AttributeModifier; amount: f64, operation: u8);
record_layout!(EntityBounds; min_x: f64, min_y: f64, min_z: f64, max_x: f64, max_y: f64, max_z: f64);
record_layout!(DamageInfo; damage_type: i32, attacker: Handle, direct: Handle, attacker_uuid: Uuid, original: f32, attacker_is_player: u8, editable: u8);
record_layout!(NavigationInfo; target: Location, speed: f64, nodes: u32, next: u32, remaining: u32, reach: i32, state: u8);
record_layout!(GoalInfo; user: u64, interval: u32, priority: u8, enabled: u8, running: u8);
record_layout!(ClockInfo; ticks: i64, fraction: f32, rate: f32, paused: u8);
record_layout!(WeatherInfo; rain_time: i32, thunder_time: i32, clear_time: i32, rain_level: f32, thunder_level: f32, kind: u8);
record_layout!(BorderInfo; x: f64, z: f64, size: f64, target: f64, remaining: i64, damage: f64, buffer: f64, warning_blocks: i32, warning_seconds: i32);
record_layout!(AccountInfo; balance: i64, revision: u64);
// 1.4
record_layout!(PermissionSubject; player: Handle, uuid: Uuid, name: Str, level: u8, dimension: Handle);
layout!(PlayerView, 48, U; yaw: 0, pitch: 4, selected_slot: 8, flags: 12, velocity: 16, latency_ms: 40, eye_height: 44);
layout!(PlayerRef, 32, U; uuid: 0, player: 16, hidden: 24, reserved: 28);
layout!(SpawnPoint, 40, U; at: 0, yaw: 32, pitch: 36);
layout!(NameTag, 16 + 4 * P, P; size: 0, reserved: 4, prefix: 8, suffix: 8 + 2 * P, color: 8 + 4 * P, visibility: 12 + 4 * P, collision: 13 + 4 * P, see_invisible: 14 + 4 * P, reserved2: 15 + 4 * P);
layout!(ParticlePoint, 48, U; x: 0, y: 8, z: 16, dx: 24, dy: 28, dz: 32, speed: 36, count: 40, reserved: 44);
layout!(BlockWrite, 24, U; pos: 0, reserved: 12, state: 16);
layout!(DamageSpec, 56, U; size: 0, damage_type: 4, attacker: 8, direct: 16, x: 24, y: 32, z: 40, flags: 48, reserved: 52);
layout!(BlockHit, 56, U; pos: 0, face: 12, x: 16, y: 24, z: 32, state: 40, distance: 48);
layout!(WindowSlot, 16, U; item: 0, rule: 8, reserved: 9, reserved2: 10, reserved3: 12);
layout!(WindowEdit, 16, U; slot: 0, rule: 4, reserved: 5, reserved2: 6, item: 8);
layout!(WindowSpec, aligned(24 + 3 * P, U), U; size: 0, reserved: 4, title: 8, kind: 8 + 2 * P, flags: 9 + 2 * P, reserved2: 10 + 2 * P, count: 12 + 2 * P, slots: 16 + 2 * P, user: aligned(16 + 3 * P, U));
layout!(Offer, 32, U; first: 0, second: 8, result: 16, max_uses: 24, experience: 28);
layout!(DimensionInfo, 40, U; min_y: 0, height: 4, sea_level: 8, has_ceiling: 12, has_skylight: 13, reserved: 14, coordinate_scale: 16, difficulty: 24, reserved2: 28, seed: 32);
layout!(BlockInfo, 40, U; flags: 0, block: 4, first_state: 8, state_count: 16, map_color: 20, light: 24, hardness: 28, blast_resistance: 32, reserved: 36);
layout!(StructureInfo, 40, U; extent: 0, reserved: 12, blocks: 16, block_entities: 24, entities: 28, data_version: 32, reserved2: 36);
layout!(PlaceSpec, 64, U; size: 0, reserved: 4, dimension: 8, at: 16, rotation: 28, mirror: 29, reserved2: 30, edit: 32, flags: 36, clip_min: 40, clip_max: 52);
layout!(ChunkTicket, 32, U; ticket: 0, dimension: 8, x: 16, z: 20, radius: 24, level: 28, persist: 29, reserved: 30);
layout!(ServerMetrics, 64, U; tps: 0, mean_mspt: 8, peak_mspt: 16, target_tps: 24, players: 32, max_players: 36, islands: 40, reserved: 44, uptime_ticks: 48, stale: 56, reserved2: 60);
layout!(SectionView, 16 + 2 * P, P; palette: 0, palette_count: P, bits: 4 + P, data: 8 + P, data_count: 8 + 2 * P, reserved: 12 + 2 * P);
layout!(BlockEntityView, 16 + 2 * P, P; pos: 0, kind: 12, nbt: 16);
layout!(ChunkView, 32 + 3 * P, P; size: 0, x: 4, z: 8, min_section: 12, sections: 16, section_count: 16 + P, block_entity_count: 20 + P, heightmaps: 24 + P, block_entities: 24 + 2 * P, entity_count: 24 + 3 * P, reserved: 28 + 3 * P);
layout!(SenderInfo, 64, U; kind: 0, reserved: 4, player: 8, entity: 16, level: 24, reserved2: 28, location: 32);
layout!(AccountRow, 24, U; player: 0, balance: 16);
layout!(BlockChange, 64, U; pos: 0, cause: 12, reserved: 13, reserved2: 14, before: 16, after: 24, actor: 32, actor_uuid: 40, actor_type: 56, reserved3: 60);
layout!(EntityDrops, 96, U; header: 0, subject: 8, attacker: 72, attacker_uuid: 80);
layout!(EntityDamaged, 72, U; header: 0, target: 8, attacker: 32, attacker_uuid: 40, damage_type: 56, dealt: 60, absorbed: 64, killed: 68);
layout!(EntityLoaded, 72, U; header: 0, subject: 8);
layout!(CustomClick, 16 + 4 * P, U; header: 0, player: 8, id: 16, payload: 16 + 2 * P);
layout!(WindowClick, 48, U; header: 0, player: 8, window: 16, slot: 20, input: 24, button: 28, region: 32, reserved: 36, user: 40);
layout!(WindowClose, 40, U; header: 0, player: 8, window: 16, reserved: 20, user: 24, reason: 32, reserved2: 36);
layout!(PlayerDying, 64, U; header: 0, player: 8, damage_type: 16, reserved: 20, attacker: 24, attacker_uuid: 32, direct: 48, attacker_is_player: 56, reserved2: 60);
layout!(Announcement, 48 + 2 * P, U; header: 0, player: 8, uuid: 16, kind: 32, reserved: 36, killer: 40, text: 48);
layout!(LoginVerdict, aligned(32 + 7 * P, U), U; header: 0, uuid: 8, name: 24, address: 24 + 2 * P, verdict: 24 + 4 * P, reserved: 28 + 4 * P, reason: 32 + 4 * P, reply: 32 + 6 * P);
layout!(ContainerChange, 80, U; header: 0, player: 8, container: 16, reserved: 20, dimension: 24, pos: 32, reserved2: 44, entity: 48, slot: 56, before: 60, after: 68, reserved3: 76);
layout!(BlockChanges, aligned(24 + P, U), U; header: 0, dimension: 8, changes: 16, count: 16 + P, reserved: 20 + P);
layout!(RegionCross, 112, U; header: 0, player: 8, region: 16, user: 24, entered: 32, cause: 36, can_cancel: 40, reserved: 44, from: 48, to: 80);
