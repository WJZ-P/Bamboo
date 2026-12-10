//! 原生插件示例。 / Example native plugin.
use bamboo_plugin::{Logger, Plugin, Registrar, Status, abi, export_plugin};
use std::{fs, io};

struct Guard {
    log: Logger,
    panic_on_enable: bool,
}

impl Plugin for Guard {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        let log = registrar.logger();
        log.log(abi::LOG_INFO, "guard loaded");
        let config = match fs::read_to_string(registrar.plugin_dir().join("config.toml")) {
            Ok(text) => text.parse::<toml::Table>().map_err(|_| Status::INVALID)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => toml::Table::new(),
            Err(_) => return Err(Status::INVALID),
        };
        let panic_on_enable = match config.get("panic_on_enable") {
            None => false,
            Some(value) => value.as_bool().ok_or(Status::INVALID)?,
        };
        Ok(Self {
            log,
            panic_on_enable,
        })
    }

    fn on_enable(&self) -> Status {
        assert!(!self.panic_on_enable, "guard panic_on_enable");
        self.log.log(abi::LOG_INFO, "guard enabled");
        Status::OK
    }

    fn on_disable(&self) -> Status {
        self.log.log(abi::LOG_INFO, "guard disabled");
        Status::OK
    }
}

export_plugin!(Guard, static_when = feature = "static-registration");
