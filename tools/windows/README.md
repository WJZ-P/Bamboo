# Bamboo · Windows x86_64 便携版

从 [GitHub Releases](https://github.com/WJZ-P/Bamboo/releases) 下载 `bamboo-windows-x86_64.zip`，完整解压到可写目录，例如 `D:\Games\Bamboo`。**双击根目录的 `Bamboo.exe`**，在「设置」确认端口和世界名，再到「总览」启动服务器。同机 Minecraft Java 26.3 默认连接 `127.0.0.1:25565`。

如果已使用旧版，先按下文迁移旧世界，再开服。桌面、命令行和 Web 面板共用一份数据，请一次只选一个入口。

## 文件夹布局

```text
Bamboo.exe                 桌面控制台
bamboo.portable            便携标记，移动或升级时一起保留
bin\bamboo.exe             命令行服务端
bin\bamboo-panel.exe       Web 管理面板
optional-plugins\          可选插件安装包
server.properties          首次启动后生成的游戏配置
bamboo.toml                Bamboo 配置
world\                     默认世界，含玩家数据
plugins\                   默认插件及插件数据
backups\                   世界备份
logs\                      运行日志
.bamboo-webview\           桌面界面偏好和 WebView2 本地数据
```

便携版以解压目录为服务器根目录。桌面端启动日志和内嵌 WebView2 的数据也随目录移动。Windows 自身、浏览器和第三方插件可能另有系统缓存。想避免把服务器数据放在系统盘，请解压到其他盘。不要直接在压缩包里运行，也不要把程序放到只读目录。

## 换盘和换电脑

1. 停服，等存盘结束，退出桌面控制台、面板和命令行程序。
2. 将整个目录连同隐藏的文件一起压缩或复制，解压到新位置。不要只复制 `Bamboo.exe`。转移给自己时注意保护配置和玩家数据，不要把整服压缩包公开分享。
3. 双击新位置的 `Bamboo.exe`。在设置页左下角的「打开服务器目录」确认路径，再启动服务器，核对地图、玩家和插件。确认无误前保留旧目录。

**从旧版迁移**：旧桌面版的服务器目录通常为 `%APPDATA%\com.wjz.bamboo\server`，旧命令行或面板以原来的服务器目录为准。停服、备份后，将旧服务器目录里的世界、配置、名单、备份等内容复制到新解压目录，与 `Bamboo.exe` 同级。将旧版 `bin\plugins` 或原自选插件目录里的全部内容复制到新 `plugins`。不要复制旧的 `desktop-plugins.json` 绝对路径配置。新程序不会自动移动或删除旧数据。

## 命令行与预检查

在含有 `Bamboo.exe` 的目录打开 PowerShell。按需分别执行以下命令。

```powershell
& '.\bin\bamboo.exe' --check-plugins
& '.\bin\bamboo.exe'
```

在控制台输入 `stop` 存盘退出。便携包的命令行和 Web 面板即使从其他工作目录启动，也会查找解压目录的 `bamboo.portable`。显式指定 `--server-dir` 时使用指定位置，外部目录不会跟着压缩包迁移。

## 用浏览器管理

先用密码管理器生成并保存一串 **32–256 位、不含空格的随机可打印 ASCII 字符**作为面板令牌。在提示处粘贴，不要把令牌写进命令、网址或发给玩家。

```powershell
$previousToken = $env:BAMBOO_PANEL_TOKEN
try {
    $secret = Read-Host '面板令牌' -AsSecureString
    $env:BAMBOO_PANEL_TOKEN = [System.Net.NetworkCredential]::new('', $secret).Password
    & '.\bin\bamboo-panel.exe' --port 8765
} finally {
    $env:BAMBOO_PANEL_TOKEN = $previousToken
}
```

在本机浏览器打开 [管理面板](http://127.0.0.1:8765/)，输入同一令牌，再点「启动服务器」。下次可在命令末尾加 `--start` 自动开服。

**8765 是管理端口，只监听本机；25565 是默认游戏端口。** 退出网页不会停服。保持 PowerShell 运行，结束时按一次 Ctrl+C，等面板存盘退出。

## 安装可选插件

停服后，从 `optional-plugins` 挑选需要的 ZIP，**原样复制，不要解压或改名**。解压免安装版不会自动启用插件。

| 文件 | 可以试试 |
| --- | --- |
| `bamboo_lands.zip` | 用 `/res pos1`、`/res pos2` 选角，`/res create 家园` 圈地 |
| `bamboo_essentials.zip` | `/sethome` 设置家，`/home` 回家，`/tpa 玩家名` 申请拜访 |
| `bamboo_welcome.zip` | 进服欢迎语，`/welcome first` 回看新人说明，`/rules` 查看服规 |
| `bamboo_menus.zip` | `/menu` 打开菜单，编辑 `bamboo_menus/config.toml` 设置按钮 |
| `wasm_host.zip` | 要用 `.wasm` 组件插件时才装；再建一个文件夹 `wasm_host\plugins\`，把 `.wasm` 放进去 |

便携包的三个入口默认都从 `plugins\` 加载。可在桌面端停服后改选解压目录下的其他子目录，选择会按相对路径保存在 `desktop-plugins.json` 中。更换目录不会搬动已有文件。跨系统迁移时更换目标平台的插件库，并保留插件配置和数据。

## 备份和更新

停服后，在「总览 → 备份」创建和校验世界备份，或者使用以下命令。

```powershell
& '.\bin\bamboo.exe' --backup
$ZipName = Read-Host '输入备份文件名（含 .zip，不含路径）'
& '.\bin\bamboo.exe' --verify-backup $ZipName
```

世界备份不含服务器配置、名单和插件数据。请另存完整目录备份，再更新发行包里的程序和说明，勿覆盖自己的世界和配置。

## 从源码生成相同布局的 ZIP

在 Windows x86_64 上使用 Rust MSVC 工具链、Node.js 24、pnpm 和 Python 3.11+，从 Git 工作区根目录依次执行。每步成功后再继续。

```powershell
pnpm --dir apps/desktop install --frozen-lockfile --ignore-scripts
pnpm --dir apps/desktop run build
cargo build --release --locked -p mc-bamboo -p mc-bamboo-desktop --features mc-bamboo-desktop/panel,tauri/custom-protocol --bin bamboo --bin bamboo-desktop --bin bamboo-panel
python tools/package-plugins.py --target x86_64-pc-windows-msvc
python -B tools/windows/test_package.py
python -B tools/windows/package.py
```

生成的 ZIP 和校验文件都在 `target/windows/`。打包脚本只取指定的三个程序、四个可选插件 ZIP、说明、许可证和版本记录，不会把正在用的世界或配置放进压缩包。
