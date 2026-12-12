//! 正版模式管理命令的单个名字查询。会话认证和档案查询的返回名字语义不同。
//! Single-name lookups for online administration. Unlike session authentication,
//! a lookup returns the spelling from the profile service.

use std::sync::OnceLock;

use serde_json::Value;
use uuid::Uuid;

use crate::{Timeouts, http};

const DISCOVERY: &str = "https://discovery.minecraftservices.com/minecraft/client";

/// 首次缓存未命中时才解析档案服务的查询地址。
/// Discover the profile endpoint lazily on the first cache miss.
pub struct ProfileLookup {
    discovery: String,
    endpoint: OnceLock<String>,
    timeouts: Timeouts,
}

impl ProfileLookup {
    /// 非默认会话服务沿用同一来源，避免把私服用户名发到其他服务。
    /// Use the configured origin for private session services.
    pub fn new(session_server_url: &str, timeouts: Timeouts) -> Self {
        let discovery = if session_server_url == crate::SESSION_SERVER_URL {
            DISCOVERY.to_owned()
        } else {
            let authority = session_server_url
                .split('/')
                .take(3)
                .collect::<Vec<_>>()
                .join("/");
            format!("{authority}/minecraft/client")
        };
        Self {
            discovery,
            endpoint: OnceLock::new(),
            timeouts,
        }
    }

    /// 查询一个名字，未知玩家、网络失败和不完整的回复都返回空。
    /// Look up a name, returning nothing on a miss, transport error or incomplete reply.
    pub async fn find(&self, name: &str) -> Option<(Uuid, String)> {
        if !valid_name(name) {
            return None;
        }
        let endpoint = match self.endpoint.get() {
            Some(endpoint) => endpoint,
            None => {
                let response = self.json(&self.discovery).await?;
                let url = response
                    .pointer("/discovery/profiles/endpoints/getByName/uri")?
                    .as_str()?;
                if !url.contains("{name}") || !self.allowed_endpoint(url) {
                    return None;
                }
                self.endpoint.get_or_init(|| url.to_owned())
            }
        };
        let path = crate::session::encode_query(&name.to_ascii_lowercase());
        let response = self.json(&endpoint.replace("{name}", &path)).await?;
        let uuid = Uuid::parse_str(response.get("id")?.as_str()?).ok()?;
        let canonical = response.get("name")?.as_str()?;
        canonical
            .eq_ignore_ascii_case(name)
            .then(|| (uuid, canonical.to_owned()))
    }

    fn allowed_endpoint(&self, url: &str) -> bool {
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
