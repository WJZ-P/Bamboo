//! GameTest 框架：官方 `net.minecraft.gametest.framework` 在专用服上能用的那部分。
//!
//! `test_instance` / `test_environment` 两张启动表（[`registry`]）、测试的运行状态机、
//! 测试方块和测试实例方块的行为，以及 `/test` 命令。
//!
//! The GameTest framework: the part of vanilla `net.minecraft.gametest.framework` usable on a
//! dedicated server. The `test_instance` / `test_environment` startup registries
//! ([`registry`]), the per-test state machine, the test block and test instance block behaviour,
//! and the `/test` command.

pub(crate) mod registry;
pub(crate) mod runner;
