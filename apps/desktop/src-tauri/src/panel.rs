//! Headless control panel. Only the static UI is public. Keep game data outside the UI bundle.
mod controller;
mod log_bridge;
mod metrics;
mod plugins;
mod settings;

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use flate2::{Compression, write::GzEncoder};
use include_dir::{Dir, include_dir};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, OnceLock},
};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, broadcast, watch};

use controller::ServerController;
use log_bridge::LogHub;
use metrics::MetricsHub;
use settings::ServerSettings;

static UI: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../dist");

mod host {
    use super::*;
    pub use tokio::spawn;
    #[derive(Clone)]
    pub struct AppHandle {
        pub root: PathBuf,
        pub events: broadcast::Sender<Bytes>,
    }
    pub fn server_directory(app: &AppHandle) -> Result<PathBuf, String> {
        Ok(app.root.clone())
    }
    // 和命令行服一样，共用一个可执行文件的不同实例各用自己的插件目录。
    pub fn default_plugins_directory(server: &std::path::Path) -> Result<PathBuf, String> {
        Ok(server.join("plugins"))
    }
    pub fn old_settings_path(_: &AppHandle) -> Result<Option<PathBuf>, String> {
        Ok(None)
    }
    pub fn emit(
        app: &AppHandle,
        name: &str,
        value: impl serde::Serialize,
    ) -> Result<(), serde_json::Error> {
        if app.events.receiver_count() > 0 {
            let mut line = serde_json::to_vec(&(name, value))?;
            line.push(b'\n');
            let _ = app.events.send(line.into());
        }
        Ok(())
    }
}

struct Panel {
    host: host::AppHandle,
    server: ServerController,
    logs: Arc<LogHub>,
    metrics: Arc<MetricsHub>,
    token: String,
    // Keep state-changing calls ordered across tabs, including during a graceful shutdown.
    action: Mutex<()>,
    closing: watch::Sender<bool>,
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|s| s.to_str().ok()) else {
        return false;
    };
    let name = host.split(':').next().unwrap_or_default();
    if !matches!(name, "127.0.0.1" | "localhost") {
        return false;
    }
    if let Some(origin) = headers.get(header::ORIGIN)
        && origin.as_bytes() != format!("http://{host}").as_bytes()
    {
        return false;
    }
    headers
        .get(header::AUTHORIZATION)
        .and_then(|s| s.as_bytes().strip_prefix(b"Bearer "))
        .is_some_and(|s| bool::from(s.ct_eq(token.as_bytes())))
}

async fn guard_api(State(panel): State<Arc<Panel>>, req: Request, next: Next) -> Response {
    if !authorized(req.headers(), &panel.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

/// 脚本和页面压缩一次，留着给以后每次打开用。字体和图片本来就是压缩格式。
/// Text assets are compressed once; fonts and images are already compressed.
fn gzipped(name: &str) -> Option<Bytes> {
    static FILES: OnceLock<HashMap<&'static str, Bytes>> = OnceLock::new();
    FILES
        .get_or_init(|| {
            let text = |name: &str| {
                [".html", ".js", ".css"]
                    .iter()
                    .any(|end| name.ends_with(end))
            };
            let roots = UI.files().chain(UI.dirs().flat_map(Dir::files));
            roots
                .filter_map(|file| {
                    let name = file.path().to_str().filter(|name| text(name))?;
                    let mut out = GzEncoder::new(Vec::new(), Compression::best());
                    out.write_all(file.contents()).ok()?;
                    Some((name, out.finish().ok()?.into()))
                })
                .collect()
        })
        .get(name)
        .cloned()
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').any(|item| {
                let mut parts = item.split(';').map(str::trim);
                parts.next() == Some("gzip")
                    && !parts.any(|q| matches!(q, "q=0" | "q=0.0" | "q=0.00" | "q=0.000"))
            })
        })
}

async fn assets(req: Request) -> Response {
    let name = req.uri().path().trim_start_matches('/');
    let name = if name.is_empty() { "index.html" } else { name };
    let mime = match name {
        "index.html" => "text/html; charset=utf-8",
        p if p.starts_with("assets/") && p.ends_with(".js") => "text/javascript",
        p if p.starts_with("assets/") && p.ends_with(".woff2") => "font/woff2",
        p if p.starts_with("assets/") && p.ends_with(".png") => "image/png",
        p if p.starts_with("assets/") && p.ends_with(".css") => "text/css",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let Some(file) = UI.get_file(name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let policy = concat!(
        "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; ",
        "frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
    );
    let headers = [
        (header::CONTENT_TYPE, mime),
        // assets/ 里的文件名带内容哈希，内容变了名字就变。
        (
            header::CACHE_CONTROL,
            if name.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            },
        ),
        (header::VARY, "Accept-Encoding"),
        (header::CONTENT_SECURITY_POLICY, policy),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    match gzipped(name).filter(|_| accepts_gzip(req.headers())) {
        Some(body) => (headers, [(header::CONTENT_ENCODING, "gzip")], body).into_response(),
        None => (headers, file.contents()).into_response(),
    }
}

impl Panel {
    /// A lagging tab gets one bounded replacement snapshot on its own stream.
    /// Other tabs continue to see only the normal live frames.
    async fn catch_up(&self) -> Result<Bytes, serde_json::Error> {
        let mut frames = Vec::new();
        serde_json::to_writer(
            &mut frames,
            &("bamboo://state", self.server.snapshot().await),
        )?;
        frames.push(b'\n');
        serde_json::to_writer(&mut frames, &("bamboo://log", self.logs.recent()))?;
        frames.push(b'\n');
        serde_json::to_writer(&mut frames, &("bamboo://catchup", self.metrics.recent()))?;
        frames.push(b'\n');
        Ok(frames.into())
    }
}

async fn events(State(panel): State<Arc<Panel>>) -> Response {
    let closing = panel.closing.subscribe();
    let events = panel.host.events.subscribe();
    if *closing.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    // Pull from the broadcast ring only when the HTTP body is being read.
    // On overrun, skip the stale tail *before* reading the latest snapshot
    // so concurrent changes are still queued after it. No task per tab.
    let stream = futures_util::stream::unfold(
        (panel, events, closing),
        |(panel, mut events, closing)| async move {
            if *closing.borrow() {
                return None;
            }
            let event = events.recv().await;
            if *closing.borrow() {
                return None;
            }
            let data = match event {
                Ok(bytes) => Ok(bytes),
                Err(broadcast::error::RecvError::Closed) => return None,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    events = events.resubscribe();
                    panel.catch_up().await
                }
            };
            Some((data, (panel, events, closing)))
        },
    );
    (
        [(header::CONTENT_TYPE, "application/x-ndjson")],
        Body::from_stream(stream),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", tag = "method", content = "args")]
enum PanelRequest {
    GetSnapshot,
    RecentLogs,
    RecentMetrics,
    ListPlugins,
    ListBackups,
    CreateBackup {
        world: String,
    },
    VerifyBackup {
        name: String,
    },
    RestoreBackup {
        name: String,
        world: String,
    },
    Rosters {
        change: Option<mc_bamboo_server::RosterChange>,
    },
    DamagedSettings,
    ResetSettings,
    LoadSettings,
    CurrentSettings,
    DefaultSettings,
    StartServer {
        settings: Box<ServerSettings>,
    },
    StopServer,
    RestartServer {
        settings: Box<ServerSettings>,
    },
    SendCommand {
        command: String,
    },
    SaveSettings {
        settings: Box<ServerSettings>,
        expected: Box<ServerSettings>,
    },
    DevRestart,
}

async fn run(panel: Arc<Panel>, cmd: PanelRequest) -> Result<Value, String> {
    let host = &panel.host;
    let server = &panel.server;
    use PanelRequest::*;
    match cmd {
        GetSnapshot => return Ok(json!(server.snapshot().await)),
        RecentLogs => return Ok(json!(panel.logs.recent())),
        RecentMetrics => return Ok(json!(panel.metrics.recent())),
        ListPlugins => return Ok(json!(server.plugins(host).await?)),
        ListBackups => return Ok(json!(server.list_backups(host).await?)),
        VerifyBackup { name } => return Ok(json!(server.verify_backup(host, name).await?)),
        Rosters { change } => return Ok(json!(server.rosters(host, change).await?)),
        DamagedSettings => return Ok(json!(settings::damaged(host)?)),
        CurrentSettings => return Ok(json!(settings::current(host)?)),
        DefaultSettings => return Ok(json!(settings::defaults(host)?)),
        _ => {}
    }
    // Never queue another backup or start behind a long-running archive:
    // the requesting browser may be gone by the time the first job finishes.
    let _guard = if matches!(
        cmd,
        CreateBackup { .. } | RestoreBackup { .. } | StartServer { .. } | RestartServer { .. }
    ) {
        panel
            .action
            .try_lock()
            .map_err(|_| "面板正在处理其他操作，请稍后重试。")?
    } else {
        panel.action.lock().await
    };
    if *panel.closing.borrow() {
        return Err("面板正在退出".into());
    }
    match cmd {
        LoadSettings => return Ok(json!(settings::load(host)?)),
        CreateBackup { world } => return Ok(json!(server.create_backup(host, world).await?)),
        RestoreBackup { name, world } => {
            return Ok(json!(server.restore_backup(host, name, world).await?));
        }
        StartServer { settings } => return Ok(json!(server.start(host, &settings).await?)),
        RestartServer { settings } => {
            return Ok(json!(server.restart(host, &settings).await?));
        }
        ResetSettings => return Ok(json!(server.reset_settings(host).await?)),
        StopServer => return Ok(json!(server.stop(host).await)),
        SendCommand { command } => server.send_command(&command).await?,
        SaveSettings { settings, expected } => {
            return Ok(json!(settings::save(host, &settings, &expected)?));
        }
        DevRestart => server.dev_restart().await?,
        _ => unreachable!(),
    }
    Ok(Value::Null)
}

async fn rpc(State(panel): State<Arc<Panel>>, Json(cmd): Json<PanelRequest>) -> Response {
    // A tab closing in the middle of a stop must not interrupt world saving.
    match tokio::spawn(run(panel, cmd)).await {
        Ok(Ok(data)) => Json(data).into_response(),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, msg).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn shutdown(panel: Arc<Panel>) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! { _=term.recv()=>{}, _=tokio::signal::ctrl_c()=>{} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    panel.closing.send_replace(true);
    let _ = panel.host.events.send(Bytes::new());
    let _guard = panel.action.lock().await;
    panel.server.shutdown().await;
}

/// `main` 返回的错误用 `Debug` 打印，字符串会带引号和转义；这里照原文打。
/// `main` prints its error with `Debug`, which quotes strings; this one prints as written.
struct Plain(String);

impl std::fmt::Debug for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Plain {}

/// 面板自己的端口打不开。和游戏端口是两回事，要用 `--port` 改。
/// The panel's own port, changed with `--port` and unrelated to the game port.
fn panel_port_error(port: u16, error: &std::io::Error) -> Plain {
    Plain(if error.kind() == std::io::ErrorKind::AddrInUse {
        format!(
            "面板端口 {port} 已被占用，可能另一个 bamboo-panel 还开着。先关掉它，或者用 --port 换一个面板端口。\n\
             Panel port {port} is already in use, perhaps by another bamboo-panel. Stop it or pick another port with --port."
        )
    } else {
        format!(
            "面板打不开端口 {port}，可以用 --port 换一个。 / Cannot open panel port {port}: {error}"
        )
    })
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut root = mc_bamboo_server::portable::root()?.map_or_else(env::current_dir, Ok)?;
    let mut port = 8765u16;
    let mut start = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--server-dir" => root = PathBuf::from(args.next().ok_or("missing directory")?),
            "--port" => port = args.next().ok_or("missing port")?.parse()?,
            "--start" => start = true,
            "--version" | "-V" => {
                println!("Bamboo Panel {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" => {
                println!(
                    "bamboo-panel [--server-dir DIR] [--port 8765] [--start]\nSet BAMBOO_PANEL_TOKEN to at least 32 printable ASCII characters."
                );
                return Ok(());
            }
            _ => return Err(format!("unknown argument {arg}").into()),
        }
    }
    let token = env::var("BAMBOO_PANEL_TOKEN").unwrap_or_default();
    if !(32..=256).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Set BAMBOO_PANEL_TOKEN to 32–256 printable non-space ASCII characters".into());
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|error| panel_port_error(port, &error))?;
    fs::create_dir_all(&root)?;
    let root = root.canonicalize()?;
    let logs = Arc::new(LogHub::default());
    let guard = log_bridge::setup_logging(&root, &logs);
    let host = host::AppHandle {
        root,
        events: broadcast::channel(64).0,
    };
    let metrics = Arc::new(MetricsHub::default());
    log_bridge::spawn_forwarder(host.clone(), &logs);
    let server = ServerController::default();
    metrics::spawn_sampler(host.clone(), &metrics, server.server_reader());
    let panel = Arc::new(Panel {
        host,
        server,
        logs,
        metrics,
        token,
        action: Mutex::new(()),
        closing: watch::channel(false).0,
    });
    if start {
        // 网页还没开，提示里的「到设置页改」要先去掉 --start 才做得到。
        let started = match settings::load(&panel.host) {
            Ok(config) => panel.server.start(&panel.host, &config).await.map(|_| ()),
            Err(error) => Err(error),
        };
        started.map_err(|error| {
            Plain(format!(
                "{error}\n去掉 --start 可以只打开面板，在网页里改设置。 / Without --start the panel opens so you can fix the settings."
            ))
        })?;
    }
    let api = Router::new()
        .route("/api", post(rpc))
        .route("/events", post(events))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .route_layer(middleware::from_fn_with_state(panel.clone(), guard_api));
    let app = api.fallback(assets).with_state(panel.clone());
    println!("Bamboo panel http://{}/", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown(panel))
        .await?;
    guard.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn test_panel() -> Arc<Panel> {
        Arc::new(Panel {
            host: host::AppHandle {
                root: env::temp_dir(),
                events: broadcast::channel(2).0,
            },
            server: ServerController::default(),
            logs: Arc::new(LogHub::default()),
            metrics: Arc::new(MetricsHub::default()),
            token: String::new(),
            action: Mutex::new(()),
            closing: watch::channel(false).0,
        })
    }

    #[tokio::test]
    async fn slow_tab_catches_up_without_disconnecting_or_replaying_obsolete_state() {
        let panel = test_panel();
        let mut slow = events(State(panel.clone()))
            .await
            .into_body()
            .into_data_stream();
        let mut fast = events(State(panel.clone()))
            .await
            .into_body()
            .into_data_stream();
        for i in 0..8 {
            host::emit(&panel.host, "old", i).unwrap();
            let data = fast.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&data).unwrap(),
                json!(["old", i])
            );
        }
        let bytes = slow
            .next()
            .await
            .expect("a slow tab lost its stream")
            .unwrap();
        let frames = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(frames[0][0], "bamboo://state");
        assert_eq!(frames[0][1]["running"], false);
        assert_eq!(frames[1], json!(["bamboo://log", []]));
        assert_eq!(frames[2], json!(["bamboo://catchup", []]));
        host::emit(&panel.host, "new", 42).unwrap();
        for stream in [&mut slow, &mut fast] {
            let data = stream.next().await.unwrap().unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&data).unwrap(),
                json!(["new", 42])
            );
        }
        panel.closing.send_replace(true);
        let _ = panel.host.events.send(Bytes::new());
        assert!(slow.next().await.is_none());
        assert_eq!(
            events(State(panel)).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn panel_plugins_follow_the_server_directory() {
        let root = env::temp_dir().join(format!("panel-default-{}", std::process::id()));
        for name in ["one", "two"] {
            let server = root.join(name);
            assert_eq!(plugins::directory(&server).unwrap(), server.join("plugins"));
        }
    }

    #[tokio::test]
    async fn text_assets_are_compressed_only_for_clients_that_accept_it() {
        let get = |encoding: &str| {
            assets(
                axum::http::Request::get("/")
                    .header(header::ACCEPT_ENCODING, encoding)
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let page = UI.get_file("index.html").unwrap().contents();
        for encoding in ["", "br", "gzip;q=0"] {
            let plain = get(encoding).await;
            assert!(!plain.headers().contains_key(header::CONTENT_ENCODING));
            assert_eq!(
                axum::body::to_bytes(plain.into_body(), usize::MAX)
                    .await
                    .unwrap(),
                page
            );
        }
        let small = get("br, gzip").await;
        assert_eq!(small.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(small.headers()[header::CACHE_CONTROL], "no-cache");
        let body = axum::body::to_bytes(small.into_body(), usize::MAX)
            .await
            .unwrap();
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&body[..]), &mut text)
            .unwrap();
        assert_eq!(text, page);
    }

    #[test]
    fn panel_checks_host_origin_and_bearer() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "localhost:8765".parse().unwrap());
        assert!(!authorized(&h, "test"));
        h.insert(header::AUTHORIZATION, "Bearer test".parse().unwrap());
        assert!(authorized(&h, "test"));
        assert!(!authorized(&h, "other"));
        h.insert(header::ORIGIN, "http://other.test".parse().unwrap());
        assert!(!authorized(&h, "test"));
        h.remove(header::ORIGIN);
        h.insert(header::HOST, "other.test:8765".parse().unwrap());
        assert!(!authorized(&h, "test"));
    }
}
