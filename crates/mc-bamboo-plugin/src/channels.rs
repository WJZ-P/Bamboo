use super::{CURRENT, Context, HookTable, Lease, abi, runtime::fault::traced};
use abi::Status;
use mc_bamboo_protocol::packet::play::{CLIENTBOUND_PAYLOAD_LIMIT, CustomPayload};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Channels(BTreeMap<String, BTreeMap<String, Vec<usize>>>);

impl Channels {
    pub(super) fn install(&mut self, plugin: usize, channels: Vec<String>) {
        for channel in channels {
            let (ns, path) = channel.split_once(':').unwrap();
            self.0
                .entry(ns.into())
                .or_default()
                .entry(path.into())
                .or_default()
                .push(plugin);
        }
    }
    pub(super) fn mask(&self) -> super::HookMask {
        super::HookMask::from(!self.0.is_empty()) << abi::PLUGIN_MESSAGE
    }
}

pub(super) unsafe extern "C" fn register_channel(channel: abi::Str) -> Status {
    traced!(CURRENT.with_borrow_mut(|f| {
        let Some(f) = f.as_mut().filter(|f| f.registrations.is_some()) else {
            return Status::NO_CONTEXT;
        };
        let Some(channel) = (unsafe { channel.as_str() }) else {
            return crate::fail!(INVALID, "the channel name is not valid UTF-8");
        };
        if CustomPayload::new(channel, &[]).is_err()
            || matches!(
                channel,
                "minecraft:brand" | "minecraft:register" | "minecraft:unregister"
            )
        {
            return crate::fail!(
                INVALID,
                "{channel:?} is not a namespace:path channel, or the server keeps it"
            );
        }
        if !f.channels.iter().any(|s| s == channel) {
            f.channels.push(channel.to_owned());
        }
        Status::OK
    }))
}

impl HookTable {
    /// 连接是否需要保留此载荷。 / Whether a connection needs to retain this payload.
    pub fn tracks_channel(&self, namespace: &str, path: &str) -> bool {
        let channels = &self.frozen.channels.0;
        !channels.is_empty()
            && ((namespace == "minecraft" && matches!(path, "register" | "unregister"))
                || channels
                    .get(namespace)
                    .is_some_and(|m| m.contains_key(path)))
    }

    /// 对此通道登记过的插件。 / Plugins registered for this channel.
    pub fn channel_owners(&self, channel: &str) -> &[usize] {
        channel
            .split_once(':')
            .and_then(|(ns, path)| self.frozen.channels.0.get(ns)?.get(path))
            .map_or(&[], Vec::as_slice)
    }

    /// 按线上的字节上限分批公告有效通道。 / Advertise active channels in bounded batches.
    pub fn advertise_channels(&self, mut send: impl FnMut(&[u8])) {
        let mut bytes = Vec::new();
        for (ns, paths) in &self.frozen.channels.0 {
            for (path, owners) in paths {
                if !owners.iter().any(|&i| !self.plugins()[i].disabled()) {
                    continue;
                }
                if bytes.len() + ns.len() + path.len() + 2 > CLIENTBOUND_PAYLOAD_LIMIT {
                    send(&bytes);
                    bytes.clear();
                }
                if !bytes.is_empty() {
                    bytes.push(0);
                }
                bytes.extend(ns.bytes());
                bytes.push(b':');
                bytes.extend(path.bytes());
            }
        }
        if !bytes.is_empty() {
            send(&bytes);
        }
    }

    /// 在持有玩家的岛上只通知通道的登记者。 / Invoke channel subscribers on the owning island.
    pub fn plugin_message(
        &self,
        player: u64,
        channel: &str,
        data: &[u8],
        ctx: &mut dyn Context,
        lease: Option<&Lease>,
    ) {
        let owners = self.channel_owners(channel);
        for l in self.listeners_for(abi::PLUGIN_MESSAGE) {
            if owners.binary_search(&l.plugin).is_err() {
                continue;
            }
            let mut event = abi::PluginMessage {
                header: abi::EventHeader {
                    kind: abi::PLUGIN_MESSAGE,
                    size: size_of::<abi::PluginMessage>() as u32,
                    flags: 0,
                },
                player,
                channel: abi::Str::borrowed(channel),
                data: abi::Bytes::borrowed(data),
            };
            self.callback(
                l.plugin,
                usize::from(abi::PLUGIN_MESSAGE),
                ctx,
                lease,
                || unsafe { (l.call)(&raw mut event.header, l.user) },
            );
        }
    }
}
