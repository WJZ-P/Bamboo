//! Native navigation, AI, world, visibility, messaging and economy.
use crate::{
    Api, Status, abi,
    context::{bytes, read, result},
};

impl Api {
    /// 测试可达性 / Can navigate to. 在当前岛执行有预算的路径搜索，不改变已有路线。
    pub fn can_navigate_to(
        self,
        entity: abi::Handle,
        point: abi::Location,
        reach: i32,
    ) -> Result<bool, Status> {
        let f = self.0.can_navigate_to.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, point, reach, out) }).map(|v| v != 0)
    }
    /// 开始寻路 / Navigate to. 返回节点数。失败保留旧路线，速度为移动速度倍率。
    pub fn navigate_to(
        self,
        entity: abi::Handle,
        point: abi::Location,
        speed: f64,
        reach: i32,
        timeout: u32,
    ) -> Result<u32, Status> {
        let f = self.0.navigate_to.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, point, speed, reach, timeout, out) })
    }
    /// 查看导航进度 / Navigation. 包含状态、终点、节点数、下一个节点、剩余刻数和速度。
    pub fn navigation(self, entity: abi::Handle) -> Result<abi::NavigationInfo, Status> {
        let f = self.0.navigation.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 读取路径节点 / Navigation node. 零起始下标，越界返回 NOT_FOUND。
    pub fn navigation_node(self, entity: abi::Handle, index: u32) -> Result<abi::BlockPos, Status> {
        let f = self.0.navigation_node.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, index, out) })
    }
    /// 停止插件导航 / Stop navigation. 放弃自己的路线，恢复原版决策。
    pub fn stop_navigation(self, entity: abi::Handle) -> Result<(), Status> {
        let f = self.0.stop_navigation.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 暂停插件导航 / Pause navigation. 保留节点，暂停计时和移动指令。
    pub fn pause_navigation(self, entity: abi::Handle) -> Result<(), Status> {
        let f = self.0.pause_navigation.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 恢复插件导航 / Resume navigation. 从自己的暂停位置继续。
    pub fn resume_navigation(self, entity: abi::Handle) -> Result<(), Status> {
        let f = self.0.resume_navigation.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 调整行进速度 / Set navigation speed. 无需重新规划。范围 0.05 到 4。
    pub fn set_navigation_speed(self, entity: abi::Handle, speed: f64) -> Result<(), Status> {
        let f = self.0.set_navigation_speed.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, speed) })
    }
    /// 设置返航点 / Set home. 按插件隔离，仅接受所属岛已加载的位置。
    pub fn set_home(self, entity: abi::Handle, point: abi::Location) -> Result<(), Status> {
        let f = self.0.set_home.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, point) })
    }
    /// 读取返航点 / Home. 未设置返回 NOT_FOUND。
    pub fn home(self, entity: abi::Handle) -> Result<abi::Location, Status> {
        let f = self.0.home.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 删除返航点 / Clear home. 不会取消已经出发的路线。
    pub fn clear_home(self, entity: abi::Handle) -> Result<(), Status> {
        let f = self.0.clear_home.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 发起返航 / Return home. 和 navigate_to 共用规划预算，返回节点数。
    pub fn return_home(
        self,
        entity: abi::Handle,
        speed: f64,
        reach: i32,
        timeout: u32,
    ) -> Result<u32, Status> {
        let f = self.0.return_home.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, speed, reach, timeout, out) })
    }
    /// 朝向坐标 / Look at. 交给原版视线控制器，按转头速度旋转。
    pub fn look_at(self, entity: abi::Handle, point: abi::Location) -> Result<(), Status> {
        let f = self.0.look_at.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, point) })
    }
    /// 请求跳跃 / Mob jump. 交给跳跃控制器，受地面、液体及物理状态影响。
    pub fn mob_jump(self, entity: abi::Handle) -> Result<(), Status> {
        let f = self.0.mob_jump.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 注册自定义 AI 目标 / Add goal. 最后一项是插件的 user 编号。获选时在 on_task 收到实体句柄和编号。
    pub fn add_goal(
        self,
        entity: abi::Handle,
        priority: u8,
        interval: u32,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.0.add_goal.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, priority, interval, self.task(user)) })
    }
    /// 读取自定义目标 / Goal. running 表示此刻在所有已启用目标中胜出。
    pub fn goal(self, entity: abi::Handle, user: u64) -> Result<abi::GoalInfo, Status> {
        let f = self.0.goal.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, user, out) })
    }
    /// 启停自定义目标 / Set goal enabled. 停用会让出优先权，保留登记。
    pub fn set_goal_enabled(
        self,
        entity: abi::Handle,
        user: u64,
        enabled: bool,
    ) -> Result<(), Status> {
        let f = self.0.set_goal_enabled.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, user, enabled.into()) })
    }
    /// 调整目标优先级 / Set goal priority. 数字越小越优先，同级按插件装载序和编号决定。
    pub fn set_goal_priority(
        self,
        entity: abi::Handle,
        user: u64,
        priority: u8,
    ) -> Result<(), Status> {
        let f = self.0.set_goal_priority.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, user, priority) })
    }
    /// 移除自定义目标 / Remove goal. 只移除本插件的目标，旧调度不会唤醒同号的新目标。
    pub fn remove_goal(self, entity: abi::Handle, user: u64) -> Result<(), Status> {
        let f = self.0.remove_goal.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, user) })
    }
    /// 统计本插件目标 / Goal count. 包括已暂停的目标。
    pub fn goal_count(self, entity: abi::Handle) -> Result<u32, Status> {
        let f = self.0.goal_count.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 清除本插件的目标 / Clear goals. 返回移除数，不影响其他插件的目标。
    pub fn clear_goals(self, entity: abi::Handle) -> Result<u32, Status> {
        let f = self.0.clear_goals.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 读取世界时钟 / World clock. 读取该维度默认时钟，时间和服务器游戏刻独立。
    pub fn world_clock(self, dim: abi::Handle) -> Result<abi::ClockInfo, Status> {
        let f = self.0.world_clock.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, out) })
    }
    /// 设置绝对时间 / Set world time. 由主控按提交顺序应用，发生跳变时发送 TimeJump。
    pub fn set_world_time(self, dim: abi::Handle, ticks: i64) -> Result<(), Status> {
        let f = self.0.set_world_time.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, ticks) })
    }
    /// 增减世界时间 / Add world time. 在主控当前时间上累加，最低为 0。
    pub fn add_world_time(self, dim: abi::Handle, ticks: i64) -> Result<(), Status> {
        let f = self.0.add_world_time.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, ticks) })
    }
    /// 设置时间流速 / Set clock rate. 每游戏刻推进 0 到 100 个时间刻。
    pub fn set_clock_rate(self, dim: abi::Handle, rate: f32) -> Result<(), Status> {
        let f = self.0.set_clock_rate.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, rate) })
    }
    /// 暂停或恢复时钟 / Set clock paused. 仅影响对应时钟，生物和玩家继续更新。
    pub fn set_clock_paused(self, dim: abi::Handle, paused: bool) -> Result<(), Status> {
        let f = self.0.set_clock_paused.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, paused.into()) })
    }
    /// 读取主世界天气 / World weather. 包含天气类型、剩余刻数和雨雷强度。
    pub fn world_weather(self, dim: abi::Handle) -> Result<abi::WeatherInfo, Status> {
        let f = self.0.world_weather.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, out) })
    }
    /// 修改天气 / Set weather. 主世界有效，使用 WEATHER_CLEAR、WEATHER_RAIN 或 WEATHER_THUNDER。
    pub fn set_weather(self, dim: abi::Handle, kind: u8, duration: i32) -> Result<(), Status> {
        let f = self.0.set_weather.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, kind, duration) })
    }
    /// 读取世界边界 / World border. 读取中心、大小、过渡、伤害和警告参数。
    pub fn world_border(self, dim: abi::Handle) -> Result<abi::BorderInfo, Status> {
        let f = self.0.world_border.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, out) })
    }
    /// 移动边界中心 / Set border center. 两轴绝对值最大 29999984。
    pub fn set_border_center(self, dim: abi::Handle, x: f64, z: f64) -> Result<(), Status> {
        let f = self.0.set_border_center.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, x, z) })
    }
    /// 调整边界直径 / Set border size. 过渡时间以刻计，0 立即完成。
    pub fn set_border_size(self, dim: abi::Handle, size: f64, ticks: i32) -> Result<(), Status> {
        let f = self.0.set_border_size.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, size, ticks) })
    }
    /// 设置越界伤害 / Set border damage. 分别为每格伤害与安全缓冲距离。
    pub fn set_border_damage(
        self,
        dim: abi::Handle,
        damage: f64,
        buffer: f64,
    ) -> Result<(), Status> {
        let f = self.0.set_border_damage.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, damage, buffer) })
    }
    /// 设置边界警告 / Set border warning. 分别为距离和预警时间。
    pub fn set_border_warning(
        self,
        dim: abi::Handle,
        blocks: i32,
        seconds: i32,
    ) -> Result<(), Status> {
        let f = self.0.set_border_warning.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, blocks, seconds) })
    }
    /// 对单名玩家隐藏目标 / Hide from. 目标为玩家或非玩家实体，下一次追踪同步时移除。
    pub fn hide_from(self, viewer: abi::Handle, target: abi::DataTarget) -> Result<(), Status> {
        let f = self.0.hide_from.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(viewer, target) })
    }
    /// 撤销本插件的隐藏 / Show to. 仅撤销自己的标记，保持其他插件的隐藏规则。
    pub fn show_to(self, viewer: abi::Handle, target: abi::DataTarget) -> Result<(), Status> {
        let f = self.0.show_to.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(viewer, target) })
    }
    /// 查询合并的隐藏状态 / Is hidden from. 只查插件规则，距离、旁观和区块条件仍由游戏决定。
    pub fn is_hidden_from(
        self,
        viewer: abi::Handle,
        target: abi::DataTarget,
    ) -> Result<bool, Status> {
        let f = self.0.is_hidden_from.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(viewer, target, out) }).map(|v| v != 0)
    }
    /// 查询自身隐藏标记 / Is hidden by me. 只查询本插件对该观察者的规则。
    pub fn is_hidden_by_me(
        self,
        viewer: abi::Handle,
        target: abi::DataTarget,
    ) -> Result<bool, Status> {
        let f = self.0.is_hidden_by_me.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(viewer, target, out) }).map(|v| v != 0)
    }
    /// 统计本插件隐藏目标 / Hidden count. 包含暂时离开观察范围的 UUID。
    pub fn hidden_count(self, viewer: abi::Handle) -> Result<u32, Status> {
        let f = self.0.hidden_count.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(viewer, out) })
    }
    /// 还原本插件隐藏的目标 / Clear hidden. 返回清除的规则数。
    pub fn clear_hidden(self, viewer: abi::Handle) -> Result<u32, Status> {
        let f = self.0.clear_hidden.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(viewer, out) })
    }
    /// 查询启用插件数 / Plugin count. 按当前宿主实例计数。
    pub fn plugin_count(self) -> Result<u32, Status> {
        let f = self.0.plugin_count.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 按序读取插件标识 / Plugin id. 从 0 开始，只列出启用的插件。
    pub fn plugin_id(self, index: u32) -> Result<String, Status> {
        let f = self.0.plugin_id.ok_or(Status::TOO_OLD)?;
        String::from_utf8(bytes(|out| unsafe { f(index, out) })?).map_err(|_| Status::INVALID)
    }
    /// 检查插件在线状态 / Plugin enabled. 不含已停用的插件。
    pub fn plugin_enabled(self, plugin: &str) -> Result<bool, Status> {
        let f = self.0.plugin_enabled.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(plugin), out) }).map(|v| v != 0)
    }
    /// 发布版本化服务 / Register service. 服务名全局唯一，版本必须大于 0。
    pub fn register_service(self, name: &str, version: u32) -> Result<(), Status> {
        let f = self.0.register_service.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(name), version) })
    }
    /// 注销服务 / Unregister service. 仅提供者可操作，清理未完成请求。
    pub fn unregister_service(self, name: &str) -> Result<(), Status> {
        let f = self.0.unregister_service.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(name)) })
    }
    /// 发现服务提供者 / Service provider. 返回启用中的插件 ID。
    pub fn service_provider(self, name: &str) -> Result<String, Status> {
        let f = self.0.service_provider.ok_or(Status::TOO_OLD)?;
        String::from_utf8(bytes(|out| unsafe { f(abi::Str::borrowed(name), out) })?)
            .map_err(|_| Status::INVALID)
    }
    /// 读取服务版本 / Service version. 可用于发送请求前的能力协商。
    pub fn service_version(self, name: &str) -> Result<u32, Status> {
        let f = self.0.service_version.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), out) })
    }
    /// 发送异步请求 / Service request. 版本必须匹配，返回请求号。ttl 单位为游戏刻。
    pub fn service_request(
        self,
        name: &str,
        version: u32,
        data: &str,
        ttl: u32,
    ) -> Result<u64, Status> {
        let f = self.0.service_request.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe {
            f(
                abi::Str::borrowed(name),
                version,
                abi::Str::borrowed(data),
                ttl,
                out,
            )
        })
    }
    /// 读取下一条待处理编号 / Service next. 提供者按序领取，空队列返回 NOT_FOUND。
    pub fn service_next(self, name: &str) -> Result<u64, Status> {
        let f = self.0.service_next.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), out) })
    }
    /// 查询调用方 / Service sender. 仅提供者可读，身份由宿主确定。
    pub fn service_sender(self, request: u64) -> Result<String, Status> {
        let f = self.0.service_sender.ok_or(Status::TOO_OLD)?;
        String::from_utf8(bytes(|out| unsafe { f(request, out) })?).map_err(|_| Status::INVALID)
    }
    /// 读取请求内容 / Service payload. 仅提供者可读，消息为 UTF-8。
    pub fn service_payload(self, request: u64) -> Result<String, Status> {
        let f = self.0.service_payload.ok_or(Status::TOO_OLD)?;
        String::from_utf8(bytes(|out| unsafe { f(request, out) })?).map_err(|_| Status::INVALID)
    }
    /// 提交答复 / Service reply. 同一请求仅可答复一次。
    pub fn service_reply(self, request: u64, data: &str) -> Result<(), Status> {
        let f = self.0.service_reply.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(request, abi::Str::borrowed(data)) })
    }
    /// 读取答复 / Service response. 仅调用方可读，未完成返回 UNAVAILABLE，读完后用 service_cancel 释放。
    pub fn service_response(self, request: u64) -> Result<String, Status> {
        let f = self.0.service_response.ok_or(Status::TOO_OLD)?;
        String::from_utf8(bytes(|out| unsafe { f(request, out) })?).map_err(|_| Status::INVALID)
    }
    /// 取消或释放请求 / Service cancel. 只有调用方可以删除，超时后自动清理。
    pub fn service_cancel(self, request: u64) -> Result<(), Status> {
        let f = self.0.service_cancel.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(request) })
    }
    /// 查询排队数 / Service pending. 提供者可查未领取请求数。
    pub fn service_pending(self, name: &str) -> Result<u32, Status> {
        let f = self.0.service_pending.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), out) })
    }
    /// 打开或创建货币 / Open currency. 提供者独占写权限，恢复已提交交易。精度为 0 到 9。
    pub fn open_currency(self, name: &str, decimals: u8) -> Result<(), Status> {
        let f = self.0.open_currency.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(name), decimals) })
    }
    /// 查询货币提供者 / Currency provider. 返回管理该货币的插件 ID。
    pub fn currency_provider(self, name: &str) -> Result<String, Status> {
        let f = self.0.currency_provider.ok_or(Status::TOO_OLD)?;
        String::from_utf8(bytes(|out| unsafe { f(abi::Str::borrowed(name), out) })?)
            .map_err(|_| Status::INVALID)
    }
    /// 读取货币精度 / Currency decimals. 所有金额均以最小整数单位表示。
    pub fn currency_decimals(self, name: &str) -> Result<u8, Status> {
        let f = self.0.currency_decimals.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), out) })
    }
    /// 查询账户 / Account. 只读，未开户返回零余额和版本 0。
    pub fn account(self, name: &str, player: abi::Uuid) -> Result<abi::AccountInfo, Status> {
        let f = self.0.account.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), player, out) })
    }
    /// 查询余额 / Balance. 离线玩家也可按 UUID 查询。
    pub fn balance(self, name: &str, player: abi::Uuid) -> Result<i64, Status> {
        let f = self.0.balance.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), player, out) })
    }
    /// 检查余额 / Can afford. 只作提示，扣款仍在提交时检查。
    pub fn can_afford(self, name: &str, player: abi::Uuid, amount: i64) -> Result<bool, Status> {
        let f = self.0.can_afford.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), player, amount, out) }).map(|v| v != 0)
    }
    /// 入账 / Deposit. 返回交易序号，重复使用相同请求号和参数不会重复入账。
    pub fn deposit(
        self,
        name: &str,
        player: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        let f = self.0.deposit.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), player, amount, reference, out) })
    }
    /// 扣款 / Withdraw. 余额不足拒绝，失败不占用请求号。
    pub fn withdraw(
        self,
        name: &str,
        player: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        let f = self.0.withdraw.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), player, amount, reference, out) })
    }
    /// 转账 / Transfer. 单笔同时修改双方，拒绝自转、负余额和溢出。
    pub fn transfer(
        self,
        name: &str,
        from: abi::Uuid,
        to: abi::Uuid,
        amount: i64,
        reference: u64,
    ) -> Result<u64, Status> {
        let f = self.0.transfer.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), from, to, amount, reference, out) })
    }
    /// 按请求号核对交易 / Transaction id. 仅提供者可读，返回已提交的交易序号。
    pub fn transaction_id(self, name: &str, reference: u64) -> Result<u64, Status> {
        let f = self.0.transaction_id.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), reference, out) })
    }
    /// 统计账户数 / Currency accounts. 统计该货币发生过交易的 UUID 数。
    pub fn currency_accounts(self, name: &str) -> Result<u32, Status> {
        let f = self.0.currency_accounts.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), out) })
    }
    /// 读取流通总额 / Currency supply. 返回所有账户余额之和，转账不会改变总额。
    pub fn currency_supply(self, name: &str) -> Result<i64, Status> {
        let f = self.0.currency_supply.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(name), out) })
    }
}
