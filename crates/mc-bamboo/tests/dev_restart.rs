//! 插件开发重启端到端：模板插件的计数器变体，改代码重新构建、开发重启后新代码生效、计数器
//! 延续，在线玩家转服连回或被踢附提示。命令行版走真实的 `bamboo` 进程（重新执行自身、继承
//! 监听套接字），桌面版的进程内重起走 `run_until_stopped` + `into_server`。
//!
//! End-to-end plugin dev restart: a counter variant of the template plugin is rebuilt with
//! changed code; after the dev restart the new code runs, the counter carries on, and the
//! online player is transferred back or kicked with a hint. The CLI path runs the real
//! `bamboo` process (re-exec with the inherited listener); the desktop's in-process path
//! uses `run_until_stopped` + `into_server`.
#[path = "../../mc-bamboo-server/tests/common/mod.rs"]
mod common;
mod support;

use std::{
    fs,
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

use common::{Client, handshake, hello, packet_id};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::{codec::Reader, text::Component};
use mc_bamboo_server::{PluginState, Server, ServerConfig, dev_restart::Stopped};
use support::ServerProcess;
use tokio::net::{TcpListener, TcpStream};

const TRANSFER_INTENT: i32 = 3;
const WAIT: Duration = Duration::from_secs(120);

/// 计数器插件：启用和每次有人进服都加一，把「代码版本 事件 计数」追加进插件目录的
/// `trace.txt`；开发重启时把计数带过去。v2 的启用故意慢两秒，看登录是不是等它。
/// The counter plugin: +1 on enable and on every join, appending "version event count"
/// to `trace.txt` in its directory; the count is carried through a dev restart. v2 enables
/// two seconds slowly, to see that logins wait for it.
const SOURCE: &str = r#"
use std::{io::Write, path::PathBuf, sync::atomic::{AtomicU64, Ordering}};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi, export_plugin};

const VERSION: &str = "@VERSION@";

struct Counter {
    count: AtomicU64,
    trace: PathBuf,
}

impl Counter {
    fn bump(&self, what: &str) {
        let count = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&self.trace) {
            let _ = writeln!(file, "{VERSION} {what} {count}");
        }
    }
}

impl Plugin for Counter {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        registrar.monitor(abi::PLAYER_JOIN, false, 0)?;
        registrar.channel("counter:sync")?;
        Ok(Self {
            count: AtomicU64::new(0),
            trace: registrar.plugin_dir().join("trace.txt"),
        })
    }
    fn on_enable(&self) -> Status {
        if VERSION == "v2" {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        self.bump("enable");
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        if matches!(event.data, EventData::Join) {
            self.bump("join");
        }
        Ok(())
    }
    fn save_dev_state(&self) -> Vec<u8> {
        self.count.load(Ordering::Relaxed).to_le_bytes().to_vec()
    }
    fn restore_dev_state(&mut self, state: &[u8]) {
        if let Ok(bytes) = state.try_into() {
            self.count = AtomicU64::new(u64::from_le_bytes(bytes));
        }
    }
}

export_plugin!(Counter);
"#;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn library_name(id: &str) -> String {
    format!(
        "{}{id}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// 按模板的清单和依赖建一个独立的变体 crate，编出 `VERSION` 不同的两份库。
/// Build two libraries of a standalone variant crate (template manifest and dependency)
/// differing only in `VERSION`.
fn libraries() -> &'static [PathBuf; 2] {
    static LIBS: OnceLock<[PathBuf; 2]> = OnceLock::new();
    LIBS.get_or_init(|| {
        // 固定在 target/ 下：重复运行只重编变体本身，不攒文件。
        // Fixed under target/: reruns rebuild only the variant and leave nothing behind.
        let root = workspace().join("target").join("dev-restart-e2e");
        let target = root.join("build");
        let crate_dir = root.join("counter");
        fs::create_dir_all(crate_dir.join("src")).unwrap();
        let sdk = workspace()
            .join("crates/bamboo-plugin")
            .canonicalize()
            .unwrap();
        fs::write(
            crate_dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"counter\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                 [lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n\
                 bamboo-plugin = {{ path = {:?} }}\n\n[workspace]\n",
                sdk.display().to_string()
            ),
        )
        .unwrap();
        fs::copy(workspace().join("Cargo.lock"), crate_dir.join("Cargo.lock")).unwrap();
        let built = ["v1", "v2"].map(|version| {
            fs::write(
                crate_dir.join("src/lib.rs"),
                SOURCE.replace("@VERSION@", version),
            )
            .unwrap();
            let output = Command::new(env!("CARGO"))
                .current_dir(&crate_dir)
                .env("CARGO_TARGET_DIR", &target)
                .args(["build", "--offline"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let copy = root.join(format!("{version}-{}", library_name("counter")));
            fs::copy(target.join("debug").join(library_name("counter")), &copy).unwrap();
            copy
        });
        let _ = fs::remove_dir_all(&crate_dir);
        built
    })
}

/// 像开发者那样装库：先写临时文件再改名，不原地覆盖还映射着的旧库。随插件的数据包里
/// `counter:hello` 说出版本。
/// Install like a developer: write a temporary file and rename it, never overwriting a
/// library that is still mapped. The bundled pack's `counter:hello` says the version.
fn install(server_dir: &Path, library: &Path, version: &str) {
    let dir = server_dir.join("plugins/counter");
    let platform = dir.join("lib").join(mc_bamboo_plugin::TARGET);
    fs::create_dir_all(&platform).unwrap();
    fs::write(
        dir.join("plugin.toml"),
        "id = \"counter\"\nname = \"Counter\"\nversion = \"0.1.0\"\nabi = 1\n",
    )
    .unwrap();
    let partial = platform.join("incoming");
    fs::copy(library, &partial).unwrap();
    fs::rename(&partial, platform.join(library_name("counter"))).unwrap();
    let pack = dir.join("datapack");
    fs::create_dir_all(pack.join("data/counter/function")).unwrap();
    fs::write(
        pack.join("pack.mcmeta"),
        r#"{"pack":{"description":"Counter","min_format":121,"max_format":121}}"#,
    )
    .unwrap();
    fs::write(
        pack.join("data/counter/function/hello.mcfunction"),
        format!("say pack {version}\n"),
    )
    .unwrap();
}

/// 等第一帧到：转服回来的登录要等新服务端开好世界、启用完插件，比单帧的读超时长。
/// Wait for the first frame: a transferred login waits for the new server to open the
/// world and enable its plugins, longer than the per-frame read deadline.
async fn first_frame(client: &Client) {
    tokio::time::timeout(WAIT, client.stream.readable())
        .await
        .expect("the new server answered the login")
        .unwrap();
}

fn trace(server_dir: &Path) -> Vec<String> {
    fs::read_to_string(server_dir.join("plugins/counter/trace.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 连上并发出握手和登录开始。服务端还没接手时连接在监听队列里等着。
/// Connect and send the handshake and hello; until the server accepts, the connection
/// waits in the backlog.
async fn connect(address: SocketAddr, name: &str, intent: i32) -> Client {
    let mut client = Client::new(TcpStream::connect(address).await.unwrap());
    client.send(&handshake(intent)).await;
    client.send(&hello(name)).await;
    client
}

async fn finish_join(mut client: Client) -> Client {
    client.configure_after_hello(&[]).await;
    client.finish_configuration().await;
    client.read_until(clientbound::LOGIN).await;
    client
}

/// 读到转服包或断开包为止（心跳照答），返回它的负载。
/// Read until the transfer or disconnect packet (answering keep-alives); return its payload.
async fn leave_packet(client: &mut Client) -> Vec<u8> {
    loop {
        let payload = client.read_frame().await;
        match packet_id(&payload) {
            clientbound::TRANSFER | clientbound::DISCONNECT => return payload,
            clientbound::KEEP_ALIVE => client.answer_keep_alive(&payload).await,
            _ => {}
        }
    }
}

fn transfer_target(payload: &[u8]) -> SocketAddr {
    let mut reader = Reader::new(payload);
    assert_eq!(reader.varint().unwrap(), clientbound::TRANSFER);
    let host = reader.string(255).unwrap().to_owned();
    let port = u16::try_from(reader.varint().unwrap()).unwrap();
    format!("{host}:{port}").parse().unwrap()
}

struct Bamboo {
    child: ServerProcess,
    stdout: PathBuf,
}

impl Bamboo {
    fn start(dir: &Path) -> Self {
        let stdout = dir.join("stdout.txt");
        let child = Command::new(env!("CARGO_BIN_EXE_bamboo"))
            .args(["127.0.0.1:0", "--server-dir"])
            .arg(dir)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(dir.join("stderr.txt")).unwrap())
            .spawn()
            .unwrap();
        Self {
            child: ServerProcess(child),
            stdout,
        }
    }

    fn console(&mut self, line: &str) {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin.write_all(format!("{line}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    fn output(&self) -> String {
        fs::read_to_string(&self.stdout).unwrap_or_default()
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// 第 `nth` 次（从 1 起）「listening on」里的地址。 / The address of the nth listening line.
    fn address(&self, nth: usize) -> Option<SocketAddr> {
        let output = self.output();
        let line = output
            .lines()
            .filter(|line| line.contains("Bamboo is listening on "))
            .nth(nth - 1)?;
        let rest = &line[line.find("listening on ")? + "listening on ".len()..];
        rest.split_whitespace().next()?.parse().ok()
    }

    fn stop(mut self) {
        self.console("stop");
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "{}", self.output());
                return;
            }
            if Instant::now() >= deadline {
                self.child.kill().unwrap();
                self.child.wait().unwrap();
                panic!("server shutdown timed out:\n{}", self.output());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_dev_restart_reexecutes_with_new_code_and_transfers_players_back() {
    let [v1, v2] = libraries();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    install(dir, v1, "v1");
    fs::write(
        dir.join("server.properties"),
        "online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\naccepts-transfers=true\n",
    )
    .unwrap();
    let mut server = Bamboo::start(dir);
    wait_for("the plugin", || !trace(dir).is_empty()).await;
    let address = server.address(1).unwrap();
    let pid = server.child.id();

    let mut player = finish_join(connect(address, "Dev", common::LOGIN_INTENT).await).await;
    wait_for("the join", || trace(dir).len() == 2).await;
    assert_eq!(trace(dir), ["v1 enable 1", "v1 join 2"]);
    server.console("function counter:hello");
    wait_for("the v1 pack", || server.output().contains("pack v1")).await;

    // 改代码重新构建：装上 v2，再从控制台开发重启。
    // Changed code rebuilt: install v2, then dev restart from the console.
    install(dir, v2, "v2");
    server.console("plugins dev-restart");
    let payload = leave_packet(&mut player).await;
    assert_eq!(transfer_target(&payload), address, "back to this server");
    player.assert_closed_after_reading().await;

    // 客户端照转服包马上连回：连接在监听队列里等到新的映像接手。
    // The client follows the transfer at once: the connection waits in the backlog until
    // the new image takes over.
    // 登录要等新映像的插件全部启用完：登录的第一帧到时，v2 慢吞吞的启用已经记下了。
    // Logins wait until the new image enabled every plugin: when the first login frame
    // arrives, v2's slow enable has already been recorded.
    let back = connect(address, "Dev", TRANSFER_INTENT).await;
    first_frame(&back).await;
    assert_eq!(
        trace(dir),
        ["v1 enable 1", "v1 join 2", "v2 enable 3"],
        "the login was held until the new plugins were enabled"
    );
    let _back = finish_join(back).await;
    wait_for("the rejoin", || trace(dir).len() == 4).await;
    assert_eq!(
        trace(dir),
        ["v1 enable 1", "v1 join 2", "v2 enable 3", "v2 join 4"],
        "new code runs and the counter carries on"
    );
    // 随插件的数据包也换成了新版。 / The bundled pack is the new version too.
    server.console("function counter:hello");
    wait_for("the v2 pack", || server.output().contains("pack v2")).await;
    assert!(
        server.running(),
        "the process re-executed instead of exiting"
    );
    assert_eq!(server.child.id(), pid);
    assert_eq!(server.address(2), Some(address), "{}", server.output());
    assert!(
        server
            .output()
            .contains("plugin dev restart: reusing the listening socket")
    );
    assert!(
        !dir.join("plugins/.dev-state").exists(),
        "state was handed back"
    );
    assert!(
        !dir.join(".plugin-cache/dev-restart").exists(),
        "a re-executed process loads the installed library itself"
    );
    server.stop();
    assert!(dir.join("world/level.dat").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn in_process_dev_restart_loads_fresh_copies_and_kicks_without_transfers() {
    let [v1, v2] = libraries();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_owned();
    install(&dir, v1, "v1");
    let config = || ServerConfig {
        list_directory: dir.clone(),
        spawn_radius: Some(0),
        ..ServerConfig::default()
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = Server::new(listener, config()).unwrap();
    let handle = server.handle();
    let plugins = handle.plugins();
    assert_eq!(plugins.len(), 1);
    // 计数插件用工作区里的 SDK 编，报的是当前 ABI 版本。
    // The counter plugin builds against the workspace SDK and reports the current ABI.
    let abi = format!(
        "{}.{}",
        mc_bamboo_plugin::abi::ABI_MAJOR,
        mc_bamboo_plugin::abi::ABI_MINOR
    );
    assert_eq!(
        (
            plugins[0].id.as_str(),
            &plugins[0].state,
            plugins[0].abi.as_str()
        ),
        ("counter", &PluginState::Enabled, abi.as_str())
    );
    assert_eq!(plugins[0].channels, ["counter:sync"]);
    assert_eq!(plugins[0].datapack.as_deref(), Some("plugin/counter"));
    let running = tokio::spawn(server.run_until_stopped(std::future::pending()));

    wait_for("the plugin", || !trace(&dir).is_empty()).await;
    let mut player = finish_join(connect(address, "Dev", common::LOGIN_INTENT).await).await;
    wait_for("the join", || trace(&dir).len() == 2).await;
    assert!(handle.plugins()[0].callback_calls >= 2);

    install(&dir, v2, "v2");
    assert!(handle.request_dev_restart());
    let payload = leave_packet(&mut player).await;
    let hint = Component::text(
        "The server is restarting to reload its plugins. Reconnect in a moment. \
         (With accepts-transfers=true in server.properties you would reconnect automatically.)",
    );
    let mut expected = vec![clientbound::DISCONNECT as u8];
    hint.write(&mut expected);
    assert_eq!(payload, expected);

    let Stopped::DevRestart(restart) = running.await.unwrap() else {
        panic!("expected a dev restart");
    };
    // 同一路径上的新库：只有拷到新路径再装才会生效。
    // The new library sits at the same path: it takes effect only through a fresh copy.
    let server = restart.into_server(config()).unwrap();
    let handle = server.handle();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(server.run_until_stopped(async {
        let _ = stopped.await;
    }));
    let back = connect(address, "Dev", common::LOGIN_INTENT).await;
    first_frame(&back).await;
    assert_eq!(
        trace(&dir),
        ["v1 enable 1", "v1 join 2", "v2 enable 3"],
        "the login was held until the new plugins were enabled"
    );
    let _back = finish_join(back).await;
    wait_for("the rejoin", || trace(&dir).len() == 4).await;
    assert_eq!(
        trace(&dir),
        ["v1 enable 1", "v1 join 2", "v2 enable 3", "v2 join 4"]
    );
    assert!(!dir.join("plugins/.dev-state").exists());
    // macOS 按 inode 认库，改名装上的新库同一路径也会重新映射；glibc 按路径名认，只有拷到新
    // 路径才会装新代码。两边都要求走副本。
    // macOS identifies images by inode, so a renamed library maps anew even at the same path;
    // glibc matches by name and only a fresh path loads the new code. Both use the copy.
    let copies = fs::read_dir(dir.join(".plugin-cache/dev-restart"))
        .unwrap()
        .count();
    assert_eq!(copies, 1, "the new generation loads a fresh copy");
    assert!(handle.dev_restart_available());
    stop.send(()).unwrap();
    assert!(matches!(running.await.unwrap(), Stopped::Normal));
}
