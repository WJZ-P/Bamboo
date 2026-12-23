//! 无界面的命令行入口：`bamboo [--server-dir <目录>] [监听地址]`。
//!
//! 配置从服务器目录里的 `server.properties` 和 `bamboo.toml` 读；两个文件都缺时
//! 用默认值写出来。可选的位置参数 `host:port` 只覆盖这一次的监听地址，不写回文件。

use std::{
    error::Error,
    ffi::{OsStr, OsString},
    fmt, future, io,
    path::{Path, PathBuf},
    process::ExitCode,
};

use mc_bamboo_server::{
    GAME_VERSION, Server,
    config_files::{ConfigFiles, PROPERTIES_FILE, load_or_create, log_startup, read, world_dir},
    dev_restart::Stopped,
    logging::{self, LogSetup},
    timeline::{Event, Timeline, Who},
};
use tokio::net::TcpListener;
use tracing::{error, info, warn};
use tracing_subscriber::prelude::*;

mod check_plugins;

const DEFAULT_HOST: &str = "0.0.0.0";

/// 停下了，但有东西没存进盘里：和崩溃、启动失败的 1 分开，自动重启的脚本能只重启后者。
/// 数值取 BSD `sysexits.h` 的 `EX_IOERR`，systemd 的日志里显示成 `IOERR`。
///
/// Stopped, but something was not saved. Kept apart from the 1 of a crash or a failed start
/// so a supervisor can restart only those. The value is `EX_IOERR` from BSD `sysexits.h`,
/// which systemd prints as `IOERR`.
const EXIT_UNSAVED: u8 = 74;

#[tokio::main]
async fn main() -> Result<ExitCode, Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!(
            "Bamboo {} · Minecraft Java {GAME_VERSION}",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(ExitCode::SUCCESS);
    }
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "Bamboo {} · Minecraft Java {GAME_VERSION}\n\
             Usage: bamboo [--server-dir DIR] [HOST:PORT]\n\
             Offline backup: bamboo --backup [--server-dir DIR]\n\
             Check archive: bamboo --verify-backup NAME [--server-dir DIR] (filename inside backups/)\n\
             Restore a backup: bamboo --restore-backup NAME [--server-dir DIR] (server stopped; the current world is kept under a new name)\n\
             Check plugins: bamboo --check-plugins [--server-dir DIR] (read only; no loading)\n\
             DIR defaults to the portable bundle root or the current directory for installed programs. HOST:PORT overrides the configured address for this run.\n\
             Type stop to save and exit. For browser controls, run bamboo-panel instead.",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(ExitCode::SUCCESS);
    }
    let (directory, action) = parse_args(args)?;
    let address_override = match action {
        Action::Serve(address) => address,
        Action::CheckPlugins => {
            check_plugins::run(&directory)?;
            return Ok(ExitCode::SUCCESS);
        }
        Action::Backup => {
            let info = mc_bamboo_server::backup::create(&directory).map_err(plain)?;
            remember(
                &directory,
                &Event::Backup {
                    ok: true,
                    auto: false,
                    name: Some(info.name.clone()),
                    bytes: info.size,
                    error: None,
                },
            );
            println!(
                "World backup: {} ({} bytes)",
                directory.join("backups").join(info.name).display(),
                info.size
            );
            return Ok(ExitCode::SUCCESS);
        }
        Action::Verify(name) => {
            let check = mc_bamboo_server::backup::verify(&directory, &name).map_err(plain)?;
            println!(
                "Verified {name}: {} files, {} bytes uncompressed",
                check.files, check.uncompressed_bytes
            );
            return Ok(ExitCode::SUCCESS);
        }
        Action::Restore(name) => {
            let done = mc_bamboo_server::backup::restore(&directory, &name, None).map_err(plain)?;
            remember(
                &directory,
                &Event::Restored {
                    name: name.clone(),
                    kept_as: done.kept.clone(),
                    by: Who::Console,
                },
            );
            println!(
                "Restored {name} into {} ({} files, {} bytes)",
                directory.join(&done.world).display(),
                done.files,
                done.uncompressed_bytes
            );
            if let Some(kept) = done.kept {
                println!(
                    "The world that was there is kept in {}",
                    directory.join(kept).display()
                );
            }
            return Ok(ExitCode::SUCCESS);
        }
    };
    // 先只读看一眼日志级别，把订阅者装起来；随后 load_or_create 再读一次并写回，
    // 那一次的配置告警这时能被日志收下。
    // Peek at the log config read-only to install the subscriber; load_or_create
    // then re-reads and writes back, and its config warnings are captured.
    let peek = read(&directory).unwrap_or_default();
    // 守卫活到 main 返回：那时把还排着队的日志行刷到磁盘。
    // The guard lives until main returns, when queued log lines are flushed.
    let LogSetup {
        console_writer,
        file_writer,
        console_directive,
        file_directive,
        guard: _log_guard,
    } = logging::setup(&directory, &peek.bamboo).map_err(|error| Plain(error.to_string()))?;
    tracing_subscriber::registry()
        .with(logging::console_layer(console_writer, &console_directive))
        .with(logging::file_layer(file_writer, &file_directive))
        .init();

    // 启动失败的原因也要进日志文件，不只是打到 stderr。
    // A startup failure goes to the log file too, not only to stderr.
    let result = run(&directory, address_override).await;
    if let Err(error) = &result {
        error!(%error, "Bamboo stopped with an error");
    }
    result.map_err(|error| Plain(error.to_string()).into())
}

/// `main` 返回的错误由标准库按 `Debug` 打印，`io::Error` 会变成一串 `Custom { kind: … }`。
/// 包上这一层，终端最后一行就是说给人看的那句话。
///
/// The standard library prints the error `main` returns with `Debug`, which turns an `io::Error`
/// into `Custom { kind: … }`. This wrapper makes the last line on the terminal the readable text.
struct Plain(String);

impl fmt::Debug for Plain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for Plain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Plain {}

/// 记进大事记。返回时已经写进文件，进程可以马上退出。
/// Record it in the timeline. It is in the file on return, so the process may exit right away.
fn remember(directory: &Path, event: &Event) {
    let timeline = Timeline::open(directory);
    timeline.record(event);
    timeline.flush();
}

fn plain(error: io::Error) -> Plain {
    Plain(error.to_string())
}

async fn run(
    directory: &Path,
    address_override: Option<String>,
) -> Result<ExitCode, Box<dyn Error>> {
    let files: ConfigFiles = load_or_create(directory, true)?;
    log_startup(directory, &files);

    let from_command_line = address_override.is_some();
    let address = match address_override {
        Some(address) => {
            info!(
                %address,
                "listening address comes from the command line and overrides server-ip / server-port"
            );
            address
        }
        None => {
            let host = if files.official.server_ip.trim().is_empty() {
                DEFAULT_HOST
            } else {
                files.official.server_ip.trim()
            };
            format!("{host}:{}", files.official.server_port)
        }
    };
    let listener: TcpListener = mc_bamboo_server::dev_restart::inherited_or_bind(&address)
        .await
        .map_err(|error| bind_failure(&error, &address, from_command_line, directory))?;
    let mut config = files.to_server_config(directory);
    config.plugins_directory = Some(mc_bamboo_server::portable::plugins(directory)?);
    let local = listener.local_addr()?;
    let server = Server::new(listener, config).map_err(|e| e.to_string())?;
    info!(
        "Bamboo is listening on {} for Minecraft {GAME_VERSION}; world directory {}",
        local,
        world_dir(directory, &files).display()
    );

    match server.run(shutdown_signal()).await {
        Stopped::Unsaved => Ok(ExitCode::from(EXIT_UNSAVED)),
        // `run` 自己处理了重新执行，这里收到的只会是没成的。
        // `run` re-executes by itself, so a restart seen here never happened.
        Stopped::Failed | Stopped::DevRestart(_) => {
            Err("the server stopped because of a failure, see the errors above".into())
        }
        Stopped::Normal => {
            info!("Bamboo stopped");
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// 监听不了时说清楚是哪个端口、多半为什么、去哪里改。
///
/// Says which port could not be listened on, the likely reason and where to change it.
fn bind_failure(
    error: &io::Error,
    address: &str,
    from_command_line: bool,
    directory: &Path,
) -> String {
    let port = address.rsplit_once(':').map_or(address, |(_, port)| port);
    let file = directory.join(PROPERTIES_FILE);
    let file = std::path::absolute(&file).unwrap_or(file);
    let (port_setting, host_setting) = if from_command_line {
        let setting = "命令行最后的监听地址".to_owned();
        (setting.clone(), setting)
    } else {
        (
            format!(" {} 里的 server-port ", file.display()),
            format!(" {} 里的 server-ip ", file.display()),
        )
    };
    let advice = match error.kind() {
        io::ErrorKind::AddrInUse => format!(
            "端口 {port} 已经被占用，多半是另一个 Bamboo 或 Minecraft 服务端还开着。先把它关掉；\
             要两个一起开，就把{port_setting}改成别的端口"
        ),
        io::ErrorKind::PermissionDenied => format!(
            "系统不让用端口 {port}：1024 以下的端口一般要管理员权限，Windows 也会保留一些端口。\
             请把{port_setting}改成别的端口"
        ),
        io::ErrorKind::AddrNotAvailable => format!(
            "监听地址 {address} 不是这台电脑的地址。请修改{host_setting}，一般留空，\
             监听这台电脑的全部地址"
        ),
        _ => format!("监听不了 {address}。请检查{host_setting}和端口，地址一般留空"),
    };
    format!("{advice}。服务器没有启动（系统原文：{error}，监听地址 {address}）")
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Serve(Option<String>),
    Backup,
    Verify(String),
    Restore(String),
    CheckPlugins,
}

/// Offline actions never open the listener or silently accept an address.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<(PathBuf, Action), String> {
    let mut directory = mc_bamboo_server::portable::root()
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| PathBuf::from("."));
    let mut address = None;
    let mut action = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // 官方服务端的启动命令末尾都写着 nogui；这里本来就没有窗口，照收不误。
        // Every vanilla start command ends in `nogui`. There is no window here, so accept it.
        if arg == "nogui" || arg == "--nogui" {
            continue;
        }
        if arg == "--backup"
            || arg == "--verify-backup"
            || arg == "--restore-backup"
            || arg == "--check-plugins"
        {
            if action.is_some() {
                return Err("只能选择一项离线操作。".into());
            }
            action = Some(if arg == "--backup" {
                Action::Backup
            } else if arg == "--check-plugins" {
                Action::CheckPlugins
            } else {
                let name = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .ok_or_else(|| format!("{} 后面要有备份文件名", arg.display()))?;
                if arg == "--restore-backup" {
                    Action::Restore(name)
                } else {
                    Action::Verify(name)
                }
            });
            continue;
        }
        let value = if arg == "--server-dir" {
            args.next()
                .filter(|s| !s.as_encoded_bytes().starts_with(b"--"))
                .ok_or("--server-dir 后面要有目录路径")?
        } else if let Some(bytes) = arg.as_encoded_bytes().strip_prefix(b"--server-dir=") {
            // 从原参数剥去 ASCII 前缀，边界一定在完整字符之间。
            // Removing the ASCII prefix preserves the original OS-string encoding boundary.
            unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }.to_owned()
        } else {
            let arg = arg.into_string().map_err(|_| "监听地址必须是 UTF-8")?;
            if arg.starts_with('-') {
                return Err(format!("不认识的参数：{arg}"));
            }
            if address.replace(arg).is_some() {
                return Err("最多只能给一个监听地址".to_owned());
            }
            continue;
        };
        if value.is_empty() {
            return Err("--server-dir 后面要有目录路径".to_owned());
        }
        directory = PathBuf::from(value);
    }
    if action.is_some() && address.is_some() {
        return Err("离线操作不需要监听地址。".into());
    }
    Ok((directory, action.unwrap_or(Action::Serve(address))))
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = ctrl_c() => {}
                }
                return;
            }
            Err(error) => warn!(%error, "cannot listen for SIGTERM"),
        }
    }
    ctrl_c().await;
}

async fn ctrl_c() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!(%error, "cannot listen for Ctrl+C");
        future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_default_directory_is_the_current_one() {
        let (directory, action) = parse_args([]).unwrap();
        assert_eq!(directory, PathBuf::from("."));
        assert_eq!(action, Action::Serve(None));
    }

    /// 监听不了的每种原因都说清端口或地址、去哪里改；命令行给的地址不能叫人去改文件。
    ///
    /// Every reason for not listening names the port or address and where to change it; an
    /// address from the command line must not send anyone to the file.
    #[test]
    fn a_failure_to_listen_says_what_to_change() {
        let directory = Path::new("/srv/bamboo");
        let file = std::path::absolute(directory.join(PROPERTIES_FILE)).unwrap();
        let file = file.to_str().unwrap();
        for (kind, address, parts) in [
            (
                io::ErrorKind::AddrInUse,
                "0.0.0.0:26410",
                ["端口 26410 已经被占用", "server-port"],
            ),
            (
                io::ErrorKind::PermissionDenied,
                "0.0.0.0:80",
                ["不让用端口 80", "server-port"],
            ),
            (
                io::ErrorKind::AddrNotAvailable,
                "192.0.2.1:25565",
                ["192.0.2.1:25565 不是这台电脑的地址", "server-ip"],
            ),
            (
                io::ErrorKind::Other,
                "nowhere:25565",
                ["监听不了 nowhere:25565", "server-ip"],
            ),
        ] {
            let error = io::Error::new(kind, "original");
            let text = bind_failure(&error, address, false, directory);
            for part in parts.into_iter().chain([file, "original", "没有启动"]) {
                assert!(text.contains(part), "{part} / {text}");
            }
            let text = bind_failure(&error, address, true, directory);
            assert!(text.contains(parts[0]) && text.contains("命令行"), "{text}");
            assert!(!text.contains(file), "{text}");
        }
    }

    #[test]
    fn the_server_dir_can_be_given_in_both_forms() {
        let (directory, _) = parse_args(strings(&["--server-dir", "/tmp/bamboo"])).unwrap();
        assert_eq!(directory, PathBuf::from("/tmp/bamboo"));
        let (directory, _) = parse_args(strings(&["--server-dir=/tmp/bamboo"])).unwrap();
        assert_eq!(directory, PathBuf::from("/tmp/bamboo"));
    }

    #[cfg(unix)]
    #[test]
    fn server_directories_preserve_non_utf8_bytes_in_both_forms() {
        use std::os::unix::ffi::OsStringExt;
        let dir = OsString::from_vec(b"world-\xff".to_vec());
        let mut option = OsString::from("--server-dir=");
        option.push(&dir);
        for args in [
            vec![OsString::from("--server-dir"), dir.clone()],
            vec![option],
        ] {
            assert_eq!(parse_args(args).unwrap().0, PathBuf::from(&dir));
        }
    }

    #[test]
    fn a_position_argument_overrides_the_listening_address() {
        let (directory, action) = parse_args(strings(&["127.0.0.1:25566"])).unwrap();
        assert_eq!(directory, PathBuf::from("."));
        assert_eq!(action, Action::Serve(Some("127.0.0.1:25566".into())));
    }

    /// 官方的启动命令末尾都有 nogui，不能被当成监听地址。
    ///
    /// Vanilla start commands end in `nogui`, which must not be taken for an address.
    #[test]
    fn the_vanilla_nogui_argument_is_accepted() {
        for args in [strings(&["nogui"]), strings(&["--nogui"])] {
            assert_eq!(parse_args(args).unwrap().1, Action::Serve(None));
        }
        assert_eq!(
            parse_args(strings(&["127.0.0.1:25566", "nogui"]))
                .unwrap()
                .1,
            Action::Serve(Some("127.0.0.1:25566".into()))
        );
    }

    #[test]
    fn offline_backup_is_explicit_and_has_no_listener() {
        for args in [
            strings(&["--backup", "--server-dir", "my world"]),
            strings(&["--server-dir=my world", "--backup"]),
        ] {
            assert_eq!(
                parse_args(args).unwrap(),
                (PathBuf::from("my world"), Action::Backup)
            );
        }
        assert!(parse_args(strings(&["--backup", "127.0.0.1:25566"])).is_err());
        assert!(parse_args(strings(&["--backup", "--backup"])).is_err());
    }

    #[test]
    fn verify_backup_requires_an_explicit_filename_and_cannot_start_a_server() {
        let args = strings(&["--verify-backup", "file.zip", "--server-dir=dir"]);
        assert_eq!(
            parse_args(args).unwrap(),
            (PathBuf::from("dir"), Action::Verify("file.zip".into()))
        );
        for bad in [
            &["--verify-backup"][..],
            &["--verify-backup", ""],
            &["--backup", "--verify-backup", "a"],
            &["--verify-backup", "a", "--backup"],
            &["--verify-backup", "--server-dir", "a"],
            &["--verify-backup", "a", "127.0.0.1:0"],
            &["--server-dir", "--backup"],
            &["--server-dir", "--verify-backup", "a"],
        ] {
            assert!(parse_args(strings(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn plugin_preflight_cannot_be_combined_with_other_actions() {
        assert_eq!(
            parse_args(strings(&["--server-dir=world", "--check-plugins"])).unwrap(),
            (PathBuf::from("world"), Action::CheckPlugins)
        );
        for bad in [
            &["--check-plugins", "--backup"][..],
            &["--verify-backup", "test.zip", "--check-plugins"],
            &["--check-plugins", "--check-plugins"],
            &["localhost:0", "--check-plugins"],
            &["--server-dir", "--check-plugins"],
        ] {
            assert!(parse_args(strings(bad)).is_err());
        }
    }

    #[test]
    fn a_restore_names_one_archive_and_takes_no_address() {
        assert_eq!(
            parse_args(strings(&["--server-dir=s", "--restore-backup", "a.zip"])).unwrap(),
            (PathBuf::from("s"), Action::Restore("a.zip".into()))
        );
        for bad in [
            &["--restore-backup"][..],
            &["--restore-backup", "--server-dir"],
            &["--restore-backup", "a.zip", "--backup"],
            &["--restore-backup", "a.zip", "127.0.0.1:1"],
        ] {
            assert!(parse_args(strings(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn bad_arguments_are_rejected() {
        assert!(parse_args(strings(&["--server-dir"])).is_err());
        assert!(parse_args(strings(&["--server-dir="])).is_err());
        assert!(parse_args(strings(&["--other"])).is_err());
        assert!(parse_args(strings(&["a:1", "b:2"])).is_err());
    }
}
