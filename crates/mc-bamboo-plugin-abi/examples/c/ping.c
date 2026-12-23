/* 最小的原生 C 插件：/cping 回一句话，拦下内容是 spam 的聊天。编译和打包见 docs/plugin-guide.md
 * 的「用 C 写原生插件」。
 * The smallest native C plugin: /cping answers, and chat saying exactly "spam" is refused.
 *
 * Linux    cc -std=c11 -O2 -shared -fPIC -fvisibility=hidden -I ../../include ping.c -o libc_ping.so
 * macOS    cc -std=c11 -O2 -shared -fvisibility=hidden -I ../../include ping.c -o libc_ping.dylib
 * Windows  cl /nologo /utf-8 /std:c11 /O2 /LD /I ..\..\include ping.c /Fe:c_ping.dll
 */
#include "bamboo_plugin.h"
#include <string.h>

/* 函数表一直有效，存着用；装载时给的字符串只在当时有效。
 * The table stays valid and may be kept; strings given while loading do not. */
static const BambooHostTable *host;

static BambooStatus on_command(BambooHandle player, BambooStr arguments, uint64_t user) {
    (void)arguments;
    (void)user;
    /* 控制台没有玩家，句柄是 0。 / The console is no player; its handle is 0. */
    if (player == 0) return host->log(BAMBOO_LOG_INFO, bamboo_str("pong from C"));
    return host->message(player, bamboo_str("pong from C"), 0);
}

static BambooStatus on_chat(BambooEventHeader *event, uint64_t user) {
    /* 只登记了聊天，所以一定是它。监听几种事件时先看 event->kind。
     * Only chat was asked for. With several events, look at event->kind first. */
    const BambooPlayerChat *chat = (const BambooPlayerChat *)event;
    (void)user;
    /* 字符串不带结尾的 0，要按 len 比。 / Strings have no terminating zero; compare by len. */
    if (chat->text.len == 4 && memcmp(chat->text.ptr, "spam", 4) == 0)
        event->flags |= BAMBOO_CANCELLED;
    return BAMBOO_OK;
}

static BambooStatus on_load(const BambooHostTable *table, const BambooLoadInfo *info) {
    BambooStatus status;
    (void)info;
    host = table;
    status = host->command(bamboo_str("cping"), 0, on_command, 0);
    if (status != BAMBOO_OK) return status;
    return host->listen(BAMBOO_PLAYER_CHAT, BAMBOO_NORMAL, 0, on_chat, 0);
}
static BambooStatus on_enable(void) { return BAMBOO_OK; }
static BambooStatus on_disable(void) { return BAMBOO_OK; }

BAMBOO_EXPORT const BambooPluginDescriptor *bamboo_plugin_v1(void) {
    /* 只用了 1.0 就有的函数，小版本填 0，1.0 起的服务端都装得上。
     * Everything used here exists since 1.0, so 0 lets every 1.x server load it. */
    static const BambooPluginDescriptor descriptor = {
        sizeof(BambooPluginDescriptor), BAMBOO_ABI_MAJOR, 0, on_load, on_enable, on_disable};
    return &descriptor;
}
