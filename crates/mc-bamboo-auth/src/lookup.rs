//! 登录、公钥和管理命令共用同一份服务发现文档。
//! Login, signing keys and administrative lookups share one discovery document.

use std::{net::IpAddr, sync::Arc, time::Duration};

use serde_json::Value;
use tokio::sync::{OnceCell, watch};
use uuid::Uuid;

use crate::{AuthError, Profile, ServicesKeyError, Timeouts, http};

const DISCOVERY: &str = "https://discovery.minecraftservices.com/minecraft/client";

#[derive(Default)]
struct Endpoints {
    keys: Option<String>,
    verify: Option<String>,
    by_name: Option<String>,
}

/// 在线服务地址。首次查询等待一次发现请求，后台刷新时仍能读上次的结果。
/// Online service endpoints. Only the first fetch blocks readers during discovery.
pub struct ProfileLookup {
    discovery: String,
    session_override: Option<String>,
    endpoints: OnceCell<watch::Sender<Option<Arc<Endpoints>>>>,
    timeouts: Timeouts,
}

impl ProfileLookup {
    /// 非默认会话服务沿用同一来源，避免把私服用户名发到其他服务。
    /// Use the configured origin for private session services.
    pub fn new(session_server_url: &str, timeouts: Timeouts) -> Self {
        let session_override = (session_server_url != crate::SESSION_SERVER_URL)
            .then(|| session_server_url.to_owned());
        let discovery = if session_override.is_some() {
            let authority = session_server_url
                .split('/')
                .take(3)
                .collect::<Vec<_>>()
                .join("/");
            format!("{authority}/minecraft/client")
        } else {
            DISCOVERY.to_owned()
        };
        Self {
            discovery,
            session_override,
            endpoints: OnceCell::new(),
            timeouts,
        }
    }

    async fn discover(&self) -> Option<Arc<Endpoints>> {
        let response = self.json(&self.discovery).await?;
        if response.get("environment").and_then(Value::as_str) == Some("offline") {
            return Some(Arc::default());
        }
        let services = response.get("discovery")?.as_object()?;
        let endpoint = |service: &str, name: &str| {
            let uri = services
                .get(service)?
                .get("endpoints")?
                .get(name)?
                .get("uri")?
                .as_str()?;
            self.allowed_endpoint(uri).then(|| uri.to_owned())
        };
        Some(Arc::new(Endpoints {
            keys: endpoint("authentication", "getPublicKeys"),
            verify: endpoint("session", "verify"),
            by_name: endpoint("profiles", "getByName").filter(|uri| uri.contains("{name}")),
        }))
    }

    async fn cache(&self) -> &watch::Sender<Option<Arc<Endpoints>>> {
        self.endpoints
            .get_or_init(|| async { watch::channel(self.discover().await).0 })
            .await
    }

    async fn current(&self) -> Option<Arc<Endpoints>> {
        if self.session_override.is_some() {
            let cache = self
                .endpoints
                .get_or_try_init(|| async {
                    let endpoints = self.discover().await.ok_or(())?;
                    endpoints.by_name.as_ref().ok_or(())?;
                    Ok::<_, ()>(watch::channel(Some(endpoints)).0)
                })
                .await
                .ok()?;
            return cache.borrow().clone();
        }
        self.cache().await.borrow().clone()
    }

    /// 在连接任务中运行，和公钥各自计时。自定义会话服务只在查名字时发现地址。
    /// Run independently of the key schedule. Private servers discover names on demand.
    pub async fn refresh_discovery(&self) {
        if self.session_override.is_some() {
            std::future::pending::<()>().await;
        }
        let cache = self.cache().await;
        let mut failures = 0;
        loop {
            let delay = if cache.borrow().is_some() {
                crate::services_keys::PROFILE_KEY_REFRESH
            } else {
                let minutes = 1 << failures;
                failures = (failures + 1).min(6);
                Duration::from_secs(minutes * 60)
            };
            tokio::time::sleep(delay).await;
            if let Some(next) = self.discover().await {
                cache.send_replace(Some(next));
            }
        }
    }

    /// 取本次发现文档指定的玩家证书公钥。
    /// Fetch player certificate keys from the advertised endpoint.
    pub async fn profile_keys(&self) -> Result<Vec<Vec<u8>>, ServicesKeyError> {
        if let Some(session) = &self.session_override {
            return crate::fetch_profile_keys(&crate::public_keys_url(session), self.timeouts)
                .await;
        }
        let endpoints = self.current().await;
        let url = endpoints
            .as_ref()
            .and_then(|e| e.keys.as_deref())
            .ok_or_else(|| ServicesKeyError::Http("getPublicKeys unavailable".into()))?;
        crate::fetch_profile_keys(url, self.timeouts).await
    }

    /// 通过会话服务验证登录，发现失败时按服务不可用处理。
    /// Verify a session, reporting unavailable when discovery fails.
    pub async fn verify(
        &self,
        name: &str,
        digest: &str,
        ip: Option<IpAddr>,
    ) -> Result<Profile, AuthError> {
        if let Some(url) = &self.session_override {
            return crate::has_joined(url, name, digest, ip, self.timeouts).await;
        }
        let endpoints = self.current().await;
        let url = endpoints
            .as_ref()
            .and_then(|e| e.verify.as_deref())
            .ok_or_else(|| AuthError::Unavailable("session verification unavailable".into()))?;
        crate::has_joined(url, name, digest, ip, self.timeouts).await
    }

    /// 查询一个名字，未知玩家、网络失败和不完整的回复都返回空。
    /// Look up a name, returning nothing on a miss, transport error or incomplete reply.
    pub async fn find(&self, name: &str) -> Option<(Uuid, String)> {
        if !valid_name(name) {
            return None;
        }
        let endpoints = self.current().await?;
        let endpoint = endpoints.by_name.as_ref()?;
        let path = crate::session::encode_query(&name.to_ascii_lowercase());
        let response = self.json(&endpoint.replace("{name}", &path)).await?;
        let uuid = Uuid::parse_str(response.get("id")?.as_str()?).ok()?;
        let canonical = response.get("name")?.as_str()?;
        canonical
            .eq_ignore_ascii_case(name)
            .then(|| (uuid, canonical.to_owned()))
    }

    fn allowed_endpoint(&self, url: &str) -> bool {
        if url.bytes().any(|b| b.is_ascii_control() || b == b' ') {
            return false;
        }
        if self.discovery == DISCOVERY {
            url.starts_with("https://")
        } else {
            url.split('/').take(3).eq(self.discovery.split('/').take(3))
        }
    }

    async fn json(&self, url: &str) -> Option<Value> {
        let response = http::get(url, self.timeouts).await.ok()?;
        if response.status != 200 {
            return None;
        }
        serde_json::from_slice(&response.body).ok()
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 16 && name.bytes().all(|b| (33..127).contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    async fn respond(listener: &TcpListener, path: &str, status: &str, body: &str) {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert_eq!(line, format!("GET {path} HTTP/1.1\r\n"));
        loop {
            line.clear();
            if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        socket
            .write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn discovery_routes_all_three_calls_and_respects_offline() {
        let listener = TcpListener::bind("127.0.0.1:39258").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut lookup = ProfileLookup::new(crate::SESSION_SERVER_URL, Timeouts::default());
        assert_eq!(lookup.discovery, DISCOVERY);
        lookup.discovery = format!("{origin}/minecraft/client");
        let responder = tokio::spawn(async move {
            let mut document = serde_json::json!({"environment":"prod","discovery":{
                "authentication":{"endpoints":{"getPublicKeys":{"uri":format!("{origin}/custom/keys")}}},
                "session":{"endpoints":{"verify":{"uri":format!("{origin}/check")}}},
                "profiles":{"endpoints":{"getByName":{"uri":format!("{origin}/find/{{name}}")}}}
            }});
            let profile = r#"{"name":"Kitten","id":"00000000000000000000000000000005"}"#;
            respond(
                &listener,
                "/minecraft/client",
                "200 OK",
                &document.to_string(),
            )
            .await;
            respond(
                &listener,
                "/custom/keys",
                "200 OK",
                r#"{"playerCertificateKeys":[{"publicKey":"AQI="}]}"#,
            )
            .await;
            respond(
                &listener,
                "/check?username=Kitten&serverId=-af&ip=127.0.0.1",
                "200 OK",
                profile,
            )
            .await;
            respond(&listener, "/find/kitten", "200 OK", profile).await;
            document["environment"] = "offline".into();
            respond(
                &listener,
                "/minecraft/client",
                "200 OK",
                &document.to_string(),
            )
            .await;
        });
        assert_eq!(lookup.profile_keys().await.unwrap(), vec![vec![1_u8, 2]]);
        let ip = Some(IpAddr::from([127, 0, 0, 1]));
        assert_eq!(
            lookup.verify("Kitten", "-af", ip).await.unwrap().uuid,
            Uuid::from_u128(5)
        );
        assert_eq!(
            lookup.find("KITTen").await,
            Some((Uuid::from_u128(5), "Kitten".into()))
        );
        let offline = lookup.discover().await.unwrap();
        lookup.cache().await.send_replace(Some(offline));
        assert!(matches!(
            lookup.verify("Kitten", "-af", ip).await,
            Err(AuthError::Unavailable(_))
        ));
        assert!(lookup.profile_keys().await.is_err());
        assert!(lookup.find("Kitten").await.is_none());
        responder.await.unwrap();
    }

    #[tokio::test]
    async fn profile_lookup_discovers_once_and_preserves_the_returned_case() {
        let listener = TcpListener::bind("127.0.0.1:39257").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let lookup = ProfileLookup::new(
            &format!("{origin}/session/minecraft/hasJoined"),
            Timeouts::default(),
        );
        let endpoint = format!("{origin}/profiles/{{name}}");
        let responder = tokio::spawn(async move {
            let discovery = serde_json::json!({"discovery":{"profiles":{"endpoints":{"getByName":{"uri":endpoint}}}}});
            for (path, status, body) in [
                ("/minecraft/client", "200 OK", discovery.to_string()),
                (
                    "/profiles/kitten",
                    "200 OK",
                    r#"{"name":"Kitten","id":"00000000000000000000000000000005"}"#.to_owned(),
                ),
                ("/profiles/missing", "404 Not Found", "{}".to_owned()),
            ] {
                respond(&listener, path, status, &body).await;
            }
        });
        assert_eq!(lookup.find("bad name").await, None);
        assert_eq!(
            lookup.find("KITTen").await,
            Some((Uuid::from_u128(5), "Kitten".into()))
        );
        assert_eq!(lookup.find("missing").await, None);
        responder.await.unwrap();
    }
}
