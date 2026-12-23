//! World-local registry and bounded mailboxes. Calls never invoke another plugin inline.
use super::{Active, Status};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
mod economy;

/// 能用名册和账本的回调；记下是哪个函数归调用的那层管。
/// A callback that may use the directory and ledgers; recording the function is up to the caller.
pub(super) fn within<T>(work: impl FnOnce(&Active<'_>) -> T) -> Result<T, Status> {
    super::frame(|entry| {
        let f = entry.ok_or(Status::NO_CONTEXT)?;
        if !f.world || f.lease.is_some_and(super::Lease::revoked) || f.plugin.disabled() {
            return Err(super::fault::no_context(f));
        }
        Ok(work(f))
    })
}
pub(super) fn access<F: FnOnce(&Active<'_>) -> Status>(work: F) -> Status {
    let status = within(work).unwrap_or_else(|status| status);
    if status != Status::OK {
        return super::fault::failed(std::any::type_name::<F>(), status);
    }
    status
}
pub(super) fn check_name(s: &str) -> Result<(), Status> {
    if s.is_empty()
        || s.len() > 64
        || !s.as_bytes()[0].is_ascii_lowercase()
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
    {
        return Err(crate::fail!(
            INVALID,
            "{s:?} is not a name: a lowercase letter, then letters, digits, '.', '_' or '-'"
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Platform {
    directory: Mutex<Directory>,
    currencies: Mutex<BTreeMap<String, Arc<economy::Currency>>>,
}
#[derive(Default)]
struct Directory {
    services: BTreeMap<String, (usize, u32)>,
    requests: BTreeMap<u64, Request>,
    serial: u64,
}
struct Request {
    service: String,
    from: usize,
    to: usize,
    data: String,
    expires: i64,
    claimed: bool,
    response: Option<String>,
}
impl Directory {
    fn lookup(&self, name: &str) -> Result<(usize, u32), Status> {
        check_name(name)?;
        self.services.get(name).copied().ok_or(Status::NOT_FOUND)
    }
    fn provider(&self, f: &Active<'_>, name: &str) -> Result<(), Status> {
        (self.lookup(name)?.0 == f.index)
            .then_some(())
            .ok_or(Status::REFUSED)
    }
    fn request(&mut self, f: &Active<'_>, id: u64, provider: bool) -> Result<&mut Request, Status> {
        let req = self.requests.get_mut(&id).ok_or(Status::NOT_FOUND)?;
        if (if provider { req.to } else { req.from }) != f.index {
            return Err(Status::REFUSED);
        }
        if provider && !req.claimed {
            return Err(Status::UNAVAILABLE);
        }
        Ok(req)
    }
}
impl Platform {
    fn directory(
        &self,
        f: &Active<'_>,
    ) -> Result<(std::sync::MutexGuard<'_, Directory>, i64), Status> {
        let now = f
            .context
            .try_borrow()
            .map_err(|_| Status::NO_CONTEXT)?
            .tick();
        let mut d = self.directory.lock().map_err(|_| Status::UNAVAILABLE)?;
        let live = |i: usize| !f.hooks.plugins()[i].disabled();
        d.services.retain(|_, (i, _)| live(*i));
        d.requests
            .retain(|_, r| r.expires > now && live(r.from) && live(r.to));
        Ok((d, now))
    }
    pub(super) fn plugin_count(&self, f: &Active<'_>) -> Result<u32, Status> {
        Ok(f.hooks.plugins().iter().filter(|p| !p.disabled()).count() as u32)
    }
    pub(super) fn plugin_id(&self, f: &Active<'_>, index: u32) -> Result<String, Status> {
        f.hooks
            .plugins()
            .iter()
            .filter(|p| !p.disabled())
            .nth(index as usize)
            .map(|p| p.id().to_owned())
            .ok_or(Status::NOT_FOUND)
    }
    pub(super) fn plugin_enabled(&self, f: &Active<'_>, plugin: &str) -> Result<bool, Status> {
        Ok(f.hooks
            .plugins()
            .iter()
            .any(|p| p.id() == plugin && !p.disabled()))
    }
    pub(super) fn register_service(
        &self,
        f: &Active<'_>,
        name: &str,
        version: u32,
    ) -> Result<(), Status> {
        check_name(name)?;
        if version == 0 {
            return Err(Status::INVALID);
        }
        let (mut d, _) = self.directory(f)?;
        if d.services.contains_key(name)
            || d.services.values().filter(|v| v.0 == f.index).count() >= 32
        {
            return Err(Status::REFUSED);
        }
        d.services.insert(name.to_owned(), (f.index, version));
        Ok(())
    }
    pub(super) fn unregister_service(&self, f: &Active<'_>, name: &str) -> Result<(), Status> {
        let (mut d, _) = self.directory(f)?;
        d.provider(f, name)?;
        d.services.remove(name);
        d.requests.retain(|_, r| r.service != name);
        Ok(())
    }
    pub(super) fn service_provider(&self, f: &Active<'_>, name: &str) -> Result<String, Status> {
        let (i, _) = self.directory(f)?.0.lookup(name)?;
        Ok(f.hooks.plugins()[i].id().to_owned())
    }
    pub(super) fn service_version(&self, f: &Active<'_>, name: &str) -> Result<u32, Status> {
        Ok(self.directory(f)?.0.lookup(name)?.1)
    }
    pub(super) fn service_request(
        &self,
        f: &Active<'_>,
        name: &str,
        version: u32,
        data: &str,
        ttl: u32,
    ) -> Result<u64, Status> {
        if !(1..=12000).contains(&ttl) || data.len() > 4096 {
            return Err(Status::INVALID);
        }
        let (mut d, now) = self.directory(f)?;
        let (to, actual) = d.lookup(name)?;
        if actual != version {
            return Err(crate::fail!(
                TOO_OLD,
                "{name} is version {actual}, not {version}"
            ));
        }
        if d.requests.len() >= 4096
            || d.requests.values().filter(|r| r.from == f.index).count() >= 256
        {
            return Err(Status::REFUSED);
        }
        let id = d.serial.checked_add(1).ok_or(Status::REFUSED)?;
        d.serial = id;
        d.requests.insert(
            id,
            Request {
                service: name.to_owned(),
                from: f.index,
                to,
                data: data.to_owned(),
                expires: now.saturating_add(ttl.into()),
                claimed: false,
                response: None,
            },
        );
        Ok(id)
    }
    pub(super) fn service_next(&self, f: &Active<'_>, name: &str) -> Result<u64, Status> {
        let (mut d, _) = self.directory(f)?;
        d.provider(f, name)?;
        let (&id, r) = d
            .requests
            .iter_mut()
            .find(|(_, r)| !r.claimed && r.service == name)
            .ok_or(Status::NOT_FOUND)?;
        r.claimed = true;
        Ok(id)
    }
    pub(super) fn service_sender(&self, f: &Active<'_>, id: u64) -> Result<String, Status> {
        let from = self.directory(f)?.0.request(f, id, true)?.from;
        Ok(f.hooks.plugins()[from].id().to_owned())
    }
    pub(super) fn service_payload(&self, f: &Active<'_>, id: u64) -> Result<String, Status> {
        Ok(self.directory(f)?.0.request(f, id, true)?.data.clone())
    }
    pub(super) fn service_reply(&self, f: &Active<'_>, id: u64, data: &str) -> Result<(), Status> {
        let (mut d, _) = self.directory(f)?;
        let r = d.request(f, id, true)?;
        if r.response.is_some() {
            return Err(Status::REFUSED);
        }
        r.response = Some(data.to_owned());
        Ok(())
    }
    pub(super) fn service_response(&self, f: &Active<'_>, id: u64) -> Result<String, Status> {
        self.directory(f)?
            .0
            .request(f, id, false)?
            .response
            .clone()
            .ok_or(Status::UNAVAILABLE)
    }
    pub(super) fn service_cancel(&self, f: &Active<'_>, id: u64) -> Result<(), Status> {
        let (mut d, _) = self.directory(f)?;
        d.request(f, id, false)?;
        d.requests.remove(&id);
        Ok(())
    }
    pub(super) fn service_pending(&self, f: &Active<'_>, name: &str) -> Result<u32, Status> {
        let (d, _) = self.directory(f)?;
        d.provider(f, name)?;
        Ok(d.requests
            .values()
            .filter(|r| !r.claimed && r.service == name)
            .count() as u32)
    }
}
