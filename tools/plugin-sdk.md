# Bamboo 插件开发包 {{version}}

这是源码包，包含 Rust 原生 SDK、C ABI 头文件、WASM 宿主与 SDK、示例和进程内测试工具。
准备 Rust 1.96 或更新版本。从解压后的根目录执行命令，首次构建由 Cargo 获取依赖。

## 原生插件

```sh
cargo build --locked --release -p bamboo-plugin-template
cargo test --locked -p bamboo-plugin-template
cargo fetch --locked
python3 tools/plugin-template/package.py
```

示例位于 `tools/plugin-template`，注册了聊天监听器和 `/hello` 命令。
打包脚本使用 Python 3.9 或更新版本。
把生成的插件 ZIP 放入服务器的插件目录，重启后加载。可按平台分别打包。

- Rust SDK 位于 `crates/bamboo-plugin`，C 头文件位于 `crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h`。
- `crates/bamboo-plugin-test` 借助随包附带的游戏源码运行进程内测试。普通插件无需链接游戏实现。

## WASM 组件

```sh
rustup target add wasm32-wasip2
cd plugins/wasm-host
cargo build --locked --release -p bamboo-wasm-host
cargo build --locked --release --target wasm32-wasip2 -p bamboo-wasm-examples --example warp
```

安装一次原生宿主 `wasm_host`，再把 `target/wasm32-wasip2/release/examples/warp.wasm`
放进服务端所用插件目录下的 `wasm_host/plugins/`，重启加载。组件可以和原生插件共存。
Rust SDK 在 `sdk/`，接口定义在 `wit/{{version}}/`，C 示例在 `examples/c/`。

[构建与安装指南](https://wjz-p.github.io/Bamboo/docs/plugin-guide.html) ·
[事件速查](https://wjz-p.github.io/Bamboo/plugins.html) ·
[项目源码与许可](https://github.com/WJZ-P/Bamboo)

本包保留各模块原有的许可声明。请查阅各模块的 Cargo.toml、LICENSE 和仓库许可说明。
