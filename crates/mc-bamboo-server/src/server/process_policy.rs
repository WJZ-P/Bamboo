//! 后台启动的进程可能没有分配角色，此时系统会把刻线程的优先级也限制在普通档。
//! A process started without an application role can cap even the tick threads
//! at ordinary priority.

use libc::{c_int, kern_return_t, mach_msg_type_number_t, task_t};

// mach/task_policy.h 的 task_category_policy 只含一个整型角色。
// The task_category_policy record in mach/task_policy.h contains just the integer role.
const TASK_CATEGORY_POLICY: c_int = 1;
const TASK_UNSPECIFIED: c_int = 0;
const TASK_DEFAULT_APPLICATION: c_int = 7;
const CATEGORY_COUNT: mach_msg_type_number_t = 1;

unsafe extern "C" {
    static mach_task_self_: task_t;
    fn task_policy_get(
        task: task_t,
        flavor: c_int,
        policy: *mut c_int,
        count: *mut mach_msg_type_number_t,
        get_default: *mut c_int,
    ) -> kern_return_t;
    fn task_policy_set(
        task: task_t,
        flavor: c_int,
        policy: *mut c_int,
        count: mach_msg_type_number_t,
    ) -> kern_return_t;
}

fn role() -> Option<c_int> {
    let mut role = TASK_UNSPECIFIED;
    let mut count = CATEGORY_COUNT;
    let mut get_default = 0;
    // SAFETY: 只读本进程的角色，缓冲区和计数与这个策略的定义一致。
    // SAFETY: read only our own role with the buffer and count for this policy.
    let result = unsafe {
        task_policy_get(
            mach_task_self_,
            TASK_CATEGORY_POLICY,
            &mut role,
            &mut count,
            &mut get_default,
        )
    };
    (result == libc::KERN_SUCCESS && count == CATEGORY_COUNT && get_default == 0).then_some(role)
}

/// 仅为无角色的宿主设置默认应用策略，保留桌面端已有的前后台角色。
/// Give unclassified hosts the default application role, preserving the desktop's
/// existing foreground or background role.
pub(super) fn prepare() {
    if role() != Some(TASK_UNSPECIFIED) {
        return;
    }
    let mut role = TASK_DEFAULT_APPLICATION;
    // SAFETY: 只设置本进程的角色；内核同步读取这一个整型值。
    // SAFETY: set only our own role. The kernel reads this single integer synchronously.
    let result = unsafe {
        task_policy_set(
            mach_task_self_,
            TASK_CATEGORY_POLICY,
            &mut role,
            CATEGORY_COUNT,
        )
    };
    if result != libc::KERN_SUCCESS {
        tracing::warn!(result, "could not set the default application role");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Server, ServerConfig};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn both_server_entry_points_keep_an_assigned_application_role() {
        let expected = match role().unwrap() {
            TASK_UNSPECIFIED => TASK_DEFAULT_APPLICATION,
            assigned => assigned,
        };
        for desktop in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let server = Server::new(listener, ServerConfig::default()).unwrap();
            if desktop {
                server.run_until_stopped(async {}).await;
            } else {
                server.run(async {}).await;
            }
            assert_eq!(role(), Some(expected));
        }
    }
}
