# Bamboo 插件开发包 {{version}}

这是源码包，包含 Rust 原生 SDK、C ABI 头文件、WASM 宿主与 SDK、示例和进程内测试工具。
准备 Rust 1.96 或更新版本、对应平台的链接器和 Python 3（建议 3.11 或更新版本）。以下命令在解压后的
`bamboo-plugin-sdk-{{version}}` 根目录执行。开发包不包含外部 Cargo 依赖，首次使用需要联网预取。

## 原生插件

```sh
cargo fetch --locked
cargo test --locked --offline -p bamboo-plugin-template
python3 tools/plugin-template/package.py
```

模板在 `tools/plugin-template`，注册了聊天监听器和 `/hello` 命令。打包脚本默认以
`--locked --offline` 构建本机 release 动态库。只要预取过依赖，后两步就不需要联网。
如果 Cargo 提示缓存缺包，先联网重跑 `cargo fetch --locked`，不要删除随包提供的锁文件。

停服后把 `target/plugin-packages/hello_plugin.zip` 原样放入服务器插件目录，重新启动。
在游戏里输入 `/hello_plugin:hello Bamboo`，应收到 `Hello, Bamboo!`。**不要把整个 SDK 压缩包当插件安装。**
部署到另一平台时，需要按目标平台构建动态库。

### 创建自己的插件

用 Python 3.11+ 在解压目录根部运行：

```sh
python3 tools/new-plugin.py my_greeter --name "My Greeter" --author "Alex"
cargo test --offline -p my-greeter
python3 tools/my-greeter/package.py
```

要发给别人时，用 `tools/plugin-template/pack.py` 把几个平台的 zip 并成一个并检查，自动编译的模板在 `tools/plugin-template/ci/plugin.yml`。
想让插件有自己的仓库，加 `--dir ../my-greeter`，依赖会写成 Bamboo 仓库的地址，编译时要联网。[从头走一遍](https://wjz-p.github.io/Bamboo/docs/plugin-guide.html#在自己的仓库里开始)

打开 `tools/my-greeter/src/lib.rs` 修改命令和监听器。安装生成的
`target/plugin-packages/my_greeter.zip` 后，试试 `/my_greeter:hello Bamboo`。
脚手架只创建项目，不覆盖已有目录，也不修改根目录的 Cargo 文件。首次测试新项目时不要加
`--locked`，让 Cargo 把它记入本地锁文件。[ID 与目录规则](https://wjz-p.github.io/Bamboo/docs/plugin-guide.html#复制模板)

- Rust SDK 位于 `crates/bamboo-plugin`，C 头文件位于 `crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h`，[C 例子](https://wjz-p.github.io/Bamboo/docs/plugin-guide.html#用-c-写原生插件)在它旁边的 `examples/c`。
- `crates/bamboo-plugin-test` 借助随包附带的游戏源码运行进程内测试，[写法和例子](https://wjz-p.github.io/Bamboo/docs/plugin-guide.html#写测试)。普通插件无需链接游戏实现。

### 选敌示例

在开发包根目录运行 `cargo test --locked -p bamboo-plugin-test --test mob_hooks`。测试插件 `crates/bamboo-plugin-test/tests/mob_hooks/targets.rs` 用 `entity_target` 读取当前目标，用 `set_entity_target` 按目标 UUID 改换目标，用 `clear_entity_target` 清空。三者都要求持有僵尸所在岛。示例还会用 `entities_in` 按类型筛选区域中的非玩家实体，用 `raycast_entity` 检查遮挡和距离。此版 64 位宿主表需要 1,000 字节，请使用配套服务端。WASM 可通过 `TargetChange` 否决变更，上述五个主动调用只在原生 SDK 提供。

### 测试属性、装备和伤害编辑

在开发包根目录运行 `cargo test --locked -p bamboo-plugin-test --test combat`。打开 `crates/bamboo-plugin-test/tests/combat.rs`，可查看两份插件如何给同一目标叠加属性、设置装备和掉率、修改玩家伤害、读取刻末状态。测试分别运行单线程和双岛模式，并检查插件停用后加成是否清理。

### 测试导航、世界控制和跨插件交易

运行 `cargo test --locked -p bamboo-plugin-test --test navigation --test services --test economy`。在 `crates/bamboo-plugin-test/tests/navigation.rs` 里看生物如何绕墙和返航，在 `services.rs` 里看商店如何向银行发请求、查询结果并处理重试，在 `economy.rs` 里看它如何用 `Currency` 收款、当场问价和在后台发工资。前两个文件也演示了观察者隐藏与恢复、时间、天气和边界修改。详见[原生开发手册](https://wjz-p.github.io/Bamboo/docs/plugin-api-1.3.html)。

## WASM 组件

组件有 341 个宿主入口、216 个事件，原生接口里还没接过来的有 5 个入口和 1 个事件，另有 3 个给插件线程用的 `remote*` 不提供。服务端和宿主要一起更新；用已发布的 1.3 SDK 编的组件不用重编。文件名为 `shop.wasm` 时，清单 ID 为 `shop`，服务端身份为 `wasm.shop`。查阅[组件接口示例](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html?sdk=wasm)和[组件事件字段](https://wjz-p.github.io/Bamboo/plugins.html?sdk=wasm)。

在 `plugins/wasm-host` 目录执行 `cargo test --locked -p bamboo-wasm-host-tests --test parity`，验证导航、战斗、世界控制、服务、交易、权限、开发重启和网络回复。示例位于 `examples/fixtures/{parity,peer,gateway}.rs`，仅供测试。

```sh
rustup target add wasm32-wasip2
cd plugins/wasm-host
cargo build --locked --release -p bamboo-wasm-host
cargo build --locked --release --target wasm32-wasip2 -p bamboo-wasm-examples --example warp
```

安装一次原生宿主 `wasm_host`，再把 `target/wasm32-wasip2/release/examples/warp.wasm`
放进服务端所用插件目录下的 `wasm_host/plugins/`，重启加载。组件可以和原生插件共存。
Rust SDK 在 `sdk/`，接口定义在 `wit/{{wit}}/`，C 示例在 `examples/c/`。

[构建与安装指南](https://wjz-p.github.io/Bamboo/docs/plugin-guide.html) ·
[事件速查](https://wjz-p.github.io/Bamboo/plugins.html) ·
[项目源码与许可](https://github.com/WJZ-P/Bamboo)

本包保留各模块原有的许可声明。请查阅各模块的 Cargo.toml、LICENSE 和仓库许可说明。
