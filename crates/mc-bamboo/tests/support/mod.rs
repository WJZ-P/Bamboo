//! 集成测试共用的子进程守卫。 / The child-process guard shared by the integration tests.

use std::{
    ops::{Deref, DerefMut},
    process::Child,
};

/// 测试结束时（断言失败也一样）杀掉还在跑的子服务端进程，不留孤儿进程占着端口和目录。
/// Kill a still-running child server when the test ends, even on a failed assertion, so
/// no orphan keeps its port and directory.
pub struct ServerProcess(pub Child);

impl Deref for ServerProcess {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.0
    }
}

impl DerefMut for ServerProcess {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
