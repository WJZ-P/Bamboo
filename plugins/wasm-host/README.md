# wasm-host

把 WebAssembly 组件当作 Bamboo 插件来运行的原生插件，以及写这种组件的 SDK。这是一个独立的 Cargo 工作区：服务端和桌面端不依赖它，也不链接 WebAssembly 运行时。

| 目录 | 内容 |
| --- | --- |
| `wit/` | 契约。`generate.py` 从 C ABI 1.2 生成 `1.2.0/plugin.wit`、事件表和宿主的事件转换代码；`--check` 只核对 |
| `host/` | 原生插件 `wasm_host`（cdylib） |
| `sdk/` | guest 用的 Rust SDK `bamboo-wasm` |
| `examples/` | 五个示例的组件版、测试用 guest（`fixtures/`）和一个 C 示例（`c/`） |
| `tests/` | 端到端测试：经真实的装载路径把宿主库和 guest 装进测试世界 |
| `bench/` | 第 1 步的测量工程，不属于这个工作区 |

`./check.sh` 跑全部检查。约定和上限见 [`docs/plugin-api.md`](../../docs/plugin-api.md#wasm-组件插件)，入门见 [`docs/plugin-guide.md`](../../docs/plugin-guide.md#写一个-wasm-组件插件)。
