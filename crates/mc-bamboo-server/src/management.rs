//! 服务器管理接口的配置。 / Server management configuration.

use rand::{Rng, distributions::Alphanumeric, rngs::OsRng};

/// 管理接口的监听和认证参数。 / Listener and authentication settings.
#[derive(Clone, PartialEq, Eq)]
pub struct ManagementConfig {
    /// 监听主机。 / Bind host.
    pub host: String,
    /// 端口，0 由系统分配。 / Port, zero for an ephemeral port.
    pub port: i32,
    /// 40 位字母数字密钥。 / Forty alphanumeric characters.
    pub secret: String,
    /// 允许用子协议认证的来源，逗号分隔。 / Comma-separated browser origins.
    pub allowed_origins: String,
    /// 是否启用 TLS。 / Require TLS.
    pub tls_enabled: bool,
    /// PKCS#12 密钥库路径。 / PKCS#12 identity path.
    pub keystore: String,
    /// 密钥库口令。 / Keystore password.
    pub keystore_password: String,
    /// 心跳秒数，非正数关闭。 / Heartbeat interval in seconds, disabled when nonpositive.
    pub heartbeat: i32,
}

impl Default for ManagementConfig {
    fn default() -> Self {
        Self {
            host: "localhost".into(),
            port: 0,
            secret: OsRng
                .sample_iter(Alphanumeric)
                .take(40)
                .map(char::from)
                .collect(),
            allowed_origins: String::new(),
            tls_enabled: true,
            keystore: String::new(),
            keystore_password: String::new(),
            heartbeat: 0,
        }
    }
}

impl std::fmt::Debug for ManagementConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagementConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("allowed_origins", &self.allowed_origins)
            .field("tls_enabled", &self.tls_enabled)
            .field("keystore", &self.keystore)
            .field("heartbeat", &self.heartbeat)
            .finish_non_exhaustive()
    }
}
