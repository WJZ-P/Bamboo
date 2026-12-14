//! 管理服务器的 HTTP 升级、认证和 WebSocket 帧（官方用 Netty 的 `HttpServerCodec`、
//! `HttpObjectAggregator(65536)`、`AuthenticationHandler`、`WebSocketServerProtocolHandler("/")`
//! 和 `WebSocketFrameAggregator(65536)`）。
//!
//! The management server's HTTP upgrade, authentication and WebSocket frames (vanilla uses
//! Netty's `HttpServerCodec`, `HttpObjectAggregator(65536)`, `AuthenticationHandler`,
//! `WebSocketServerProtocolHandler("/")` and `WebSocketFrameAggregator(65536)`).

use base64::Engine as _;
use sha1::{Digest, Sha1};

/// 聚合后的消息和单帧的上限。 / The cap on an aggregated message and on one frame.
pub(crate) const MAX_MESSAGE: usize = 65_536;
/// 请求行加请求头的上限（Netty `HttpObjectDecoder` 的 8192）。
///
/// The cap on the request line plus headers (Netty `HttpObjectDecoder`'s 8192).
pub(crate) const MAX_HEAD: usize = 8_192;
const WEBSOCKET_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// 用 `Sec-WebSocket-Protocol` 认证时的前缀和回给客户端的子协议。
///
/// The prefix for authenticating through `Sec-WebSocket-Protocol` and the subprotocol
/// sent back.
const SUBPROTOCOL: &str = "minecraft-v1";

/// 解出来的请求头。 / A parsed request head.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) uri: String,
    headers: Vec<(String, String)>,
}

impl Request {
    /// 同名头取第一个，名字不分大小写。 / The first header of a name, case-insensitive.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// 在缓冲里找完整的请求头。`Ok(None)` 是还没收全；`Err` 是坏请求或超长。
///
/// Find a complete request head in the buffer. `Ok(None)` means not yet complete; `Err` is
/// a malformed or oversized request.
pub(crate) fn parse_request(buffer: &[u8]) -> Result<Option<(Request, usize)>, ()> {
    let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
        return if buffer.len() > MAX_HEAD {
            Err(())
        } else {
            Ok(None)
        };
    };
    if end > MAX_HEAD {
        return Err(());
    }
    let head = std::str::from_utf8(&buffer[..end]).map_err(|_| ())?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let method = first.next().unwrap_or_default().to_owned();
    let uri = first.next().unwrap_or_default().to_owned();
    if method.is_empty() || uri.is_empty() || !first.next().is_some_and(|v| v.starts_with("HTTP/"))
    {
        return Err(());
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(())?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    let request = Request {
        method,
        uri,
        headers,
    };
    // 聚合器之后才轮到认证：请求体也要收完，但升级请求通常没有。
    // Authentication follows the aggregator, so a body is consumed too; upgrades rarely
    // have one.
    let body = request
        .header("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if body > MAX_MESSAGE {
        return Err(());
    }
    let total = end + 4 + body;
    Ok((buffer.len() >= total).then_some((request, total)))
}

/// 官方 `AuthenticationHandler.performSecurityChecks` 的结果。
///
/// The result of vanilla `AuthenticationHandler.performSecurityChecks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Auth {
    /// 通过；`true` 时令牌在 `Sec-WebSocket-Protocol` 里，回应要带子协议。
    ///
    /// Allowed; `true` when the token came in `Sec-WebSocket-Protocol`, so the response
    /// carries the subprotocol.
    Allowed(bool),
    Denied(&'static str),
}

/// 官方 `isValidApiKey`：空串不行，其余按字节定长比较。
///
/// Vanilla `isValidApiKey`: empty never matches; otherwise a constant-time byte compare.
fn valid_key(token: &str, secret: &str) -> bool {
    use subtle::ConstantTimeEq;
    !token.is_empty() && bool::from(token.as_bytes().ct_eq(secret.as_bytes()))
}

/// 官方 `performSecurityChecks`：先看 `Authorization: Bearer`，再看
/// `Sec-WebSocket-Protocol: minecraft-v1,<密钥>`；后者还要求 `Origin` 在允许表里。
///
/// Vanilla `performSecurityChecks`: `Authorization: Bearer` first, then
/// `Sec-WebSocket-Protocol: minecraft-v1,<key>`; the latter also needs an allowed `Origin`.
pub(crate) fn authenticate(request: &Request, secret: &str, origins: &[String]) -> Auth {
    if let Some(token) = request
        .header("authorization")
        .and_then(|value| value.strip_prefix("Bearer"))
    {
        return if valid_key(token.trim(), secret) {
            Auth::Allowed(false)
        } else {
            Auth::Denied("Invalid API key")
        };
    }
    if let Some(token) = request
        .header("sec-websocket-protocol")
        .and_then(|value| value.strip_prefix("minecraft-v1,"))
    {
        let origin = request.header("origin").unwrap_or_default();
        if origin.is_empty() || !origins.iter().any(|allowed| allowed == origin) {
            return Auth::Denied("Origin Not Allowed");
        }
        return if valid_key(token.trim(), secret) {
            Auth::Allowed(true)
        } else {
            Auth::Denied("Invalid API key")
        };
    }
    Auth::Denied("Missing API key")
}

/// 官方 `sendUnauthorizedResponse`。 / Vanilla `sendUnauthorizedResponse`.
pub(crate) fn unauthorized(reason: &str) -> Vec<u8> {
    let body = format!(r#"{{"error":"Unauthorized","message":"{reason}"}}"#);
    format!(
        "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// 握手之后怎么办。 / What follows the handshake.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Handshake {
    /// 回 101，进入 WebSocket。 / Answer 101 and switch to WebSocket.
    Upgrade(Vec<u8>),
    /// 回这条错误后关闭。 / Answer this error, then close.
    Refuse(Vec<u8>),
    /// 不是 WebSocket 路径：官方没人处理，这里直接关。
    ///
    /// Not the WebSocket path: nothing handles it in vanilla; close here.
    Close,
}

fn plain(status: &str, extra: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\n{extra}content-length: 0\r\nconnection: close\r\n\r\n")
        .into_bytes()
}

/// Netty `WebSocketServerProtocolHandshakeHandler` 和 `WebSocketServerHandshaker13`。
///
/// Netty `WebSocketServerProtocolHandshakeHandler` and `WebSocketServerHandshaker13`.
pub(crate) fn handshake(request: &Request, subprotocol: bool) -> Handshake {
    if request.uri != "/" {
        return Handshake::Close;
    }
    if request.method != "GET" {
        return Handshake::Refuse(plain("403 Forbidden", ""));
    }
    if request.header("sec-websocket-version") != Some("13") {
        return Handshake::Refuse(plain(
            "426 Upgrade Required",
            "sec-websocket-version: 13\r\n",
        ));
    }
    let upgrade = request
        .header("upgrade")
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let connection = request.header("connection").is_some_and(|value| {
        value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    let Some(key) = request.header("sec-websocket-key").filter(|key| {
        upgrade
            && connection
            && base64::engine::general_purpose::STANDARD
                .decode(key)
                .is_ok_and(|v| v.len() == 16)
    }) else {
        return Handshake::Refuse(plain("400 Bad Request", ""));
    };
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    hasher.update(WEBSOCKET_GUID.as_bytes());
    let accept = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
    let protocol = if subprotocol {
        format!("sec-websocket-protocol: {SUBPROTOCOL}\r\n")
    } else {
        String::new()
    };
    Handshake::Upgrade(
        format!(
            "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: upgrade\r\nsec-websocket-accept: {accept}\r\n{protocol}\r\n"
        )
        .into_bytes(),
    )
}

/// 一帧解出来的东西。 / What one frame yields.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    /// 收齐的文本消息。 / A complete text message.
    Text(String),
    /// 要回的 Pong。 / A Pong to send back.
    Ping(Vec<u8>),
    /// 对方要关；回 Close 后断开。 / The peer closes; answer Close and disconnect.
    Close(Vec<u8>),
    /// 协议错误：发这个关闭码后断开。 / A protocol error: send this close code, then disconnect.
    Fail(u16),
    /// 不用处理的帧（Pong、二进制消息、未完的分片）。
    ///
    /// A frame that needs nothing (Pong, a binary message, an unfinished fragment).
    Skip,
}

/// 跨帧的分片状态。 / Fragment state across frames.
#[derive(Debug, Default)]
pub(crate) struct Reassembly {
    /// 正在收的分片消息：是不是文本、收到的内容。
    ///
    /// The fragmented message in progress: whether it is text, and its content so far.
    partial: Option<(bool, Vec<u8>)>,
}

/// 从缓冲里切一帧。`Ok(None)` 是还没收全。
///
/// Cut one frame from the buffer. `Ok(None)` means it is not complete yet.
pub(crate) fn next_frame(buffer: &[u8], state: &mut Reassembly) -> Option<(Frame, usize)> {
    let [first, second, ..] = *buffer else {
        return None;
    };
    let fin = first & 0x80 != 0;
    let opcode = first & 0x0f;
    if first & 0x70 != 0 {
        return Some((Frame::Fail(1002), buffer.len()));
    }
    // 客户端发的帧必须带掩码（Netty `allowMaskMismatch = false`）。
    // Client frames must be masked (Netty `allowMaskMismatch = false`).
    if second & 0x80 == 0 {
        return Some((Frame::Fail(1002), buffer.len()));
    }
    let (length, mut at) = match second & 0x7f {
        126 => (
            u64::from(u16::from_be_bytes(buffer.get(2..4)?.try_into().ok()?)),
            4,
        ),
        127 => (u64::from_be_bytes(buffer.get(2..10)?.try_into().ok()?), 10),
        short => (u64::from(short), 2),
    };
    if (opcode >= 8 && (!fin || length > 125))
        || (at == 4 && length < 126)
        || (at == 10 && length <= u16::MAX as u64)
    {
        return Some((Frame::Fail(1002), buffer.len()));
    }
    if length > MAX_MESSAGE as u64 {
        return Some((Frame::Fail(1009), buffer.len()));
    }
    let mask: [u8; 4] = buffer.get(at..at + 4)?.try_into().ok()?;
    at += 4;
    let end = at + length as usize;
    let payload: Vec<u8> = buffer
        .get(at..end)?
        .iter()
        .enumerate()
        .map(|(i, byte)| byte ^ mask[i % 4])
        .collect();
    let frame = match opcode {
        0x8 => Frame::Close(payload),
        0x9 => Frame::Ping(payload),
        0xa => Frame::Skip,
        0x1 | 0x2 if state.partial.is_some() => Frame::Fail(1002),
        0x1 | 0x2 if fin => {
            if opcode == 0x1 {
                text(payload)
            } else {
                Frame::Skip
            }
        }
        0x1 | 0x2 => {
            state.partial = Some((opcode == 0x1, payload));
            Frame::Skip
        }
        0x0 => match state.partial.as_mut() {
            None => Frame::Fail(1002),
            Some((_, content)) if content.len() + payload.len() > MAX_MESSAGE => Frame::Fail(1009),
            Some((is_text, content)) => {
                content.extend_from_slice(&payload);
                if fin {
                    let is_text = *is_text;
                    let (_, content) = state.partial.take().unwrap_or_default();
                    if is_text { text(content) } else { Frame::Skip }
                } else {
                    Frame::Skip
                }
            }
        },
        _ => Frame::Fail(1002),
    };
    Some((frame, end))
}

fn text(payload: Vec<u8>) -> Frame {
    match String::from_utf8(payload) {
        Ok(text) => Frame::Text(text),
        Err(_) => Frame::Fail(1007),
    }
}

/// 编一帧服务端发的帧（不带掩码、不分片）。
///
/// Encode one server frame (unmasked, unfragmented).
pub(crate) fn encode(opcode: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(0x80 | opcode);
    match payload.len() {
        len @ 0..=125 => out.push(len as u8),
        len @ 126..=0xffff => {
            out.push(126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
}

/// 文本帧。 / A text frame.
pub(crate) const TEXT: u8 = 0x1;
/// 关闭帧。 / A close frame.
pub(crate) const CLOSE: u8 = 0x8;
/// Pong 帧。 / A pong frame.
pub(crate) const PONG: u8 = 0xa;

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> Request {
        parse_request(text.as_bytes()).unwrap().unwrap().0
    }

    const SECRET: &str = "abcdefghijABCDEFGHIJ0123456789abcdefghij";

    #[test]
    fn bearer_and_subprotocol_tokens_follow_the_vanilla_checks() {
        let bearer = request(&format!(
            "GET / HTTP/1.1\r\nAuthorization: Bearer {SECRET}\r\n\r\n"
        ));
        assert_eq!(authenticate(&bearer, SECRET, &[]), Auth::Allowed(false));
        let wrong = request("GET / HTTP/1.1\r\nAuthorization: Bearer nope\r\n\r\n");
        assert_eq!(
            authenticate(&wrong, SECRET, &[]),
            Auth::Denied("Invalid API key")
        );
        let protocol = format!(
            "GET / HTTP/1.1\r\nSec-WebSocket-Protocol: minecraft-v1,{SECRET}\r\nOrigin: http://panel\r\n\r\n"
        );
        let protocol = request(&protocol);
        assert_eq!(
            authenticate(&protocol, SECRET, &["http://panel".into()]),
            Auth::Allowed(true)
        );
        assert_eq!(
            authenticate(&protocol, SECRET, &["http://other".into()]),
            Auth::Denied("Origin Not Allowed")
        );
        let none = request("GET / HTTP/1.1\r\n\r\n");
        assert_eq!(
            authenticate(&none, SECRET, &[]),
            Auth::Denied("Missing API key")
        );
        assert_eq!(
            String::from_utf8(unauthorized("Missing API key")).unwrap(),
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: 52\r\nconnection: close\r\n\r\n{\"error\":\"Unauthorized\",\"message\":\"Missing API key\"}"
        );
    }

    #[test]
    fn the_upgrade_answers_with_the_rfc_accept_key_and_the_subprotocol() {
        // RFC 6455 第 1.3 节的例子。 / The example of RFC 6455 section 1.3.
        let upgrade = request(
            "GET / HTTP/1.1\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        );
        let Handshake::Upgrade(response) = handshake(&upgrade, true) else {
            panic!("升级成功");
        };
        let response = String::from_utf8(response).unwrap();
        assert!(response.contains("sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
        assert!(response.contains("sec-websocket-protocol: minecraft-v1\r\n"));
        let post = request("POST / HTTP/1.1\r\n\r\n");
        assert!(matches!(handshake(&post, false), Handshake::Refuse(_)));
        let elsewhere = request("GET /rpc HTTP/1.1\r\n\r\n");
        assert_eq!(handshake(&elsewhere, false), Handshake::Close);
    }

    fn masked(first: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [1, 2, 3, 4];
        let mut out = vec![first, 0x80 | payload.len() as u8];
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    #[test]
    fn frames_unmask_reassemble_and_reject_unmasked_input() {
        let mut state = Reassembly::default();
        let frame = masked(0x81, b"{}");
        assert_eq!(
            next_frame(&frame, &mut state),
            Some((Frame::Text("{}".into()), frame.len()))
        );
        assert_eq!(next_frame(&frame[..3], &mut state), None);
        let first = masked(0x01, b"[1,");
        let last = masked(0x80, b"2]");
        assert_eq!(next_frame(&first, &mut state).unwrap().0, Frame::Skip);
        assert_eq!(
            next_frame(&last, &mut state).unwrap().0,
            Frame::Text("[1,2]".into())
        );
        assert_eq!(
            next_frame(&[0x81, 0x00], &mut state).unwrap().0,
            Frame::Fail(1002)
        );
        let ping = masked(0x89, b"hi");
        assert_eq!(
            next_frame(&ping, &mut state).unwrap().0,
            Frame::Ping(b"hi".to_vec())
        );
        let mut out = Vec::new();
        encode(TEXT, b"ok", &mut out);
        assert_eq!(out, [0x81, 2, b'o', b'k']);
    }
}
