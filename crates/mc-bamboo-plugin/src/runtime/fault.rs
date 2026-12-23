//! 记住回调里最后一次没做成的宿主调用和原因，回调自己返回错误时写进日志。成功的调用不碰这里。
//!
//! The last host call that failed within a callback and why, written to the log when the
//! callback itself returns an error. Calls that succeed never come here.
use super::{Active, Status, frame};
use std::{cell::Cell, fmt};

/// 一次失败的宿主调用。 / One failed host call.
pub(crate) struct Fault {
    /// 类型名里带着函数名，要写日志时才取。 / A type name containing the function, read when logged.
    call: &'static str,
    status: Status,
    reason: Option<Box<str>>,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} returned {}", function(self.call), self.status)?;
        if let Some(reason) = &self.reason {
            write!(f, ": {reason}")?;
        }
        Ok(())
    }
}

impl Fault {
    pub(crate) fn refused(&self) -> bool {
        self.status == Status::REFUSED
    }
    /// 装载期间的一次失败；这时没有回调上下文，能用的只有登记。
    /// A failure while loading, when only registration works because there is no callback yet.
    pub(crate) fn loading(call: &'static str, status: Status, reason: Option<Box<str>>) -> Self {
        let reason = reason.or_else(|| {
            (status == Status::NO_CONTEXT)
                .then(|| "on_load can only register; do this in on_enable or a callback".into())
        });
        Self {
            call,
            status,
            reason,
        }
    }
}

/// 写进日志的那句话。 / The words that go to the log.
pub(crate) fn cause(fault: Option<Fault>) -> String {
    fault.map_or_else(
        || "none, the plugin returned this error itself".to_owned(),
        |fault| fault.to_string(),
    )
}

/// 闭包和函数的类型名里最里面那个有名字的函数：`context<a::title::{{closure}}>` 里的 `title`。
/// The innermost named function in the type name of a closure or function: `title` in
/// `context<a::title::{{closure}}>`.
fn function(path: &'static str) -> &'static str {
    let path = path.split("::{{closure}}").next().unwrap_or(path);
    let path = path.strip_suffix("::here").unwrap_or(path);
    path.rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .unwrap_or(path)
}

thread_local! {
    static REASON: Cell<Option<Box<str>>> = const { Cell::new(None) };
}

/// 说明马上要交回的错误，见 [`fail!`](crate::fail)。 / Explain the error about to be returned.
#[doc(hidden)]
#[cold]
#[inline(never)]
pub fn explain(status: Status, reason: fmt::Arguments<'_>) -> Status {
    if frame(|f| f.is_some()) || crate::loading() {
        REASON.set(Some(reason.to_string().into_boxed_str()));
    }
    status
}

/// 得到一个错误码，同时记下原因；只在这个错误真的要交回插件时用。
///
/// A status together with its reason. Use it only when this very error goes back to the plugin.
#[macro_export]
macro_rules! fail {
    ($status:ident, $($reason:tt)+) => {
        $crate::explain($crate::abi::Status::$status, format_args!($($reason)+))
    };
}

/// 在借到上下文之前就退回的参数。 / An argument turned away before the context is borrowed.
macro_rules! early {
    ($status:ident, $($reason:tt)+) => {{
        fn here() {}
        $crate::runtime::fault::failed(
            std::any::type_name_of_val(&here),
            $crate::fail!($status, $($reason)+),
        )
    }};
}
pub(crate) use early;

/// 不经过 `context` 的宿主函数用它记下自己的名字。
/// Records the enclosing function for host calls that do not go through `context`.
macro_rules! traced {
    ($call:expr) => {{
        fn here() {}
        let status: crate::abi::Status = $call;
        if status == crate::abi::Status::OK {
            status
        } else {
            $crate::runtime::fault::failed(std::any::type_name_of_val(&here), status)
        }
    }};
}
pub(crate) use traced;

/// 一次宿主调用没做成。 / A host call failed.
#[cold]
#[inline(never)]
pub(crate) fn failed(call: &'static str, status: Status) -> Status {
    let reason = REASON.take();
    frame(|f| {
        let Some(f) = f else {
            crate::note_loading(call, status, reason);
            return;
        };
        let earlier = f.fault.take();
        // 缓冲不够大是问长度的正常办法，不该盖住前面真正的失败。1.3 以前的函数用 TOO_OLD 说这件事，
        // 真的太旧的都带着原因。
        // A short buffer is how callers ask for a length and must not hide a real failure. Functions
        // up to 1.3 say so with TOO_OLD; whatever is really too old comes with a reason.
        let short = status == Status::TOO_SMALL || status == Status::TOO_OLD && reason.is_none();
        f.fault.set(match earlier {
            Some(earlier) if short && earlier.status != status => Some(earlier),
            _ => Some(Fault {
                call,
                status,
                reason,
            }),
        });
    });
    status
}

/// 这个回调借不到世界的原因。 / Why this callback may not reach the world.
#[cold]
#[inline(never)]
pub(super) fn no_context(frame: &Active<'_>) -> Status {
    if frame.lease.is_some_and(super::Lease::revoked) {
        crate::fail!(NO_CONTEXT, "the server no longer waits for this callback")
    } else if frame.suggesting() {
        crate::fail!(
            NO_CONTEXT,
            "on_suggestion only sees its request; keep what it needs in the plugin beforehand"
        )
    } else if !frame.world {
        crate::fail!(
            NO_CONTEXT,
            "this callback runs outside the world; schedule a task to reach it"
        )
    } else {
        crate::fail!(
            NO_CONTEXT,
            "called from inside another host call of the same callback"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi;

    fn name<F: FnOnce() -> R, R>(_: F) -> &'static str {
        function(std::any::type_name::<F>())
    }
    fn outer<T, F: FnOnce() -> T>(work: F) -> &'static str {
        name(work)
    }

    #[test]
    fn the_innermost_named_function_is_reported() {
        fn title() -> &'static str {
            name(|| 1)
        }
        fn set_hidden() -> &'static str {
            outer(|| Some(vec![1]))
        }
        fn log() -> &'static str {
            fn here() {}
            function(std::any::type_name_of_val(&here))
        }
        fn nested() -> &'static str {
            let work = || {
                fn here() {}
                function(std::any::type_name_of_val(&here))
            };
            work()
        }
        assert_eq!(
            [title(), set_hidden(), log(), nested()],
            ["title", "set_hidden", "log", "nested"]
        );
    }

    /// 全部参数给零，能调用任何宿主函数。 / Calls any host function with every argument zero.
    trait Zeroed {
        fn call_zeroed(self) -> Status;
    }
    macro_rules! zeroed {
        ($($arg:ident)*) => {
            impl<$($arg),*> Zeroed for unsafe extern "C" fn($($arg),*) -> Status {
                fn call_zeroed(self) -> Status {
                    unsafe { self($(std::mem::zeroed::<$arg>()),*) }
                }
            }
        };
    }
    zeroed!();
    zeroed!(A);
    zeroed!(A B);
    zeroed!(A B C);
    zeroed!(A B C D);
    zeroed!(A B C D E);
    zeroed!(A B C D E F);
    zeroed!(A B C D E F G);
    zeroed!(A B C D E F G H);
    zeroed!(A B C D E F G H I);

    /// 每个宿主函数全零调用一次，交回名字、结果和记下的失败。
    /// Call every host function with zeroes; yields its name, result and recorded failure.
    fn call_every(mut each: impl FnMut(&'static str, Status, Option<Fault>)) {
        let host = &crate::HOST;
        let mut count = 0;
        macro_rules! every {
            ($($name:ident)*) => {$(
                let status = host.$name.unwrap().call_zeroed();
                let fault = frame(|f| match f {
                    Some(f) => f.fault.take(),
                    None => crate::CURRENT.with_borrow_mut(|f| f.as_mut()?.fault.take()),
                });
                each(stringify!($name), status, fault);
                count += 1;
            )*};
        }
        every!(
            log listen command player_info player_name message read_block write_block find_block block_name game_tick register_channel player_channel send_payload run_async run_global run_at run_on_player health set_health food set_food experience set_experience set_game_mode effect add_effect remove_effect kick title action_bar sound particles request_teleport run_on_entity entity_by_uuid entity_by_id entity_subject entity_velocity set_entity_velocity set_entity_position set_entity_type entity_health set_entity_health entity_name set_entity_name entity_tags set_entity_tag spawn_entity remove_entity ride_entity island_random island_value set_island_value item_from_slot item_to_slot item_new item_info item_count item_encode item_decode item_component set_item_component persistent_get persistent_set persistent_remove persistent_has persistent_keys read_block_entity write_block_entity container_slot set_container_slot biome heightmap command_tree run_exclusive acquire_chunk_ticket release_chunk_ticket world_stats inventory_slot set_inventory_slot chat_replace chat_decorate scoreboard_read scoreboard_write tab_header_footer tab_display_name boss_bar_read boss_bar_write chat_decorate_inline permission_node permission_provider has_permission permission_tree event_blocks set_event_blocks event_amount set_event_amount event_items set_event_items context_kind owns_chunk players_in registry_id registry_key in_tag parse_state format_state snapshot_blocks item_matches commit_slots schedule cancel_task show_dialog entity_ai set_entity_ai open_chest chest_user finish_chest entity_target set_entity_target clear_entity_target entities_in raycast_entity attribute set_attribute_base reset_attribute_base attribute_modifier set_attribute_modifier remove_attribute_modifier clear_attribute_modifiers equipment_drop_chance set_equipment_drop_chance reset_equipment_drop_chance mob_flags set_mob_flag air_supply set_air_supply freeze_ticks set_freeze_ticks fire_ticks set_fire_ticks damage_cooldown set_damage_cooldown absorption set_absorption fall_distance set_fall_distance is_grounded hurt_ticks last_damage eye_location entity_bounds player_exhaustion set_player_exhaustion event_damage set_event_damage damage_source can_navigate_to navigate_to navigation navigation_node stop_navigation pause_navigation resume_navigation set_navigation_speed set_home home clear_home return_home look_at mob_jump add_goal goal set_goal_enabled set_goal_priority remove_goal goal_count clear_goals world_clock set_world_time add_world_time set_clock_rate set_clock_paused world_weather set_weather world_border set_border_center set_border_size set_border_damage set_border_warning hide_from show_to is_hidden_from is_hidden_by_me hidden_count clear_hidden plugin_count plugin_id plugin_enabled register_service unregister_service service_provider service_version service_request service_next service_sender service_payload service_reply service_response service_cancel service_pending open_currency currency_provider currency_decimals account balance can_afford deposit withdraw transfer transaction_id currency_accounts currency_supply
            player_view player_text online_players find_player player_by_uuid known_name set_held_slot set_flight respawn effects capture_player restore_player player_spawn set_player_spawn set_hidden set_sees_hidden set_name_tag set_tab_order open_player close_player title_json clear_title action_bar_json kick_json set_sidebar show_experience show_blocks particles_at sound_at send_resource_pack remove_resource_pack spawn_entity_data entity_data merge_entity_data set_entity_rotation damage push raycast_block is_free teleport mount vehicle_of passengers_of leashed_by give_item take_items count_items drop_item set_cooldown cooldown give_experience damage_item roll_loot event_weapon event_item_copy set_event_item_copies event_grid set_event_result set_event_sign_lines set_event_vector set_death_outcome chat_recipients chat_content set_event_text deny_login_json open_window window_item set_window_slots window_text close_window open_merchant dimension_key find_dimension dimensions dimension_info game_rule set_game_rule world_spawn set_world_spawn block_info turn_state block_entities_in fill_blocks write_area write_blocks capture_structure decode_structure encode_structure structure_info free_structure place_structure set_biome when_loaded acquire_chunk_ticket_at chunk_tickets watch_region unwatch_region listen_in watch_blocks create_map paint_map send_map island_time_left server_metrics read_chunk regenerate_chunk reply sender_info run_command permission_node_at refresh_commands override_command share_currency currency_top sync_currency provide_call call_service remote remote_schedule remote_log run_together retire_reason last_error on_islands_merged world_directory
        );
        assert_eq!(
            count * size_of::<usize>() + 8,
            size_of_val(host),
            "a function is missing here"
        );
    }

    fn check() {
        call_every(|name, status, fault| {
            assert_eq!(
                status != Status::OK,
                fault.is_some(),
                "{name} returned {status}"
            );
            if let Some(fault) = fault {
                assert_eq!((function(fault.call), fault.status), (name, status));
                // 参数不对的都说得出哪里不对。 / Whatever is wrong with an argument is told.
                if status == Status::INVALID {
                    assert!(fault.reason.is_some(), "{name} does not say why");
                }
            }
        });
    }
    unsafe extern "C" fn load(_: *const abi::HostTable, _: *const abi::LoadInfo) -> Status {
        check();
        Status::OK
    }
    extern "C" fn enable() -> Status {
        check();
        Status::OK
    }
    extern "C" fn disable() -> Status {
        Status::OK
    }
    unsafe extern "C" fn outside(_: *mut abi::EventHeader, _: u64) -> Status {
        check();
        Status::OK
    }

    #[test]
    fn asking_for_a_length_never_hides_what_really_failed() {
        let mut nothing = ();
        super::super::probe::inside(super::super::TASK, &mut nothing, || {
            let recorded = || {
                frame(|f| {
                    let fault = f.unwrap().fault.take();
                    let text = fault.as_ref().map(ToString::to_string);
                    f.unwrap().fault.set(fault);
                    text.unwrap()
                })
            };
            failed("a::first", crate::fail!(INVALID, "a bad number"));
            // 1.3 以前的函数和 1.4 的函数各有各的说法。 / Older and 1.4 functions say it differently.
            for short in [Status::TOO_OLD, Status::TOO_SMALL] {
                failed("a::length", short);
                assert_eq!(recorded(), "first returned INVALID: a bad number");
            }
            failed("a::newer", crate::fail!(TOO_OLD, "version 9"));
            assert_eq!(recorded(), "newer returned TOO_OLD: version 9");
        });
    }

    #[test]
    fn every_failing_host_call_is_recorded_under_its_own_name() {
        let mut loader = crate::Loader::default();
        let descriptor = abi::PluginDescriptor {
            size: size_of::<abi::PluginDescriptor>() as u32,
            abi_major: abi::ABI_MAJOR,
            abi_minor: abi::ABI_MINOR,
            on_load: Some(load),
            on_enable: Some(enable),
            on_disable: Some(disable),
        };
        unsafe { loader.register("zeroes", std::path::Path::new("."), &descriptor) }.unwrap();
        let hooks = loader.freeze().unwrap();
        // 能进世界的回调里调一遍，再在后台线程那种借不到世界的回调里调一遍。
        // Once from a callback with a world and once from one without, as on background threads.
        hooks.enable();
        assert!(!hooks.plugins()[0].disabled());
        let status = hooks.callback(0, super::super::ASYNC, &mut (), None, || unsafe {
            outside(std::ptr::null_mut(), 0)
        });
        assert_eq!(status, Status::OK);
    }
}
