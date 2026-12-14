use super::*;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn invalid_credentials_and_missing_tls_identity_fail_closed() {
    let mut config = ManagementConfig::default();
    assert!(websocket::security(&config, Path::new(".")).is_err());
    config.tls_enabled = false;
    assert!(
        websocket::security(&config, Path::new("."))
            .unwrap()
            .is_none()
    );
    config.secret.replace_range(..1, "!");
    assert!(websocket::security(&config, Path::new(".")).is_err());
}

async fn handshake(config: &ManagementConfig, headers: &str) -> String {
    let (mut client, mut server) = tokio::io::duplex(4096);
    let input = format!(
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{headers}\r\n"
    );
    client.write_all(input.as_bytes()).await.unwrap();
    let _ = websocket::upgrade(&mut server, config).await;
    drop(server);
    let mut out = String::new();
    client.read_to_string(&mut out).await.unwrap();
    out
}

#[tokio::test]
async fn two_authentication_paths_enforce_origin_and_precedence() {
    let config = ManagementConfig {
        allowed_origins: "https://a,https://b".into(),
        ..Default::default()
    };
    let auth = format!("Authorization: Bearer {}\r\n", config.secret);
    let sub = format!(
        "Sec-WebSocket-Protocol: minecraft-v1, {}\r\n",
        config.secret
    );
    let accepted = handshake(&config, &auth).await;
    assert!(accepted.starts_with("HTTP/1.1 101"));
    assert!(accepted.contains("sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
    assert!(!accepted.contains("minecraft-v1"));
    let browser = format!("{sub}Origin: https://b\r\n");
    assert!(
        handshake(&config, &browser)
            .await
            .contains("sec-websocket-protocol: minecraft-v1\r\n")
    );
    for (header, reason) in [
        (String::new(), "Missing API key"),
        (sub.clone(), "Origin Not Allowed"),
        (
            format!("{sub}Origin: https://bad\r\n"),
            "Origin Not Allowed",
        ),
        (
            format!("Authorization: Bearer bad\r\n{browser}"),
            "Invalid API key",
        ),
    ] {
        let response = handshake(&config, &header).await;
        assert!(response.starts_with("HTTP/1.1 401") && response.contains(reason));
    }
}

#[tokio::test]
async fn masked_fragmented_text_survives_a_ping_and_rejects_invalid_lengths() {
    let mut input = &[
        1u8, 129, 1, 2, 3, 4, 122, 137, 128, 0, 0, 0, 0, 128, 129, 1, 2, 3, 4, 124,
    ][..];
    let mut reader = websocket::Reader::default();
    assert!(matches!(
        reader.read(&mut input).await.unwrap(),
        Event::Ping(_)
    ));
    assert!(matches!(reader.read(&mut input).await.unwrap(),Event::Text(s) if s=="{}"));
    for mut invalid in [
        &[129u8, 1, 1][..],
        &[129, 255, 0, 0, 0, 0, 0, 1, 0, 1],
        &[9, 128],
        &[128, 128, 1, 2, 3, 4],
    ] {
        assert_eq!(
            reader.read(&mut invalid).await.err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[tokio::test]
async fn mixed_batch_keeps_explicit_null_id_and_skips_notifications() {
    let batch = json!([
        {"id":null,"method":"rpc.discover"},
        {"method":"minecraft:players"},
        {"id":"a","method":"serversettings/motd/set","params":{"message":"hello"}},
        {"id":2,"method":"players","params":[1]},
        {"id":3,"method":"unknown"},
        {"id":true,"method":"players"},
    ]);
    let mut calls = Vec::new();
    let reply = protocol::respond(true, &batch.to_string(), |name, arg| {
        calls.push(name);
        std::future::ready(Ok(arg))
    })
    .await
    .unwrap();
    let result: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(calls, ["players", "serversettings/motd/set"]);
    assert_eq!(result.as_array().unwrap().len(), 5);
    assert_eq!(result[0]["result"]["methods"].as_array().unwrap().len(), 89);
    assert_eq!(
        result[1],
        json!({"jsonrpc":"2.0","id":"a","result":"hello"})
    );
    for (i, code) in [(2, -32602), (3, -32601), (4, -32600)] {
        assert_eq!(result[i]["error"]["code"], code);
    }
}

fn settings(secret: &str, tls: Option<(&str, &str)>) -> ManagementConfig {
    let (keystore, password) = tls.unwrap_or_default();
    ManagementConfig {
        host: "127.0.0.1".into(),
        port: 0,
        secret: secret.into(),
        tls_enabled: tls.is_some(),
        keystore: keystore.into(),
        keystore_password: password.into(),
        ..Default::default()
    }
}

fn bind(settings: ManagementConfig) -> Result<Bound, ManagementStartError> {
    Bound::new(&settings, Path::new("."))
}
const SECRET: &str = "abcdefghijABCDEFGHIJ0123456789abcdefghij";

#[test]
fn bad_secrets_and_tls_setups_stop_the_start_with_the_vanilla_messages() {
    let error = bind(settings("short", None)).err().unwrap();
    assert_eq!(
        error.to_string(),
        "Invalid management server secret, must be 40 alphanumeric characters"
    );
    let error = bind(settings(SECRET, Some(("", "")))).err().unwrap();
    assert_eq!(
        error.to_string(),
        "Failed to configure TLS for the server management protocol: TLS is enabled but keystore is not configured"
    );
    let missing = std::env::temp_dir().join(format!("bamboo-no-keystore-{}", uuid::Uuid::new_v4()));
    let error = bind(settings(SECRET, Some((missing.to_str().unwrap(), ""))))
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        format!(
            "Failed to configure TLS for the server management protocol: Supplied keystore is not a file or does not exist: '{}'",
            missing.display()
        )
    );
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut busy = settings(SECRET, None);
    busy.port = i32::from(taken.local_addr().unwrap().port());
    assert!(matches!(bind(busy), Err(ManagementStartError::Bind { .. })));
    assert!(bind(settings(SECRET, None)).is_ok());
}

#[test]
fn secrets_must_be_forty_letters_or_digits() {
    assert!(valid_secret("abcdefghijABCDEFGHIJ0123456789abcdefghij"));
    assert!(!valid_secret("abcdefghijABCDEFGHIJ0123456789abcdefghi"));
    assert!(!valid_secret("abcdefghijABCDEFGHIJ0123456789abcdefghi-"));
}
