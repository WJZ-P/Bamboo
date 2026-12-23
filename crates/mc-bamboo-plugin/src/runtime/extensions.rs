//! Borrow every input only for its host call. Validate outputs before any side effect.
use super::{Status, abi, context, early, output, text};
pub(crate) unsafe extern "C" fn can_navigate_to(
    entity: abi::Handle,
    point: abi::Location,
    reach: i32,
    out: *mut u8,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.can_navigate_to(owner, entity, point, reach);
        unsafe { output(out, value.map(u8::from)) }
    })
}
pub(crate) unsafe extern "C" fn navigate_to(
    entity: abi::Handle,
    point: abi::Location,
    speed: f64,
    reach: i32,
    timeout: u32,
    out: *mut u32,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.navigate_to(owner, entity, point, speed, reach, timeout);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn navigation(
    entity: abi::Handle,
    out: *mut abi::NavigationInfo,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.navigation(owner, entity);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn navigation_node(
    entity: abi::Handle,
    index: u32,
    out: *mut abi::BlockPos,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.navigation_node(owner, entity, index);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn stop_navigation(entity: abi::Handle) -> Status {
    context(|ctx, owner| {
        let value = ctx.stop_navigation(owner, entity);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn pause_navigation(entity: abi::Handle) -> Status {
    context(|ctx, owner| {
        let value = ctx.pause_navigation(owner, entity);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn resume_navigation(entity: abi::Handle) -> Status {
    context(|ctx, owner| {
        let value = ctx.resume_navigation(owner, entity);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_navigation_speed(entity: abi::Handle, speed: f64) -> Status {
    context(|ctx, owner| {
        let value = ctx.set_navigation_speed(owner, entity, speed);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_home(entity: abi::Handle, point: abi::Location) -> Status {
    context(|ctx, owner| {
        let value = ctx.set_home(owner, entity, point);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn home(entity: abi::Handle, out: *mut abi::Location) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.home(owner, entity);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn clear_home(entity: abi::Handle) -> Status {
    context(|ctx, owner| {
        let value = ctx.clear_home(owner, entity);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn return_home(
    entity: abi::Handle,
    speed: f64,
    reach: i32,
    timeout: u32,
    out: *mut u32,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.return_home(owner, entity, speed, reach, timeout);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn look_at(entity: abi::Handle, point: abi::Location) -> Status {
    context(|ctx, owner| {
        let value = ctx.look_at(owner, entity, point);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn mob_jump(entity: abi::Handle) -> Status {
    context(|ctx, owner| {
        let value = ctx.mob_jump(owner, entity);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn add_goal(
    entity: abi::Handle,
    priority: u8,
    interval: u32,
    task: abi::Task,
) -> Status {
    if task.call.is_none() {
        return early!(INVALID, "the task has no function to call");
    }
    context(|ctx, owner| {
        let value = ctx.add_goal(owner, entity, priority, interval, task);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn goal(
    entity: abi::Handle,
    user: u64,
    out: *mut abi::GoalInfo,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.goal(owner, entity, user);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn set_goal_enabled(
    entity: abi::Handle,
    user: u64,
    enabled: u8,
) -> Status {
    if enabled > 1 {
        return early!(INVALID, "enabled is {enabled}, not 0 or 1");
    }
    let enabled = enabled != 0;
    context(|ctx, owner| {
        let value = ctx.set_goal_enabled(owner, entity, user, enabled);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_goal_priority(
    entity: abi::Handle,
    user: u64,
    priority: u8,
) -> Status {
    context(|ctx, owner| {
        let value = ctx.set_goal_priority(owner, entity, user, priority);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn remove_goal(entity: abi::Handle, user: u64) -> Status {
    context(|ctx, owner| {
        let value = ctx.remove_goal(owner, entity, user);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn goal_count(entity: abi::Handle, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.goal_count(owner, entity);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn clear_goals(entity: abi::Handle, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.clear_goals(owner, entity);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn world_clock(dim: abi::Handle, out: *mut abi::ClockInfo) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, _| {
        let value = ctx.world_clock(dim);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn set_world_time(dim: abi::Handle, ticks: i64) -> Status {
    context(|ctx, _| {
        let value = ctx.set_world_time(dim, ticks);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn add_world_time(dim: abi::Handle, ticks: i64) -> Status {
    context(|ctx, _| {
        let value = ctx.add_world_time(dim, ticks);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_clock_rate(dim: abi::Handle, rate: f32) -> Status {
    context(|ctx, _| {
        let value = ctx.set_clock_rate(dim, rate);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_clock_paused(dim: abi::Handle, paused: u8) -> Status {
    if paused > 1 {
        return early!(INVALID, "paused is {paused}, not 0 or 1");
    }
    let paused = paused != 0;
    context(|ctx, _| {
        let value = ctx.set_clock_paused(dim, paused);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn world_weather(
    dim: abi::Handle,
    out: *mut abi::WeatherInfo,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, _| {
        let value = ctx.world_weather(dim);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn set_weather(dim: abi::Handle, kind: u8, duration: i32) -> Status {
    context(|ctx, _| {
        let value = ctx.set_weather(dim, kind, duration);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn world_border(
    dim: abi::Handle,
    out: *mut abi::BorderInfo,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, _| {
        let value = ctx.world_border(dim);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn set_border_center(dim: abi::Handle, x: f64, z: f64) -> Status {
    context(|ctx, _| {
        let value = ctx.set_border_center(dim, x, z);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_border_size(dim: abi::Handle, size: f64, ticks: i32) -> Status {
    context(|ctx, _| {
        let value = ctx.set_border_size(dim, size, ticks);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_border_damage(
    dim: abi::Handle,
    damage: f64,
    buffer: f64,
) -> Status {
    context(|ctx, _| {
        let value = ctx.set_border_damage(dim, damage, buffer);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn set_border_warning(
    dim: abi::Handle,
    blocks: i32,
    seconds: i32,
) -> Status {
    context(|ctx, _| {
        let value = ctx.set_border_warning(dim, blocks, seconds);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn hide_from(viewer: abi::Handle, target: abi::DataTarget) -> Status {
    context(|ctx, owner| {
        let value = ctx.hide_from(owner, viewer, target);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn show_to(viewer: abi::Handle, target: abi::DataTarget) -> Status {
    context(|ctx, owner| {
        let value = ctx.show_to(owner, viewer, target);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn is_hidden_from(
    viewer: abi::Handle,
    target: abi::DataTarget,
    out: *mut u8,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.is_hidden_from(owner, viewer, target);
        unsafe { output(out, value.map(u8::from)) }
    })
}
pub(crate) unsafe extern "C" fn is_hidden_by_me(
    viewer: abi::Handle,
    target: abi::DataTarget,
    out: *mut u8,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.is_hidden_by_me(owner, viewer, target);
        unsafe { output(out, value.map(u8::from)) }
    })
}
pub(crate) unsafe extern "C" fn hidden_count(viewer: abi::Handle, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.hidden_count(owner, viewer);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn clear_hidden(viewer: abi::Handle, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    context(|ctx, owner| {
        let value = ctx.clear_hidden(owner, viewer);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn plugin_count(out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.plugin_count(f);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn plugin_id(index: u32, out: *mut abi::TextBuffer) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.plugin_id(f, index);
        unsafe { text(out, value.as_deref().map_err(|s| *s)) }
    })
}
pub(crate) unsafe extern "C" fn plugin_enabled(plugin: abi::Str, out: *mut u8) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if plugin.len > 64 {
        return early!(INVALID, "the plugin name is longer than 64 bytes");
    }
    let Some(plugin) = (unsafe { plugin.as_str() }) else {
        return early!(INVALID, "the plugin name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.plugin_enabled(f, plugin);
        unsafe { output(out, value.map(u8::from)) }
    })
}
pub(crate) unsafe extern "C" fn register_service(name: abi::Str, version: u32) -> Status {
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.register_service(f, name, version);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn unregister_service(name: abi::Str) -> Status {
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.unregister_service(f, name);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn service_provider(
    name: abi::Str,
    out: *mut abi::TextBuffer,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_provider(f, name);
        unsafe { text(out, value.as_deref().map_err(|s| *s)) }
    })
}
pub(crate) unsafe extern "C" fn service_version(name: abi::Str, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_version(f, name);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn service_request(
    name: abi::Str,
    version: u32,
    data: abi::Str,
    ttl: u32,
    out: *mut u64,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    if data.len > 4096 {
        return early!(INVALID, "the data is longer than 4096 bytes");
    }
    let Some(data) = (unsafe { data.as_str() }) else {
        return early!(INVALID, "the data is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f
            .hooks
            .frozen
            .platform
            .service_request(f, name, version, data, ttl);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn service_next(name: abi::Str, out: *mut u64) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_next(f, name);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn service_sender(request: u64, out: *mut abi::TextBuffer) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_sender(f, request);
        unsafe { text(out, value.as_deref().map_err(|s| *s)) }
    })
}
pub(crate) unsafe extern "C" fn service_payload(request: u64, out: *mut abi::TextBuffer) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_payload(f, request);
        unsafe { text(out, value.as_deref().map_err(|s| *s)) }
    })
}
pub(crate) unsafe extern "C" fn service_reply(request: u64, data: abi::Str) -> Status {
    if data.len > 4096 {
        return early!(INVALID, "the data is longer than 4096 bytes");
    }
    let Some(data) = (unsafe { data.as_str() }) else {
        return early!(INVALID, "the data is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_reply(f, request, data);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn service_response(
    request: u64,
    out: *mut abi::TextBuffer,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_response(f, request);
        unsafe { text(out, value.as_deref().map_err(|s| *s)) }
    })
}
pub(crate) unsafe extern "C" fn service_cancel(request: u64) -> Status {
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_cancel(f, request);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn service_pending(name: abi::Str, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.service_pending(f, name);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn open_currency(name: abi::Str, decimals: u8) -> Status {
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.open_currency(f, name, decimals);
        value.map_or_else(|s| s, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn currency_provider(
    name: abi::Str,
    out: *mut abi::TextBuffer,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.currency_provider(f, name);
        unsafe { text(out, value.as_deref().map_err(|s| *s)) }
    })
}
pub(crate) unsafe extern "C" fn currency_decimals(name: abi::Str, out: *mut u8) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.currency_decimals(f, name);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn account(
    name: abi::Str,
    player: abi::Uuid,
    out: *mut abi::AccountInfo,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.account(f, name, player);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn balance(
    name: abi::Str,
    player: abi::Uuid,
    out: *mut i64,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.balance(f, name, player);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn can_afford(
    name: abi::Str,
    player: abi::Uuid,
    amount: i64,
    out: *mut u8,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.can_afford(f, name, player, amount);
        unsafe { output(out, value.map(u8::from)) }
    })
}
pub(crate) unsafe extern "C" fn deposit(
    name: abi::Str,
    player: abi::Uuid,
    amount: i64,
    reference: u64,
    out: *mut u64,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f
            .hooks
            .frozen
            .platform
            .deposit(f, name, player, amount, reference);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn withdraw(
    name: abi::Str,
    player: abi::Uuid,
    amount: i64,
    reference: u64,
    out: *mut u64,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f
            .hooks
            .frozen
            .platform
            .withdraw(f, name, player, amount, reference);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn transfer(
    name: abi::Str,
    from: abi::Uuid,
    to: abi::Uuid,
    amount: i64,
    reference: u64,
    out: *mut u64,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f
            .hooks
            .frozen
            .platform
            .transfer(f, name, from, to, amount, reference);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn transaction_id(
    name: abi::Str,
    reference: u64,
    out: *mut u64,
) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.transaction_id(f, name, reference);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn currency_accounts(name: abi::Str, out: *mut u32) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.currency_accounts(f, name);
        unsafe { output(out, value) }
    })
}
pub(crate) unsafe extern "C" fn currency_supply(name: abi::Str, out: *mut i64) -> Status {
    if out.is_null() {
        return early!(INVALID, "the output pointer is null");
    }
    if name.len > 64 {
        return early!(INVALID, "the name is longer than 64 bytes");
    }
    let Some(name) = (unsafe { name.as_str() }) else {
        return early!(INVALID, "the name is not valid UTF-8");
    };
    super::platform::access(|f| {
        let value = f.hooks.frozen.platform.currency_supply(f, name);
        unsafe { output(out, value) }
    })
}
