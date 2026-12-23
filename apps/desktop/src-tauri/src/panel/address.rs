//! 从哪个网址打开面板才算数：本机地址（SSH 隧道也是），加上 `--public-url` 给的那一个。
//!
//! 只看浏览器自己填、网页改不了的 `Host` 和 `Origin`。别的网站把域名指到本机（DNS 重绑定）时
//! `Host` 对不上，别的网页偷偷发请求时 `Origin` 对不上。`X-Forwarded-*` 谁都能写，一概不看。
//!
//! Which addresses the panel answers to: this machine (SSH tunnels included) and the one given by
//! `--public-url`.
//!
//! Only `Host` and `Origin` count: the browser fills them in and no page can change them. A site
//! that points its name at this machine (DNS rebinding) fails on `Host`; a page that sends requests
//! behind the user's back fails on `Origin`. Anyone can write `X-Forwarded-*`, so it is ignored.

use axum::http::{HeaderMap, HeaderName, Uri, header};

use crate::text::{Answer, Text, text};

#[derive(Debug, Default)]
pub struct Addresses {
    public: Option<Public>,
}

#[derive(Debug)]
struct Public {
    /// `Host` 里的写法，缺省端口不写。 / As in `Host`, without the default port.
    host: String,
    /// `https://` 加上 `host`。 / `https://` and `host`.
    origin: String,
}

impl Addresses {
    /// `--public-url` 的值。 / The value of `--public-url`.
    pub fn public(url: &str) -> Answer<Self> {
        let host = https_host(url).ok_or_else(|| {
            text!(
                "--public-url 要写成 https://panel.example.com 这样：https 开头，只有域名和端口，后面不带路径。",
                "--public-url takes something like https://panel.example.com: https, a host and \
                 maybe a port, no path."
            )
        })?;
        let origin = format!("https://{host}");
        Ok(Self {
            public: Some(Public { host, origin }),
        })
    }

    pub fn public_url(&self) -> Option<&str> {
        self.public.as_ref().map(|public| &*public.origin)
    }

    /// 地址不对时说清楚该加哪个参数。
    ///
    /// `page` 是打开网页、取脚本和图片，只看 `Host`：那些谁都能看；浏览器取脚本时也写 `Origin`，拦下来
    /// 页面就是一片空白，连该加哪个参数都没处说。
    ///
    /// Says which option to add when the address is wrong.
    ///
    /// `page` is for the page with its scripts and pictures and only looks at `Host`. Those are
    /// public, and browsers send `Origin` for scripts too: refusing them would leave a blank page
    /// that cannot even name the option.
    pub fn check(&self, headers: &HeaderMap, page: bool) -> Answer<()> {
        let (Ok(Some(host)), Ok(origin)) =
            (one(headers, header::HOST), one(headers, header::ORIGIN))
        else {
            return Err(self.wrong(None));
        };
        let host = host.to_ascii_lowercase();
        let local = is_local(&host);
        if !local && !self.is_public(&host) {
            let url = match origin {
                Some(origin) if https_host(origin).is_some() => origin.to_owned(),
                _ => format!("https://{host}"),
            };
            return Err(self.wrong(Some(&url)));
        }
        match origin.filter(|_| !page) {
            None => Ok(()),
            Some(origin) if local && origin.strip_prefix("http://") == Some(&*host) => Ok(()),
            // 有的反向代理会把 `Host` 换成 127.0.0.1，浏览器填的 `Origin` 还是外面的网址。
            // Some reverse proxies replace `Host` by 127.0.0.1; `Origin` keeps the outside address.
            Some(origin) if self.public_url() == Some(origin) => Ok(()),
            Some(origin) => Err(self.wrong(Some(origin))),
        }
    }

    /// 浏览器那头是不是 https。 / Whether the browser's end of the connection is https.
    pub fn over_https(&self, headers: &HeaderMap) -> bool {
        let is = |name, matches: &dyn Fn(&str) -> bool| matches!(one(headers, name), Ok(Some(value)) if matches(value));
        is(header::ORIGIN, &|origin| self.public_url() == Some(origin))
            || is(header::HOST, &|host| {
                self.is_public(&host.to_ascii_lowercase())
            })
    }

    fn is_public(&self, host: &str) -> bool {
        let host = host.strip_suffix(":443").unwrap_or(host);
        self.public
            .as_ref()
            .is_some_and(|public| public.host == host)
    }

    fn wrong(&self, seen: Option<&str>) -> Text {
        match seen.and_then(https_host) {
            Some(host) => text!(
                "面板不认识这个地址。要是你确实想从 https://{host} 打开它，启动面板时加上 --public-url https://{host}；\
                 不然请从本机或者 SSH 隧道打开。",
                "The panel does not know this address. If you do want to open it at https://{host}, \
                 start it with --public-url https://{host}; otherwise use this machine or an SSH \
                 tunnel."
            ),
            None => text!(
                "面板不认识这个地址。请从本机或者 SSH 隧道打开；要从外面打开，得先有 https 网址，再用 --public-url 告诉面板。",
                "The panel does not know this address. Open it on this machine or through an SSH \
                 tunnel. To reach it from outside, set up an https address and name it with \
                 --public-url."
            ),
        }
    }
}

/// 只该有一个的头。重复了或者看不懂就是错的，免得和前面的代理各认各的。
/// A header that may appear once. A repeated or unreadable one is an error, so that the panel and
/// a proxy in front never go by different copies.
fn one(headers: &HeaderMap, name: HeaderName) -> Result<Option<&str>, ()> {
    let mut values = headers.get_all(name).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(());
    }
    first.map(|value| value.to_str().map_err(drop)).transpose()
}

/// 端口随意：隧道这一头用哪个端口由用户定。 / Any port: the user picks the tunnel's end.
fn is_local(host: &str) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| {
        host.strip_prefix(name).is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix(':').is_some_and(|port| {
                    !port.is_empty() && port.bytes().all(|digit| digit.is_ascii_digit())
                })
        })
    })
}

/// 一个不带路径的 https 网址里的域名和端口，小写，缺省端口去掉。
/// The host and port of an https address without a path, in lower case without the default port.
fn https_host(url: &str) -> Option<String> {
    let url: Uri = url.to_ascii_lowercase().parse().ok()?;
    let authority = url.authority()?;
    let whole = url.scheme_str() == Some("https")
        && url.path_and_query().is_none_or(|path| path == "/")
        && !authority.host().is_empty()
        && !authority.as_str().contains('@');
    let host = authority.as_str();
    whole.then(|| host.strip_suffix(":443").unwrap_or(host).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let pairs = pairs.iter();
        pairs
            .map(|(name, value)| (HeaderName::from_static(name), value.parse().unwrap()))
            .fold(HeaderMap::new(), |mut all, (name, value)| {
                all.append(name, value);
                all
            })
    }

    #[test]
    fn only_a_plain_https_address_can_be_public() {
        for url in [
            "https://Panel.example.com",
            "https://panel.example.com:443/",
        ] {
            let addresses = Addresses::public(url).unwrap();
            assert_eq!(addresses.public_url(), Some("https://panel.example.com"));
        }
        for url in [
            "",
            "panel.example.com",
            "http://panel.example.com",
            "https://",
            "https://panel.example.com/bamboo",
            "https://panel.example.com/?a",
            "https://user@panel.example.com",
        ] {
            assert!(Addresses::public(url).is_err(), "{url}");
        }
    }

    #[test]
    fn this_machine_is_known_and_other_names_for_it_are_not() {
        let local = Addresses::default();
        for host in ["127.0.0.1", "127.0.0.1:8765", "LOCALHOST:80", "[::1]:9"] {
            assert!(
                local.check(&headers(&[("host", host)]), false).is_ok(),
                "{host}"
            );
        }
        for host in [
            "evil.test:8765",
            "127.0.0.1.evil.test",
            "localhost.evil.test:8765",
            "127.0.0.1:8765.evil.test",
            "127.0.0.1:",
            "localhost@evil.test",
            "0.0.0.0:8765",
            "192.168.1.2:8765",
            "[::1",
            "",
        ] {
            assert!(
                local.check(&headers(&[("host", host)]), false).is_err(),
                "{host}"
            );
        }
        assert!(local.check(&HeaderMap::new(), false).is_err());
        let twice = [("host", "localhost"), ("host", "evil.test")];
        assert!(local.check(&headers(&twice), false).is_err());
    }

    #[test]
    fn requests_from_other_pages_are_told_apart() {
        let from = |host, origin| headers(&[("host", host), ("origin", origin)]);
        let local = Addresses::default();
        assert!(
            local
                .check(&from("localhost:1", "http://localhost:1"), false)
                .is_ok()
        );
        for origin in [
            "null",
            "http://localhost:2",
            "http://127.0.0.1:1",
            "https://localhost:1",
            "http://evil.test",
            "http://localhost:1.evil.test",
        ] {
            assert!(
                local.check(&from("localhost:1", origin), false).is_err(),
                "{origin}"
            );
        }
        let page = from("localhost:1", "https://localhost:1");
        assert!(local.check(&page, true).is_ok());
        assert!(
            local
                .check(&from("evil.test", "http://evil.test"), true)
                .is_err()
        );
        let twice = [
            ("host", "localhost:1"),
            ("origin", "http://localhost:1"),
            ("origin", "http://evil.test"),
        ];
        assert!(local.check(&headers(&twice), false).is_err());
    }

    #[test]
    fn the_public_address_works_with_and_without_a_rewritten_host() {
        let public = Addresses::public("https://panel.example.com").unwrap();
        for host in [
            "panel.example.com",
            "Panel.Example.com:443",
            "127.0.0.1:8765",
        ] {
            let asked = headers(&[("host", host), ("origin", "https://panel.example.com")]);
            assert!(public.check(&asked, false).is_ok(), "{host}");
            assert!(public.over_https(&asked), "{host}");
        }
        let tunnel = headers(&[("host", "localhost:1"), ("origin", "http://localhost:1")]);
        assert!(public.check(&tunnel, false).is_ok() && !public.over_https(&tunnel));
        for (host, origin) in [
            ("panel.example.com", "http://panel.example.com"),
            ("panel.example.com", "https://evil.test"),
            ("panel.example.com:8443", "https://panel.example.com"),
            ("evil.test", "https://panel.example.com"),
        ] {
            let asked = headers(&[("host", host), ("origin", origin)]);
            assert!(public.check(&asked, false).is_err(), "{host} {origin}");
        }
    }

    #[test]
    fn forwarded_headers_change_nothing() {
        let public = Addresses::public("https://panel.example.com").unwrap();
        let forged = |host| {
            headers(&[
                ("host", host),
                ("x-forwarded-host", "panel.example.com"),
                ("x-forwarded-proto", "https"),
                ("x-forwarded-for", "127.0.0.1"),
                ("forwarded", "host=panel.example.com;proto=https"),
            ])
        };
        assert!(public.check(&forged("evil.test"), false).is_err());
        assert!(!public.over_https(&forged("localhost:1")));
    }

    #[test]
    fn a_wrong_address_names_the_option_to_add() {
        let local = Addresses::default();
        let told =
            |pairs: &[(&'static str, &str)]| local.check(&headers(pairs), false).unwrap_err();
        let option = "--public-url https://panel.example.com";
        for pairs in [
            &[("host", "panel.example.com")][..],
            // 换过 `Host` 的代理。 / A proxy that rewrote `Host`.
            &[
                ("host", "127.0.0.1:8765"),
                ("origin", "https://panel.example.com"),
            ],
        ] {
            let told = told(pairs);
            assert!(
                told.zh.contains(option) && told.en.contains(option),
                "{told}"
            );
        }
        let told = told(&[("host", "bad host<b>")]);
        assert!(!told.zh.contains("<b>") && told.zh.contains("--public-url"));
    }
}
