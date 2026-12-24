//! 1.4 的等区块、区块票、富豪榜和同步服务。
//! 1.4 waiting for chunks, chunk tickets, rankings and synchronous services.
use super::ok;
use crate::{Status, bindings};

/// 整片到齐后在拥有它的岛上 `on_task`，已经加载着的也算；`timeout` 刻没到齐是 `on_retired`。半径按
/// 区块算，0 就一块，最大 32。回调返回以后就不再替你留着。
///
/// Run `on_task` on the owning island once the square is loaded, even if it already is; `on_retired`
/// after `timeout` ticks. The radius counts chunks, 0 for one and 32 at most. The chunks are let go
/// when the callback returns.
pub fn when_loaded(
    dim: u64,
    x: i32,
    z: i32,
    radius: i32,
    timeout: u32,
    user: u64,
) -> Result<(), Status> {
    ok(bindings::when_loaded(
        dim, x, z, radius, timeout, false, user,
    ))
    .map(|_| ())
}
/// 同 [`when_loaded`]，但票归你：返回票号，用完自己 [`release_chunk_ticket`](super::release_chunk_ticket)。
/// As [`when_loaded`], but the ticket is yours: release it with
/// [`release_chunk_ticket`](super::release_chunk_ticket).
pub fn when_loaded_and_hold(
    dim: u64,
    x: i32,
    z: i32,
    radius: i32,
    timeout: u32,
    user: u64,
) -> Result<u64, Status> {
    ok(bindings::when_loaded(
        dim, x, z, radius, timeout, true, user,
    ))
}
/// 带半径和档位的区块票，`level` 是 `TICKET_*`；`persist` 时重启后还在。
/// A chunk ticket with a radius and a `TICKET_*` level; with `persist` it survives a restart.
pub fn acquire_chunk_ticket_at(
    dim: u64,
    x: i32,
    z: i32,
    radius: i32,
    level: u8,
    persist: bool,
) -> Result<u64, Status> {
    ok(bindings::acquire_chunk_ticket_at(
        dim, x, z, radius, level, persist,
    ))
}
/// 余额从多到少，跳过前 `offset` 名，取 `limit` 名，一次最多 1024。
/// Accounts by descending balance, skipping `offset` and returning up to `limit`, at most 1024.
pub fn currency_top(
    currency: &str,
    offset: u32,
    limit: u32,
) -> Result<Vec<bindings::AccountRow>, Status> {
    ok(bindings::currency_top(currency, offset, limit))
}
/// 发布一个别的插件能直接调的服务，每次调用来一次 `on_service_call`。`load` 里和以后都行；自己再发布
/// 一次就换成新的，`unregister_service` 撤掉。实例都忙时对方得到 `BUSY`。
///
/// Publish a service other plugins call directly; each call runs `on_service_call`. Works during
/// `load` and later; publishing again replaces your own offer, `unregister_service` withdraws it.
/// The caller gets `BUSY` while every instance is occupied.
pub fn provide_call(service: &str, version: u32, user: u64) -> Result<(), Status> {
    ok(bindings::provide_call(service, version, user))
}
