use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};

const CHANNEL: &str = "network:echo";
const DENIED: &[&str] = &["Denied"];

struct Network {
    api: Api,
    next: AtomicU64,
    jobs: Mutex<BTreeMap<u64, (abi::Uuid, Vec<u8>)>>,
}

impl Plugin for Network {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.channel(CHANNEL)?;
        for event in [abi::PLUGIN_MESSAGE, abi::PRE_LOGIN, abi::SERVER_LIST_PING] {
            reg.event(event, 0, false, 0)?;
        }
        Ok(Self {
            api: reg.api(),
            next: AtomicU64::new(0),
            jobs: Mutex::default(),
        })
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::PreLogin { name, .. } if DENIED.contains(&name) => {
                event.deny_login("This name is on the server's deny list.")
            }
            EventData::ServerListPing(_) => {
                let mut listing = event.server_list()?;
                listing.motd = "Network example".into();
                event.set_server_list(&listing)
            }
            EventData::PluginMessage(CHANNEL, data) => {
                if self.api.player_channel(event.player, CHANNEL)? {
                    self.api.send_payload(event.player, CHANNEL, data)?;
                }
                let uuid = self.api.player(event.player)?.uuid;
                let job = self.next.fetch_add(1, Ordering::Relaxed);
                self.jobs.lock().unwrap().insert(job, (uuid, data.to_vec()));
                if self.api.run_async(job).is_err() {
                    self.jobs.lock().unwrap().remove(&job);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn on_task(&self, player: u64, cookie: u64) -> Result<(), Status> {
        if player != 0 {
            return self.api.message(player, &format!("Byte sum: {cookie}"));
        }
        if let Some((uuid, data)) = self.jobs.lock().unwrap().remove(&cookie) {
            let sum = data.into_iter().map(u64::from).sum();
            self.api.run_on_player(uuid, 1, sum)?;
        }
        Ok(())
    }
}

bamboo_plugin::export_plugin!(Network, static_when = test);
