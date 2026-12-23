"""「1.4 待接」名单：原生契约里已经有、组件契约还没接的入口、事件和字段。
What the native contract has and the component contract does not carry yet.

组件契约仍是 1.3.0，这张名单让它在原生契约继续追加时保持不变。接上一项就把它从名单里删掉，
再重新生成。名单里有而契约里没有的名字直接报错；契约里新增了却没列进来的，
`generate.py --check` 会报生成文件过期。
The component contract stays at 1.3.0 while the native one grows. Remove a name here when
it is carried, then regenerate. A name the contract does not have is an error, and
`generate.py --check` reports stale files for an addition that is not listed.
"""

FUNCTIONS = set("""
player_view player_text online_players find_player player_by_uuid known_name set_held_slot
set_flight respawn effects capture_player restore_player player_spawn set_player_spawn
set_hidden set_sees_hidden set_name_tag set_tab_order open_player close_player title_json
clear_title action_bar_json kick_json set_sidebar show_experience show_blocks particles_at
sound_at send_resource_pack remove_resource_pack spawn_entity_data entity_data
merge_entity_data set_entity_rotation damage push raycast_block is_free teleport mount
vehicle_of passengers_of leashed_by give_item take_items count_items drop_item set_cooldown
cooldown give_experience damage_item roll_loot event_weapon event_item_copy
set_event_item_copies event_grid set_event_result set_event_sign_lines set_event_vector
set_death_outcome chat_recipients chat_content set_event_text deny_login_json open_window
window_item set_window_slots window_text close_window open_merchant dimension_key
find_dimension dimensions dimension_info game_rule set_game_rule world_spawn set_world_spawn
block_info turn_state block_entities_in fill_blocks write_area write_blocks capture_structure
decode_structure encode_structure structure_info free_structure place_structure set_biome
when_loaded acquire_chunk_ticket_at chunk_tickets watch_region unwatch_region listen_in
watch_blocks create_map paint_map send_map island_time_left server_metrics read_chunk
regenerate_chunk reply sender_info run_command permission_node_at refresh_commands
override_command share_currency currency_top sync_currency provide_call call_service remote
remote_schedule remote_log run_together retire_reason last_error on_islands_merged
world_directory
""".split())

EVENTS = set("""
ENTITY_DROPS ENTITY_DAMAGED ENTITY_LOADED CUSTOM_CLICK WINDOW_CLICK WINDOW_CLOSE PLAYER_DYING
ANNOUNCEMENT LOGIN_VERDICT CONTAINER_CHANGE BLOCK_CHANGES REGION_CROSS
""".split())

# 旧记录末尾补的字段。 / Fields appended to records that components already receive.
FIELDS = {
    ("UseEntity", "target"),
    ("PlayerTeleport", "cause"),
    ("PlayerTeleport", "reserved"),
    ("PlayerDeath", "attacker"),
    ("PlayerDeath", "attacker_uuid"),
    ("ContainerOpen", "dimension"),
    ("ContainerOpen", "pos"),
    ("ContainerOpen", "container"),
    ("ContainerOpen", "entity"),
    ("ContainerClose", "dimension"),
    ("ContainerClose", "pos"),
    ("ContainerClose", "reserved"),
    ("ContainerClose", "entity"),
    ("PlayerTrade", "user"),
    ("PermissionSubject", "dimension"),
}


def keep(record, fields):
    """去掉待接字段。 / Drop the fields that are not carried yet."""
    names = {name for name, _ in fields}
    missing = {field for owner, field in FIELDS if owner == record} - names
    if missing:
        raise SystemExit(f"pending fields missing from {record}: {sorted(missing)}")
    return [(name, ty) for name, ty in fields if (record, name) not in FIELDS]
