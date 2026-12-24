# Bamboo · Linux x86_64

包里有两个独立程序。只想在终端里开服，用 `bamboo`。想在浏览器里看日志、改设置、管理玩家，用 `bamboo-panel`；它自带网页和服务端，不用再运行 `bamboo`。同一份世界一次只开一个进程。

目标是 x86_64 GNU/Linux，运行时需要 glibc 2.35 或更新版本、OpenSSL 3 和系统根证书，无需 Java、Node.js、GTK 或图形桌面。用普通用户操作。

## 解压直接运行

将包解压到可写目录，保留 `bamboo.portable`。在解压目录运行 `./bin/bamboo`，或按下文设置令牌后运行 `./bin/bamboo-panel --port 8765`。两者默认使用解压目录里的配置、世界、插件、日志和备份。停服后可将整个目录复制到另一台同平台机器。显式传入 `--server-dir` 时以该参数为准。

## 安装到固定位置

不想每次进解压目录，可以把两个程序装到 `~/.local/bin`，下文的命令都按这种装法写。先把压缩包和同名 `.sha256` 文件放在一起：

```bash
sha256sum -c bamboo-linux-x86_64.tar.gz.sha256 &&
tar -xzf bamboo-linux-x86_64.tar.gz &&
bash bamboo-linux-x86_64/install.sh
```

传 `--prefix /absolute/path` 可以改装到指定目录的 `bin/` 下。安装不会自动启动服务、修改 PATH、写入世界或设置登录令牌。

## 用浏览器开服

先生成并保存一串 32 至 256 位不含空格的随机 ASCII 字符作为面板令牌。用 Bash 在服务器上运行下面的命令，在提示后粘贴令牌并回车。输入不会显示在终端里：

```bash
(
  read -rsp 'Panel token: ' BAMBOO_PANEL_TOKEN || exit 1
  printf '\n'
  export BAMBOO_PANEL_TOKEN
  exec "$HOME/.local/bin/bamboo-panel" --server-dir "$HOME/bamboo-server" --port 8765
)
```

**本机开服**：打开 [http://127.0.0.1:8765/](http://127.0.0.1:8765/)，输入令牌，改好设置再点「启动服务器」。下次也可以加 `--start`，直接启服。

**远程开服**：管理端口只监听服务器本机。在自己的电脑上另开终端，把 `user@server` 换成实际 SSH 账号和主机：

```bash
ssh -N -L 127.0.0.1:8765:127.0.0.1:8765 user@server
```

保持隧道运行，在自己电脑上打开同一个面板地址。令牌输一次就行，勾上「记住这台设备」保留 30 天。别把令牌发给玩家；游戏端口默认是 25565，跟管理端口是两回事。关网页不会停服，但运行面板的进程需要一直在。用 Ctrl+C 或 SIGTERM 让面板存盘退出。

**用自己的网址打开**：在这台服务器上放一个带 HTTPS 的反向代理，启动面板时加上 `--public-url https://panel.example.com`（换成自己的网址）。面板仍然只监听本机。代理怎么配、要注意什么，见[运行说明](https://wjz-p.github.io/Bamboo/docs/running.html#web-panel)。

## 只用终端开服

```bash
mkdir -p "$HOME/bamboo-server"
"$HOME/.local/bin/bamboo" --server-dir "$HOME/bamboo-server"
```

在控制台输入 `stop` 存盘并退出。Linux 版也会处理 Ctrl+C 和 SIGTERM，让服务管理器停服时能保存世界。CLI 和 Web 面板默认使用服务器目录下的 `plugins/`；面板也会读取该目录里已有的 `desktop-plugins.json` 自定义路径。

## 用容器运行

包里没有现成的镜像。把下面的内容存成解压目录里的 `Dockerfile`，就能自己做一个只含命令行服务端的：

```dockerfile
FROM debian:12-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libssl3 \
 && rm -rf /var/lib/apt/lists/*
COPY bin/bamboo /usr/local/bin/bamboo
COPY --chmod=755 <<'EOF' /usr/local/bin/start
#!/bin/sh
exec 3<&0
bamboo --server-dir /data <&3 3<&- &
server=$!
trap 'stopping=1; kill -TERM "$server"' TERM
trap : INT
wait "$server"; code=$?
while kill -0 "$server" 2>/dev/null; do wait "$server"; code=$?; done
if [ "$code" = 74 ] && [ -z "$stopping" ]; then
  echo "bamboo: 有东西没存进盘里，先不重启。看上面的 ERROR，处理好硬盘后运行 docker restart。"
  exec sleep infinity
fi
exit "$code"
EOF
ENTRYPOINT ["start"]
```

`start` 平时只是把服务端跑起来，把停服信号转给它。它要防的是一种情况：硬盘满了、没有写权限时，服务端会以退出码 74 停下，表示有东西没存进盘里。
`--restart unless-stopped` 不看退出码，会马上再开一遍，玩家接着玩、接着丢，日志也被刷走。有了它，容器会停在原地等你处理；崩溃仍然自动重启。
文件里的 `<<'EOF'` 写法需要 Docker 23 或更新的版本。

在解压目录里构建并开服。世界、配置和插件都在宿主机的 `~/bamboo-server`，删掉容器也还在：

```bash
docker build -t bamboo .
mkdir -p "$HOME/bamboo-server"
docker run -dit --init --name bamboo --restart unless-stopped --stop-timeout 600 \
  --user "$(id -u):$(id -g)" -p 25565:25565 -v "$HOME/bamboo-server:/data" bamboo
```

- **停服用 `docker stop bamboo`**，它会让服务端先存盘再退出。`--stop-timeout 600` 是最多等多少秒，Docker 缺省只等 10 秒，到点就强杀，世界大时没存完的会丢。用 Compose 时对应 `stop_grace_period: 10m`。不要用 `docker kill` 或 `docker rm -f`。
- `docker logs -f bamboo` 看日志。`docker attach bamboo` 进控制台输入命令，按 Ctrl+P 再按 Ctrl+Q 离开；按 Ctrl+C 会停服。在控制台输入 `stop` 也会存盘退出，但 `--restart unless-stopped` 会接着把它开回来。
- 玩家突然连不上、`docker ps` 里容器却还在运行，先看 `docker logs --tail 50 bamboo`。最后一行说「有东西没存进盘里」的话，处理好硬盘再 `docker restart bamboo`。
- 再次开服用 `docker start bamboo`。改了 `server.properties` 里的 `server-port`，`-p` 也要跟着改。
- 网页面板只监听 `127.0.0.1`，用 `-p` 映射不出来，加了 `--public-url` 也一样。要用面板，请直接在宿主机上运行 `bamboo-panel`。

## 可选插件

发行包的 `optional-plugins/` 中有五个独立 ZIP，安装脚本不会自动启用。停服后，把需要的 ZIP 原样放入插件目录，不要改名或者解压。例如只装领地插件：

```bash
mkdir -p "$HOME/bamboo-server/plugins"
cp bamboo-linux-x86_64/optional-plugins/bamboo_lands.zip "$HOME/bamboo-server/plugins/"
```

- `bamboo_lands.zip`：`/res pos1`、`/res pos2` 选角，`/res create 家园` 圈地，`/res trust 家园 Bob` 邀请朋友。可用 `/res interact 家园 deny` 禁止访客直接右键领地内的方块，默认允许。这不是完整的容器保护，边界见[领地说明](https://wjz-p.github.io/Bamboo/docs/bamboo-lands.html)。
- `bamboo_essentials.zip`：`/sethome 矿洞`、`/home 矿洞` 设置和返回命名家，`/back` 返回上次出发点，`/tpa Bob` 向朋友发出拜访申请。用 `/tpatoggle off` 暂停接收他人的申请，`/tpatoggle on` 恢复。
- `bamboo_welcome.zip`：进服欢迎语、新人提示和分页服规。第一次启动后可编辑 `bamboo_welcome/config.toml`。
- `bamboo_menus.zip`：`/menu` 打开菜单，编辑 `bamboo_menus/config.toml` 设置按钮。
- `wasm_host.zip`：要用 `.wasm` 组件插件时才装。再建一个文件夹 `wasm_host/plugins/`，把 `.wasm` 放进去。

拷贝后可以先运行 `"$HOME/.local/bin/bamboo" --server-dir "$HOME/bamboo-server" --check-plugins`。
这会检查清单、依赖和平台库是否存在，不解压或加载插件。出现跳过的包会返回非零状态，修好后再启动。

发行包里的插件 ZIP 只带 Linux 库。从 Windows 迁移时请另行复制插件数据文件夹，把原来的 Windows 插件 ZIP 换成 Linux 版本或双平台合包里的内层 ZIP。
若面板选了自定义目录，请在面板的「插件」页核对实际加载结果。原生插件与宿主在同一进程内运行；安装前需确认来源可信。

## 更新

先停服，核对服务器目录和 `server.properties` 的 `level-name`。等存盘结束后用总览的「备份」或下面的命令创建世界 ZIP：

```bash
"$HOME/.local/bin/bamboo" --server-dir "$HOME/bamboo-server" --backup
```

文件在服务器目录的 `backups/` 下，不自动清理。请另行备份配置、插件和插件数据，尤其是领地记录。
在面板点「校验」，或把下面的 `NAME` 替换成 ZIP 文件名（不带目录），逐个检查文件但不解压：

```bash
"$HOME/.local/bin/bamboo" --server-dir "$HOME/bamboo-server" --verify-backup NAME
```

建议保留异地副本，恢复时解到新的空目录试开，不直接覆盖原存档。

在网页停服或关掉标签页后，面板进程仍可能在运行。完成备份和校验后，在运行面板的终端按一次 Ctrl+C，或由服务管理器发送 SIGTERM，等面板进程退出。

验证并解压新包后，执行 `bash bamboo-linux-x86_64/install.sh --replace`。如首次安装用过 `--prefix`，升级也传相同路径。安装脚本只替换两个可执行文件，不更新插件。需要升级的插件请先备份再更换 ZIP。最后重新启动 CLI 或面板，核对版本和插件加载结果。

## 自行打包

在 Linux 源码仓库根目录，使用 Rust ≥ 1.96、Node.js 24、pnpm、Python ≥ 3.11、C 编译工具、pkg-config 和 OpenSSL 开发包：

```bash
(cd apps/desktop && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
cargo dist-server --locked
cargo build --locked --profile dist -p mc-bamboo-desktop --no-default-features --features panel --bin bamboo-panel
python3 tools/package-plugins.py
BAMBOO_PLUGIN_DIR=target/plugin-packages bash tools/linux/package.sh
```

默认从 `target/dist/` 打包到 `target/linux/`。可用 `BAMBOO_BIN_DIR` 和 `BAMBOO_OUT_DIR` 覆盖。GitHub Actions 的 **Linux binaries** 可以手动构建测试包；**Release candidate** 统一验收四个包，推送匹配版本的 `v*` 标签时才创建待审核的 Release 草稿。源代码出处见包内 `SOURCE`，许可见 `LICENSE` 和 `licenses/`。
