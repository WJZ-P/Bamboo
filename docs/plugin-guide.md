# 编写、测试和分发第一个插件

从与服务端版本对应的 Bamboo 源码目录开始。本例在源码工作区里编译，模板通过本地路径依赖 SDK 和测试工具。打包脚本使用 Python 3.9 或更新版本。

## 复制模板

```bash
cp -R tools/plugin-template tools/my-greeter
python3 - <<'PY'
from pathlib import Path

root = Path("tools/my-greeter")
for name in ("Cargo.toml", "plugin.toml"):
    path = root / name
    text = path.read_text(encoding="utf-8")
    path.write_text(
        text.replace("bamboo-plugin-template", "my-greeter")
            .replace("hello_plugin", "my_greeter")
            .replace("Hello Plugin", "My Greeter"),
        encoding="utf-8",
    )
PY
```

`Cargo.toml` 里的包名是 `my-greeter`，用于选择要构建的包。`[lib].name` 和 `plugin.toml` 的 `id` 都是 `my_greeter`，决定库名、zip 名和命令前缀。`plugin.toml` 的 `abi` 沿用模板值，对应这份源码的 SDK。升级 SDK 时用模板测试核对清单版本。

## 写监听器和命令

打开 `tools/my-greeter/src/lib.rs`。`on_load` 用 `registrar.event` 登记聊天事件，用 `registrar.command` 登记命令。命令的权限级别是 0，普通玩家可以执行。

```rust
registrar.event(abi::PLAYER_CHAT, abi::NORMAL, false, 0)?;
registrar.command("hello", 0, 0)?;
```

这一监听器收到内容恰好为 `quiet` 的聊天时，会设置取消位，并给发送者回一条系统消息。可以从 `on_event` 里的这一分支开始改。

```rust
if matches!(event.data, EventData::Chat("quiet")) {
    event.set_cancelled(true);
    self.api.message(event.player, "Quiet message hidden.")?;
}
```

`on_command` 用命令参数组装问候语，并向执行者发送系统消息、标题和副标题。模板的测试会发送 `/my_greeter:hello Bamboo`。`export_plugin!` 提供动态装载入口，也让测试直接登记同一个描述符。

## 写测试

模板的 `hides_quiet_chat_and_greets_on_command` 测试使用 `World::builder` 登记插件，然后在进程内启动超平坦世界。假玩家加入后，测试发送聊天和命令，再用 `world.tick(1)` 推进一刻。`take_events` 读取监听器全部处理完毕后的取消位，`take_output` 读取系统消息、标题和副标题。改动监听器或命令时，在这个测试里更新输入和预期值，再运行它。

```bash
cargo test --offline -p my-greeter
```

需要读世界状态时，用 `block` 检查已加载的主世界方块，用 `inventory_slot` 检查玩家背包，格子编号与 SDK 一致。可以用 `move_player` 和 `click_block` 将请求排入下一刻。默认是单岛齐步驱动。使用 `World::builder().mode(Mode::MultiIsland)` 时，测试玩家相隔 400 格出生，可断言插件访问另一个岛上已加载的方块时返回 `NOT_OWNED`。

`bamboo-plugin-test` 是开发依赖，只在测试中链接。它复用了 AGPL 游戏实现，采用 AGPL-3.0-only。运行时使用的 `bamboo-plugin` SDK 采用 MIT OR Apache-2.0。

## 构建和打包

```bash
python3 tools/my-greeter/package.py --output-dir target/agent-tmp/guide-packages
unzip -t target/agent-tmp/guide-packages/my_greeter.zip
```

脚本默认构建本机目标的 release 动态库。用可重复的 `--target` 参数可以在一个 zip 中放入多个目标的库。目标须与服务端构建所用三元组一致，例如 macOS 的 `aarch64-apple-darwin`、Linux 的 `x86_64-unknown-linux-gnu`、Windows 的 `x86_64-pc-windows-msvc`。脚本使用本机已有的工具链和依赖。

zip 根目录为 `plugin.toml`，每份动态库放在 `lib/<目标三元组>/`。macOS 使用 `libmy_greeter.dylib`，Linux 使用 `libmy_greeter.so`，Windows 使用 `my_greeter.dll`。

## 安装到服务端

把 zip 复制到服务端目录的 `plugins/`，然后启动服务端。下面在本机创建一个仅监听环回地址的超平坦服务端验证装载，控制台列出插件后执行 `stop`。

```bash
mkdir -p target/agent-tmp/guide-server/plugins
cp target/agent-tmp/guide-packages/my_greeter.zip target/agent-tmp/guide-server/plugins/
printf 'online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n' > target/agent-tmp/guide-server/server.properties
printf 'plugins\nstop\n' | cargo run --locked --offline -p mc-bamboo --bin bamboo -- 127.0.0.1:38901 --server-dir target/agent-tmp/guide-server
rg -F 'plugin::my_greeter: greeter enabled' target/agent-tmp/guide-server/logs/latest.log
```

服务端启动时读取 zip 的根清单，要求 zip 文件名与 `id` 一致。清单大小上限为 1 MiB。服务端解出当前目标的库和随附的 `datapack/` 目录，目标缺失时会在日志中写出所需的三元组。库缓存位于服务端目录的 `.plugin-cache/`，以 zip 内容的 SHA-256 和目标三元组区分。重复启动时会核对缓存库的长度与 CRC，校验通过便直接复用。服务端停止后可清理缓存，下一次启动会重新生成。

zip 插件的配置和数据放在 `plugins/<id>/`，替换 zip 时继续使用同一目录。该目录可以只放配置和数据。如果 zip 和散装目录里的清单声明同一个 `id`，服务端会报重复并跳过两份插件。修改清单或替换动态库后重启服务端。

## 全局接口示例

`presentation` 用 `totalKillCount` 显示侧栏击杀数，根据在线人数更新 Tab 页眉，并给执行 `/countdown` 的玩家显示五秒 Boss 栏。构建 `presentation` 示例并把清单和动态库放入同名插件目录。[示例目录](../tools/mc-bamboo-plugin-example/examples/presentation)

`permissions` 从插件目录的 `config.toml` 读取玩家到节点的映射。在 `[players]` 下为每位玩家列出允许的节点。运行时所有在线玩家的命名权限查询由该提供者回答。[示例配置](../tools/mc-bamboo-plugin-example/examples/permissions/config.toml)

## 网络回调示例

编译 `cargo build --release -p mc-bamboo-plugin-example --example network`，按上面的目录结构安装库和 `examples/network/plugin.toml`。这个插件拒绝名单里的 `Denied`，把 MOTD 改成 `Network example`，在玩家已公告 `network:echo` 时原样返回收到的数据。它将 UUID 和待处理字节交给异步任务，求和后通过 `run_on_player` 回到该玩家所在岛发送结果。玩家已离线时，调度器丢弃该玩家任务。

随示例清单一起安装 `examples/network/datapack/` 后，`/datapack list enabled` 会显示 `plugin/network`，`/function network:hello` 会发出问候。散装插件把包放在 `plugins/<id>/datapack/`；模板打包脚本会把同名目录收入 zip。服务端为每次装载的 zip 单独解出数据包，替换版本后已删除的资源随旧版本一起消失。
