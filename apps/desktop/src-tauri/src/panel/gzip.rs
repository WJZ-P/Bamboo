//! 压缩发给浏览器的东西。 / Compresses what goes to the browser.

use std::{collections::HashMap, io::Write, mem, sync::OnceLock};

use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use flate2::{Compression, write::GzEncoder};
use futures_util::{Stream, StreamExt, stream};
use include_dir::Dir;
use serde::Serialize;

/// 比这小的压不出多少，一个网络包就装下了。 / Below this it fits one packet anyway.
const WORTH_IT: usize = 1400;

pub fn accepted(headers: &HeaderMap) -> bool {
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

fn whole(data: &[u8], level: Compression) -> Option<Bytes> {
    let mut out = GzEncoder::new(Vec::new(), level);
    out.write_all(data).ok()?;
    Some(out.finish().ok()?.into())
}

/// 脚本和页面压缩一次，留着给以后每次打开用。字体和图片本来就是压缩格式。
/// Text assets are compressed once; fonts and images are already compressed.
pub fn asset(ui: &'static Dir<'_>, name: &str) -> Option<Bytes> {
    static FILES: OnceLock<HashMap<&'static str, Bytes>> = OnceLock::new();
    FILES
        .get_or_init(|| {
            let text = |name: &str| {
                [".html", ".js", ".css"]
                    .iter()
                    .any(|end| name.ends_with(end))
            };
            let roots = ui.files().chain(ui.dirs().flat_map(Dir::files));
            roots
                .filter_map(|file| {
                    let name = file.path().to_str().filter(|name| text(name))?;
                    Some((name, whole(file.contents(), Compression::best())?))
                })
                .collect()
        })
        .get(name)
        .cloned()
}

/// 一个 JSON 回答。 / A JSON answer.
pub fn json(accepted: bool, data: &impl Serialize) -> serde_json::Result<Response> {
    let mut body = Bytes::from(serde_json::to_vec(data)?);
    let mut response = ().into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    if accepted
        && body.len() > WORTH_IT
        && let Some(small) = whole(&body, Compression::fast())
    {
        body = small;
        headers.insert(
            header::CONTENT_ENCODING,
            header::HeaderValue::from_static("gzip"),
        );
    }
    *response.body_mut() = Body::from(body);
    Ok(response)
}

/// 压缩一条不断的流。每一段都冲刷出去，浏览器当场就能解开，不用等下一段。
/// Compresses an endless stream. Each piece is flushed, so the browser can unpack it at once.
pub fn stream<E: Send + 'static>(
    pieces: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
) -> impl Stream<Item = Result<Bytes, E>> + Send {
    let packer = GzEncoder::new(Vec::new(), Compression::fast());
    stream::unfold(
        (Box::pin(pieces), Some(packer)),
        |(mut pieces, packer)| async move {
            let mut packer = packer?;
            let Some(piece) = pieces.next().await else {
                // 收尾，浏览器才知道不是半路断的。 / The trailer tells a proper end from a cut.
                let end = packer.finish().unwrap_or_default();
                return Some((Ok(end.into()), (pieces, None)));
            };
            // 写进内存不会失败。 / Writing to memory does not fail.
            let packed = piece.map(|piece| {
                let _ = packer.write_all(&piece).and_then(|()| packer.flush());
                mem::take(packer.get_mut()).into()
            });
            Some((packed, (pieces, Some(packer))))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{convert::Infallible, io::Read};

    #[tokio::test]
    async fn every_piece_of_a_stream_can_be_read_as_it_arrives() {
        let pieces = ["one\n", "two\n"];
        let sent = stream::iter(pieces.map(|piece| Ok::<_, Infallible>(Bytes::from(piece))));
        let mut packed = Box::pin(stream(sent));
        let mut bytes = Vec::new();
        for so_far in ["one\n", "one\ntwo\n"] {
            bytes.extend(packed.next().await.unwrap().unwrap());
            let mut text = vec![0; so_far.len()];
            let mut reader = flate2::read::GzDecoder::new(&bytes[..]);
            reader.read_exact(&mut text).unwrap();
            assert_eq!(text, so_far.as_bytes());
        }
        bytes.extend(packed.next().await.unwrap().unwrap());
        assert!(packed.next().await.is_none());
        let mut text = String::new();
        let mut reader = flate2::read::GzDecoder::new(&bytes[..]);
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, "one\ntwo\n");
    }

    #[test]
    fn small_answers_stay_as_they_are() {
        for (accepted, length, packed) in
            [(true, 10, false), (true, 5000, true), (false, 5000, false)]
        {
            let response = json(accepted, &"a".repeat(length)).unwrap();
            let headers = response.headers();
            assert_eq!(headers.contains_key(header::CONTENT_ENCODING), packed);
        }
    }
}
