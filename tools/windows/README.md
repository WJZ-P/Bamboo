# Bamboo · Windows x86_64 免安装版

维护者可在 [Windows portable](https://github.com/WJZ-P/Bamboo/actions/workflows/windows.yml) 手动启动构建。下载成功记录的 `bamboo-windows-x86_64` 构件后，先解开 GitHub 提供的外层压缩包。
在装有内层 ZIP 和 `.sha256` 的目录中核对文件完整性：

```powershell
$File = 'bamboo-windows-x86_64.zip'
$Expected = ((Get-Content "$File.sha256" -Raw) -split '\s+')[0]
if ((Get-FileHash -Algorithm SHA256 $File).Hash -ne $Expected) { throw '文件校验失败，请重新下载' }
```

把 `bamboo-windows-x86_64.zip` 解压到自己有写入权限的位置，打开里面的 `bamboo-windows-x86_64` 文件夹。能看到 `bin`、`optional-plugins` 和这份说明就对了。

**三个程序任选一个**，每个都能独立开服。不要同时打开同一个世界。第一次用建议直接双击 `bin\bamboo-desktop.exe`。

## 1. 桌面控制台

先到「设置」确认世界名字和游戏端口，保存后回「总览」点「启动服务器」。等显示「运行中」，在同一台电脑上打开 Minecraft Java 版 26.3，进入「多人游戏」，连接 `127.0.0.1:25565`。如果改过端口，用你设置的数字。

- **服务器目录**默认在 `%APPDATA%\com.wjz.bamboo\server`，不在解压目录里。「设置 → 复制服务器目录」可取得实际路径。首次开服会生成 `server.properties` 和 `bamboo.toml`，世界默认放在 `world`。
- **插件目录**默认在程序旁边的 `bin\plugins`。点「插件 → 打开插件目录」查看，停服后可用「选择目录」换位置。更换路径不会搬动文件。
- **停服**点「停止服务器」，等存盘结束再关窗口。运行中直接关闭也会先询问；确认后即使窗口已经消失，应用仍会等存盘完成再退出。不要用任务管理器结束进程。

## 2. 只用 PowerShell

在有 `bin` 文件夹的目录打开 PowerShell。以下命令把数据放在用户目录下的 `Bamboo Server`，升级程序时不用挪世界：

```powershell
$ServerDir = Join-Path $HOME 'Bamboo Server'
& '.\bin\bamboo.exe' --server-dir $ServerDir
```

首次启动会自动创建目录和配置。在控制台输入 `stop` 并回车，等待存盘结束、返回 PowerShell 提示符。不要直接关闭终端。

命令行版和 Web 面板都用 `--server-dir` 指定服务器目录，省略时用**当前工作目录**。想接着玩桌面版的世界，先退出桌面版，再将 `$ServerDir` 设为「设置」里复制的路径，例如：

```powershell
$ServerDir = Join-Path $env:APPDATA 'com.wjz.bamboo\server'
```

## 3. 用浏览器管理

在同一目录打开 PowerShell。先从上一节选一个 `$ServerDir`：新服可以用 `$HOME\Bamboo Server`，续玩已有世界则用原来的服务器目录（里面放的是 `server.properties`，不是 `level.dat`）。下面的命令保留你的选择。

先用密码管理器生成并保存一串 **32–256 位、不含空格的随机可打印 ASCII 字符**作为面板令牌。在提示处粘贴，不要把令牌写进命令、网址或发给玩家。

```powershell
if ([string]::IsNullOrWhiteSpace($ServerDir)) { throw '请先按上一节选择服务器目录' }
Write-Host "即将管理：$ServerDir"
$previousToken = $env:BAMBOO_PANEL_TOKEN
try {
    $secret = Read-Host '面板令牌' -AsSecureString
    $env:BAMBOO_PANEL_TOKEN = [System.Net.NetworkCredential]::new('', $secret).Password
    & '.\bin\bamboo-panel.exe' --server-dir $ServerDir --port 8765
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

桌面版用「插件」页显示的目录。命令行版用 `$ServerDir\plugins`。Web 面板默认与命令行版相同，但会沿用服务器目录中 `desktop-plugins.json` 记录的自选路径，实际位置以面板为准。

免安装包里的插件 ZIP 只带 Windows 库。跨系统迁移时，先单独备份插件目录和数据，再换用目标系统发行包里的插件 ZIP 或 Windows/Linux 双平台合包里的内层 ZIP。不要把同一插件的两份 ZIP 一起放进目录。

命令行版可以在开服前检查插件。沿用上面设置的 `$ServerDir`：

```powershell
& '.\bin\bamboo.exe' --server-dir $ServerDir --check-plugins
```

它只检查服务器目录下的 `plugins`，不读取桌面自选路径，也不加载插件。出现 `skipped` 时先按提示处理。开服后在控制台输入 `plugins` 核对实际装载结果。

## 备份和更新

1. 停服并等待存盘结束。核对服务器目录和 `server.properties` 的 `level-name`。在桌面或网页「总览 → 备份」创建并校验世界备份。也可以在 PowerShell 中确认 `$ServerDir` 指向要备份的服务器目录后运行：

   ```powershell
   & '.\bin\bamboo.exe' --server-dir $ServerDir --backup
   $ZipName = Read-Host '输入上一步生成的备份文件名（含 .zip，不含路径）'
   & '.\bin\bamboo.exe' --server-dir $ServerDir --verify-backup $ZipName
   ```

2. 世界 ZIP 保存在服务器目录的 `backups` 下。**另行备份配置、名单、插件目录及其数据**，尤其是 `bamboo_lands\lands.json`。建议把备份再复制到另一块磁盘。
3. 把新版解压到新文件夹，保留旧目录。命令行和 Web 面板继续指定原来的 `$ServerDir`；桌面版核对服务器目录。原先用 `bin\plugins` 的，记得把整个插件目录复制到新版对应位置，或重新选定旧目录。确认世界和插件正常后再清理旧程序。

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
