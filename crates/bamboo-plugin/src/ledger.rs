//! 1.4 的共享货币、富豪榜、等落盘，和插件之间直接调用。
//! 1.4 shared currencies, rankings, waiting for the disk, and direct calls between plugins.
use crate::{
    Api, Status, abi,
    context::{name, result},
};

impl Api {
    /// 准许别的插件记这种货币的账，`*` 是全部；只有开货币的插件能给，只管这一次运行。它的请求号
    /// 和你的互不相干。更顺手的写法见 [`Currency`](crate::Currency)。
    ///
    /// Let another plugin post to this currency, `*` for all; only its provider may, and it lasts for
    /// this run. Its references are separate from yours. See [`Currency`](crate::Currency) for a
    /// friendlier way.
    pub fn share_currency(self, currency: &str, plugin: &str) -> Result<(), Status> {
        let f = self.0.share_currency.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(currency), abi::Str::borrowed(plugin)) })
    }
    /// 余额从多到少，跳过前 `offset` 名，取 `limit` 名，一次最多 1024。
    /// Accounts by descending balance, skipping `offset` and returning up to `limit`, at most 1024.
    pub fn currency_top(
        self,
        currency: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<abi::AccountRow>, Status> {
        let f = self.0.currency_top.ok_or(Status::TOO_OLD)?;
        let mut out = vec![abi::AccountRow::default(); limit.min(1024) as usize];
        let mut count = 0;
        let capacity = out.len() as u32;
        let status = unsafe {
            f(
                abi::Str::borrowed(currency),
                offset,
                out.as_mut_ptr(),
                capacity,
                &mut count,
            )
        };
        result(status)?;
        out.truncate(count as usize);
        Ok(out)
    }
    /// 等到这种货币的账已经写进磁盘，只在 `run_async` 的任务里。
    /// Wait until the currency's ledger is on disk, inside a `run_async` task only.
    pub fn sync_currency(self, currency: &str) -> Result<(), Status> {
        let f = self.0.sync_currency.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(currency)) })
    }
    /// 发布一个别的插件能直接调的服务，每次调用来一次 `on_service_call`。`on_load` 里和以后都行。
    /// 自己再发布一次就换成新的，`unregister_service` 撤掉。
    ///
    /// Publish a service other plugins call directly; each call runs `on_service_call`. Works during
    /// `on_load` and later. Publishing again replaces your own offer, `unregister_service` withdraws it.
    pub fn provide_call(self, service: &str, version: u32, user: u64) -> Result<(), Status> {
        let f = self.0.provide_call.ok_or(Status::TOO_OLD)?;
        let call = Some(self.1.service);
        result(unsafe { f(abi::Str::borrowed(service), version, call, user) })
    }
    /// 直接调别的插件的服务，当场拿到回信。对方在你的线程上、用你手里的岛执行；它出错只算这一次
    /// 没做成。
    ///
    /// Call another plugin's service and get the answer right away. It runs on your thread with
    /// your island; its failure only fails this call.
    pub fn call_service(
        self,
        service: &str,
        version: u32,
        request: &str,
    ) -> Result<String, Status> {
        let f = self.0.call_service.ok_or(Status::TOO_OLD)?;
        let (service, request) = (abi::Str::borrowed(service), abi::Str::borrowed(request));
        name(|out| unsafe { f(service, version, request, out) })
    }
}
