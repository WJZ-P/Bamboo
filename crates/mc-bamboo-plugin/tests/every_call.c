/* 把 1.4 加的每个函数都调一遍：装载、启用、事件和后台任务里各一遍。写的参数都说得通，所以每个都
   该有个像样的回答，而不是崩掉。tests/every_call.rs 编译、装上它，再查下面那张表。
   Call everything 1.4 added once while loading, enabling, in an event and in a background task.
   tests/every_call.rs builds and loads this, then checks the table below. */
#include <math.h>
#include <stddef.h>
#include "bamboo_plugin.h"

#if defined(_WIN32)
#define EXPORT __declspec(dllexport)
#else
#define EXPORT __attribute__((visibility("default")))
#endif

#define CALLS 125
enum { LOADING, ENABLING, EVENT, BACKGROUND, PLACES };

typedef struct Call {
    const char *name;
    BambooStatus status;
} Call;
EXPORT Call every_call[PLACES][CALLS];
EXPORT volatile int every_call_done[PLACES];

static const BambooHostTable *host;

#define TEXT(s) ((BambooStr){(const uint8_t *)(s), sizeof(s) - 1})

static BambooStatus on_task(BambooHandle player, uint64_t user) {
    (void)player, (void)user;
    return BAMBOO_OK;
}
static BambooStatus on_chunk(const BambooChunkView *view, uint64_t user) {
    (void)view, (void)user;
    return BAMBOO_OK;
}
static BambooStatus on_merge(uint64_t slot, BambooStr kept, BambooStr dropped,
                             BambooTextBuffer *out, uint64_t user) {
    (void)slot, (void)kept, (void)dropped, (void)out, (void)user;
    return BAMBOO_OK;
}
static BambooStatus on_service(BambooStr caller, BambooStr request, BambooServiceAnswerFn answer,
                               uint8_t *output, uint64_t user) {
    (void)caller, (void)user;
    return answer(output, request);
}
static BambooStatus on_event(BambooEventHeader *event, uint64_t user);

static void everything(int place) {
    static const uint8_t nbt[2] = {10, 0};
    BambooStr lines[4] = {TEXT("\"a\""), TEXT("\"b\""), TEXT("\"c\""), TEXT("\"d\"")};
    BambooHandle states[1] = {1}, handles[1], handle = 0;
    BambooBytes bytes = {nbt, sizeof nbt};
    BambooLocation at = {.y = 64};
    BambooSpawnPoint spawn = {.at = at}, spawn_out;
    BambooArea area = {.max = {1, 1, 1}};
    BambooDataTarget who = {.owner = 1, .kind = BAMBOO_DATA_PLAYER}, passenger;
    BambooUuid uuid = {1, 2};
    BambooVelocity push = {0, 1, 0};
    BambooTaskPlan plan = {.kind = BAMBOO_TASK_GLOBAL};
    BambooTask task = {on_task, on_task, 0};
    BambooNameTag tag = {.size = sizeof tag,
                         .color = -1,
                         .visibility = BAMBOO_NAME_TAG_KEEP,
                         .collision = BAMBOO_NAME_TAG_KEEP,
                         .see_invisible = BAMBOO_NAME_TAG_KEEP};
    BambooBlockWrite cell = {.pos = {0, 64, 0}, .state = 1};
    BambooParticlePoint point = {.count = 1};
    BambooDamageSpec damage = {.size = sizeof damage};
    BambooWindowSlot slots[5] = {0};
    BambooWindowSpec window = {.size = sizeof window,
                               .title = TEXT("\"w\""),
                               .kind = BAMBOO_WINDOW_HOPPER,
                               .count = 5,
                               .slots = slots};
    BambooWindowEdit edit = {0};
    BambooOffer offer = {.first = 1, .result = 1, .max_uses = 1};
    BambooPlaceSpec spec = {.size = sizeof spec};
    BambooPlayerView view;
    BambooPlayerRef ref;
    BambooMobEffect effect;
    BambooBlockHit hit;
    BambooDimensionInfo dimension;
    BambooBlockInfo block;
    BambooBlockPos pos;
    BambooStructureInfo structure;
    BambooChunkTicket ticket;
    BambooServerMetrics metrics;
    BambooSenderInfo sender;
    BambooAccountRow account;
    uint8_t written[64], small = 0;
    BambooTextBuffer text = {written, sizeof written, 0};
    uint32_t count = 0;
    int32_t number = 0, room = 0;
    float real = 0;
    int at_call = 0;

#define CALL(call) every_call[place][at_call++] = (Call){#call, host->call}
    CALL(player_view(1, &view, sizeof view));
    CALL(player_text(1, BAMBOO_PLAYER_TEXT_BRAND, &text));
    CALL(online_players(&ref, 1, &count));
    CALL(find_player(TEXT("a.b"), &ref));
    CALL(player_by_uuid(uuid, &ref));
    CALL(known_name(uuid, &text));
    CALL(set_held_slot(1, 3));
    CALL(set_flight(1, 0, 0, NAN));
    CALL(respawn(1, &at));
    CALL(effects(who, &effect, 1, &count));
    CALL(capture_player(1, BAMBOO_PART_ALL, &text));
    CALL(restore_player(1, bytes, BAMBOO_PART_ALL, 0, on_task, on_task));
    CALL(player_spawn(1, &spawn_out));
    CALL(set_player_spawn(1, &spawn, 0));
    CALL(set_hidden(1, BAMBOO_HIDE_BODY));
    CALL(set_sees_hidden(1, 1));
    CALL(set_name_tag(1, &tag));
    CALL(set_tab_order(1, 0));
    CALL(open_player(uuid, 0, on_task, on_task));
    CALL(close_player(1, 0));
    CALL(title_json(1, TEXT("\"a\""), TEXT(""), 0, 0, 0));
    CALL(clear_title(1, 0));
    CALL(action_bar_json(1, TEXT("\"a\"")));
    CALL(kick_json(1, TEXT("\"a\"")));
    CALL(set_sidebar(1, TEXT("\"a\""), lines, 1));
    CALL(show_experience(1, -1, -1.0f));
    CALL(show_blocks(1, 1, &cell, 1));
    CALL(particles_at(1, TEXT("minecraft:flame"), &point, 1, states, 1, 0));
    CALL(sound_at(at, TEXT("minecraft:block.bell.use"), 0, 1.0f, 1.0f, states, 1));
    CALL(send_resource_pack(1, uuid, TEXT("https://example.com/a.zip"), TEXT(""), 0, TEXT("")));
    CALL(remove_resource_pack(1, uuid));
    CALL(spawn_entity_data(0, at, 0.0f, 0.0f, bytes, &handle));
    CALL(entity_data(1, &text));
    CALL(merge_entity_data(1, bytes));
    CALL(set_entity_rotation(1, 0.0f, 0.0f, 0.0f));
    CALL(damage(who, 1.0f, &damage, &real));
    CALL(push(who, push));
    CALL(raycast_block(at, at, 0, &hit));
    CALL(is_free(who, at, &small));
    CALL(teleport(who, at, 0.0f, 0.0f, 0, 0, on_task, on_task));
    CALL(mount(who, 1));
    CALL(vehicle_of(who, &handle));
    CALL(passengers_of(1, &passenger, 1, &count));
    CALL(leashed_by(who, handles, 1, &count));
    CALL(give_item(who, 1, 1, 0, &number));
    CALL(take_items(who, 1, 1, 0, &number));
    CALL(count_items(who, 1, &number, &room));
    CALL(drop_item(at, 1, NULL, NULL, &handle));
    CALL(set_cooldown(1, TEXT("minecraft:ender_pearl"), 0));
    CALL(cooldown(1, TEXT("minecraft:ender_pearl"), &number));
    CALL(give_experience(1, 0));
    CALL(damage_item(1, 0, 0));
    CALL(roll_loot(TEXT("minecraft:chests/igloo_chest"), at, 1, 1, 0, handles, 1, &count));
    CALL(event_weapon(&handle));
    CALL(event_item_copy(0, &handle));
    CALL(set_event_item_copies(states, 1));
    CALL(event_grid(0, &handle));
    CALL(set_event_result(1));
    CALL(set_event_sign_lines(lines, 4));
    CALL(set_event_vector(0.0, 0.0, 0.0));
    CALL(set_death_outcome(0));
    CALL(chat_recipients(states, 1));
    CALL(chat_content(TEXT("\"a\"")));
    CALL(set_event_text(TEXT("\"a\"")));
    CALL(deny_login_json(TEXT("\"a\"")));
    CALL(open_window(1, &window, &number));
    CALL(window_item(1, 0, 0, &handle));
    CALL(set_window_slots(1, 0, &edit, 1));
    CALL(window_text(1, 0, &text));
    CALL(close_window(1, 0));
    CALL(open_merchant(1, TEXT("\"a\""), &offer, 1, 0, &number));
    CALL(dimension_key(1, &text));
    CALL(find_dimension(TEXT("minecraft:overworld"), &handle));
    CALL(dimensions(handles, 1, &count));
    CALL(dimension_info(1, &dimension, sizeof dimension));
    CALL(game_rule(1, TEXT("a.b"), &text));
    CALL(set_game_rule(1, TEXT("a.b"), TEXT("true")));
    CALL(world_spawn(&spawn_out));
    CALL(set_world_spawn(spawn));
    CALL(block_info(1, &block, sizeof block));
    CALL(turn_state(1, 0, 0, &handle));
    CALL(block_entities_in(area, &pos, 1, &count));
    CALL(fill_blocks(area, 1, states, 0, BAMBOO_EDIT_QUIET, &count));
    CALL(write_area(area, states, 1, 0, &count));
    CALL(write_blocks(1, &cell, 1, 0, &count));
    CALL(capture_structure(area, 0, &handle));
    CALL(decode_structure(bytes, &handle));
    CALL(encode_structure(1, &text));
    CALL(structure_info(1, &structure, sizeof structure));
    CALL(free_structure(1));
    CALL(place_structure(1, &spec, 0, on_task, on_task));
    CALL(set_biome(area, 0, &count));
    CALL(when_loaded(1, 0, 0, 0, 600, &handle, 0, on_task, on_task));
    CALL(acquire_chunk_ticket_at(1, 0, 0, 0, 0, 0, &handle));
    CALL(chunk_tickets(&ticket, 1, &count));
    CALL(watch_region(area, BAMBOO_WATCH_CROSSING, 0, &handle));
    CALL(unwatch_region(1));
    CALL(listen_in(BAMBOO_BLOCK_BREAK, 0, 0, on_event, 0));
    CALL(watch_blocks(1u << BAMBOO_CAUSE_PLAYER));
    CALL(create_map(&number));
    CALL(paint_map(0, 0, 0, 1, 2, bytes));
    CALL(send_map(1, 0, 0, 0, 1, 2, bytes));
    CALL(island_time_left(&count));
    CALL(server_metrics(&metrics, sizeof metrics));
    CALL(read_chunk(1, 0, 0, 0, on_chunk, 0));
    CALL(regenerate_chunk(1, 0, 0, 0, on_task, on_task));
    CALL(reply(TEXT("\"a\"")));
    CALL(sender_info(&sender, sizeof sender));
    CALL(run_command(1, 0, TEXT("say hi"), 0, on_task));
    CALL(permission_node_at(0, &text, &small));
    CALL(refresh_commands(1));
    CALL(override_command(TEXT("home")));
    CALL(share_currency(TEXT("coins"), TEXT("*")));
    CALL(currency_top(TEXT("coins"), 0, &account, 1, &count));
    CALL(sync_currency(TEXT("coins")));
    CALL(provide_call(TEXT("a.b"), 1, on_service, 0));
    CALL(call_service(TEXT("a.b"), 1, TEXT(""), &text));
    CALL(remote(&handle));
    CALL(remote_schedule(1, plan, task));
    CALL(remote_log(1, BAMBOO_LOG_INFO, TEXT("\"a\"")));
    CALL(run_together(&uuid, 1, 0, 0, on_task, on_task));
    CALL(retire_reason(&small));
    CALL(last_error(&text));
    CALL(on_islands_merged(0, on_merge, 0));
    CALL(world_directory(&text));
#undef CALL
    every_call_done[place] = at_call;
}

static BambooStatus on_event(BambooEventHeader *event, uint64_t user) {
    (void)event, (void)user;
    everything(EVENT);
    return BAMBOO_OK;
}
static BambooStatus background(BambooHandle player, uint64_t user) {
    (void)player, (void)user;
    everything(BACKGROUND);
    return BAMBOO_OK;
}

static BambooStatus on_load(const BambooHostTable *table, const BambooLoadInfo *info) {
    (void)info;
    if (table->size < sizeof *table) return BAMBOO_TOO_OLD;
    host = table;
    everything(LOADING);
    return host->listen(BAMBOO_PLAYER_JOIN, BAMBOO_NORMAL, 0, on_event, 0);
}
static BambooStatus on_enable(void) {
    BambooTask task = {background, NULL, 0};
    everything(ENABLING);
    return host->run_async(task);
}
static BambooStatus on_disable(void) { return BAMBOO_OK; }

EXPORT const BambooPluginDescriptor *bamboo_plugin_v1(void) {
    static const BambooPluginDescriptor descriptor = {
        sizeof descriptor, BAMBOO_ABI_MAJOR, BAMBOO_ABI_MINOR, on_load, on_enable, on_disable};
    return &descriptor;
}
