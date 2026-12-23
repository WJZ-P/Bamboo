macro_rules! records {
    () => {
        number!(/// ABI 主版本 / ABI major version.
            ABI_MAJOR: u16 = 1);
        number!(/// 所需的最低宿主小版本 / Minimum host minor version.
            ABI_MINOR: u16 = 4);
        status!(OK = 0, PANICKED = 1, NO_CONTEXT = 2, NOT_OWNED = 3, NOT_FOUND = 4, INVALID = 5, TOO_OLD = 6, UNAVAILABLE = 7, REFUSED = 8, TOO_SMALL = 9, BUSY = 10, GONE = 11);
        alias!(/// 本次运行有效的对象或注册项 / Object or registry handle for this run.
            Handle = u64);
        record!(/// 借用的 UTF-8 字符串 / Borrowed UTF-8 string.
            Str {
                /// 首字节地址 / First byte.
                ptr: *const u8,
                /// 字节数 / Length in bytes.
                len: usize,
            });
        record!(/// 借用的字节串 / Borrowed bytes.
            Bytes {
                /// 首字节地址 / First byte.
                ptr: *const u8,
                /// 字节数 / Length in bytes.
                len: usize,
            });
        record!(/// 事件公共前缀 / Common event prefix.
            EventHeader {
                /// 整个事件的大小 / Size of the complete event.
                size: u32,
                /// 事件种类 / Event kind.
                kind: u16,
                /// 可变的事件标志 / Mutable event flags.
                flags: u16,
            });
        number!(/// 事件种类 / Event kind.
            PLAYER_JOIN: u16 = 0);
        number!(/// 事件种类 / Event kind.
            PLAYER_QUIT: u16 = 1);
        number!(/// 事件种类 / Event kind.
            PLAYER_CHAT: u16 = 2);
        number!(/// 事件种类 / Event kind.
            PLAYER_COMMAND: u16 = 3);
        number!(/// 事件种类 / Event kind.
            BLOCK_BREAK: u16 = 4);
        number!(/// 事件种类 / Event kind.
            BLOCK_PLACE: u16 = 5);
        number!(/// 事件标志 / Event flag.
            CANCELLED: u16 = 1);
        number!(/// 监听标志 / Listener flag.
            IGNORE_CANCELLED: u8 = 1);
        number!(/// 监听优先级 / Listener priority.
            LOWEST: u8 = 0);
        number!(/// 监听优先级 / Listener priority.
            LOW: u8 = 1);
        number!(/// 监听优先级 / Listener priority.
            NORMAL: u8 = 2);
        number!(/// 监听优先级 / Listener priority.
            HIGH: u8 = 3);
        number!(/// 监听优先级 / Listener priority.
            HIGHEST: u8 = 4);
        number!(/// 监听优先级 / Listener priority.
            MONITOR: u8 = 5);
        number!(/// 日志级别 / Log level.
            LOG_ERROR: u8 = 0);
        number!(/// 日志级别 / Log level.
            LOG_WARN: u8 = 1);
        number!(/// 日志级别 / Log level.
            LOG_INFO: u8 = 2);
        number!(/// 日志级别 / Log level.
            LOG_DEBUG: u8 = 3);
        number!(/// 日志级别 / Log level.
            LOG_TRACE: u8 = 4);
        record!(/// 方块坐标 / Block coordinates.
            BlockPos {
                /// X.
                x: i32,
                /// Y.
                y: i32,
                /// Z.
                z: i32,
            });
        record!(/// 玩家进服 / Player joined.
            PlayerJoin {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 发起玩家 / Acting player.
                player: Handle,
            });
        record!(/// 玩家离开 / Player leaving.
            PlayerQuit {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 发起玩家 / Acting player.
                player: Handle,
            });
        record!(/// 聊天 / Player chat.
            PlayerChat {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 发起玩家 / Acting player.
                player: Handle,
                /// 只读正文 / Read-only message body.
                text: Str,
            });
        record!(/// 命令预处理 / Player command before parsing.
            PlayerCommand {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 发起玩家 / Acting player.
                player: Handle,
                /// 命令正文，不含斜杠 / Command without the leading slash.
                text: Str,
            });
        record!(/// 方块破坏 / Block about to break.
            BlockBreak {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 发起玩家 / Acting player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际修改的位置 / Position being changed.
                pos: BlockPos,
                /// 原方块状态 / Previous block state.
                previous: Handle,
            });
        record!(/// 方块放置 / Block about to be placed.
            BlockPlace {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 发起玩家 / Acting player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际修改的位置 / Position being changed.
                pos: BlockPos,
                /// 原方块状态 / Previous block state.
                previous: Handle,
                /// 待放置状态 / Proposed block state.
                placed: Handle,
            });
        record!(/// 维度和精确坐标 / Location.
            Location {
                /// 维度 / Dimension.
                dimension: Handle,
                /// 横坐标 / X.
                x: f64,
                /// 高度 / Y.
                y: f64,
                /// 纵坐标 / Z.
                z: f64,
            });
        record!(/// 玩家 UUID，按网络字节序拆成两个数。 / Player UUID as two big-endian words.
            Uuid {
                /// 高位 / High word.
                high: u64,
                /// 低位 / Low word.
                low: u64,
            });
        record!(/// 数据归属。位置对象使用维度句柄和坐标；区块使用区块 X/Z。 / Owner or dimension with block or chunk coordinates.
            DataTarget {
                /// 对象或维度句柄 / Object or dimension handle.
                owner: Handle,
                /// 区块或方块坐标 / Chunk or block position.
                pos: BlockPos,
                /// 对象种类 / Target kind.
                kind: u8,
            });
        number!(/// 装桶 / BucketFill.
            BUCKET_FILL: u16 = 6);
        record!(/// 装桶 / Bucket Fill.
            BucketFill {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际方块坐标 / Pos.
                pos: BlockPos,
                /// 原值 / Previous.
                previous: Handle,
                /// 拟写值 / Proposed.
                proposed: Handle,
                /// 物品编号 / Item.
                item: i32,
                /// 手，主手为零 / Hand.
                hand: u8,
            });
        number!(/// 倒桶 / BucketEmpty.
            BUCKET_EMPTY: u16 = 7);
        record!(/// 倒桶 / Bucket Empty.
            BucketEmpty {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际方块坐标 / Pos.
                pos: BlockPos,
                /// 原值 / Previous.
                previous: Handle,
                /// 拟写值 / Proposed.
                proposed: Handle,
                /// 物品编号 / Item.
                item: i32,
                /// 手，主手为零 / Hand.
                hand: u8,
            });
        number!(/// 对方块交互 / UseBlock.
            USE_BLOCK: u16 = 8);
        record!(/// 对方块交互 / Use Block.
            UseBlock {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际方块坐标 / Pos.
                pos: BlockPos,
                /// 面序号 / Face.
                face: u8,
                /// 手，主手为零 / Hand.
                hand: u8,
                /// 物品编号 / Item.
                item: i32,
            });
        number!(/// 对空气交互 / UseAir.
            USE_AIR: u16 = 9);
        record!(/// 对空气交互 / Use Air.
            UseAir {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际方块坐标 / Pos.
                pos: BlockPos,
                /// 手，主手为零 / Hand.
                hand: u8,
                /// 物品编号 / Item.
                item: i32,
            });
        number!(/// 对实体交互 / UseEntity.
            USE_ENTITY: u16 = 10);
        record!(/// 对实体交互 / Use Entity.
            UseEntity {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际方块坐标 / Pos.
                pos: BlockPos,
                /// 实体网络编号 / Entity.
                entity: i32,
                /// 手，主手为零 / Hand.
                hand: u8,
                /// 物品编号 / Item.
                item: i32,
                /// 点的是玩家还是实体；老字段 entity 对玩家也是网络编号 / Whether a player or an entity was clicked.
                target: DataTarget,
            });
        number!(/// 修改告示牌 / SignEdit.
            SIGN_EDIT: u16 = 11);
        record!(/// 修改告示牌 / Sign Edit.
            SignEdit {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际方块坐标 / Pos.
                pos: BlockPos,
                /// 背面为零，正面为一 / Back is zero and front is one.
                side: u8,
                /// 第一行 / First.
                first: Str,
                /// 第二行 / Second.
                second: Str,
                /// 第三行 / Third.
                third: Str,
                /// 第四行 / Fourth.
                fourth: Str,
            });
        number!(/// 跨方块移动 / MoveBlock.
            MOVE_BLOCK: u16 = 12);
        record!(/// 跨方块移动 / Move Block.
            MoveBlock {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 出发位置 / From.
                from: Location,
                /// 目标位置 / To.
                to: Location,
            });
        number!(/// 跨区块移动 / MoveChunk.
            MOVE_CHUNK: u16 = 13);
        record!(/// 跨区块移动 / Move Chunk.
            MoveChunk {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 出发位置 / From.
                from: Location,
                /// 目标位置 / To.
                to: Location,
            });
        number!(/// 玩家传送 / PlayerTeleport.
            PLAYER_TELEPORT: u16 = 14);
        record!(/// 玩家传送 / Player Teleport.
            PlayerTeleport {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 出发位置 / From.
                from: Location,
                /// 目标位置 / To.
                to: Location,
                /// TELEPORT_BY_* / TELEPORT_BY_*.
                cause: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        number!(/// 换维度 / ChangeDimension.
            CHANGE_DIMENSION: u16 = 15);
        record!(/// 换维度 / Change Dimension.
            ChangeDimension {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 出发位置 / From.
                from: Location,
                /// 目标位置 / To.
                to: Location,
            });
        number!(/// 玩家重生 / PlayerRespawn.
            PLAYER_RESPAWN: u16 = 16);
        record!(/// 玩家重生 / Player Respawn.
            PlayerRespawn {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 位置 / Location.
                location: Location,
            });
        number!(/// 切换游戏模式 / ChangeGameMode.
            CHANGE_GAME_MODE: u16 = 17);
        record!(/// 切换游戏模式 / Change Game Mode.
            ChangeGameMode {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 原值 / Previous.
                previous: u8,
                /// 拟写值 / Proposed.
                proposed: u8,
            });
        number!(/// 玩家死亡 / PlayerDeath.
            PLAYER_DEATH: u16 = 18);
        record!(/// 玩家死亡 / Player Death.
            PlayerDeath {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 伤害类型编号 / Damage type.
                damage_type: i32,
                /// 造成者或零 / Causing entity or zero.
                attacker: Handle,
                /// 造成者的 UUID，未知为零 / Causing UUID or zero.
                attacker_uuid: Uuid,
            });
        number!(/// 玩家受伤 / PlayerHurt.
            PLAYER_HURT: u16 = 19);
        record!(/// 玩家受伤 / Player Hurt.
            PlayerHurt {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 伤害类型编号 / Damage type.
                damage_type: i32,
                /// 伤害量 / Amount.
                amount: f32,
            });
        number!(/// 饥饿变化 / FoodChange.
            FOOD_CHANGE: u16 = 20);
        record!(/// 饥饿变化 / Food Change.
            FoodChange {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 原值 / Previous.
                previous: i32,
                /// 拟写值 / Proposed.
                proposed: i32,
                /// 原饱和度 / Previous saturation.
                previous_saturation: f32,
                /// 拟写饱和度 / Proposed saturation.
                saturation: f32,
            });
        number!(/// 经验变化 / ExperienceChange.
            EXPERIENCE_CHANGE: u16 = 21);
        record!(/// 经验变化 / Experience Change.
            ExperienceChange {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 原等级 / Old level.
                old_level: i32,
                /// 原等级内进度 / Old progress.
                old_progress: f32,
                /// 等级 / Level.
                level: i32,
                /// 等级内进度 / Progress.
                progress: f32,
                /// 原累计经验 / Previous total.
                old_total: i32,
                /// 拟写累计经验 / Proposed total.
                total: i32,
            });
        number!(/// 点击物品栏 / InventoryClick.
            INVENTORY_CLICK: u16 = 22);
        record!(/// 点击物品栏 / Inventory Click.
            InventoryClick {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 窗口编号 / Container.
                container: i32,
                /// 菜单格索引 / Slot.
                slot: i32,
                /// 按钮 / Button.
                button: i32,
                /// 点击类型 / Input.
                input: i32,
            });
        number!(/// 打开容器 / ContainerOpen.
            CONTAINER_OPEN: u16 = 23);
        record!(/// 打开容器 / Container Open.
            ContainerOpen {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 菜单类型 / Menu type.
                menu_type: i32,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 方块容器的位置 / Position of a block container.
                pos: BlockPos,
                /// 窗口编号 / Container.
                container: i32,
                /// 实体容器或零 / Entity container or zero.
                entity: Handle,
            });
        number!(/// 关闭容器 / ContainerClose.
            CONTAINER_CLOSE: u16 = 24);
        record!(/// 关闭容器 / Container Close.
            ContainerClose {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 窗口编号 / Container.
                container: i32,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 方块容器的位置 / Position of a block container.
                pos: BlockPos,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 实体容器或零 / Entity container or zero.
                entity: Handle,
            });
        number!(/// 丢物品 / ItemDrop.
            ITEM_DROP: u16 = 25);
        record!(/// 丢物品 / Item Drop.
            ItemDrop {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 物品编号 / Item.
                item: i32,
                /// 物品数 / Count.
                count: i32,
            });
        number!(/// 捡物品 / ItemPickup.
            ITEM_PICKUP: u16 = 26);
        record!(/// 捡物品 / Item Pickup.
            ItemPickup {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 发起玩家 / Player.
                player: Handle,
                /// 实体网络编号 / Entity.
                entity: i32,
                /// 物品编号 / Item.
                item: i32,
                /// 物品数 / Count.
                count: i32,
            });
        callback!(/// 原生监听入口，user 是插件自己的不透明值 / Listener with an opaque plugin cookie.
            ListenerFn(event: *mut EventHeader, user: u64) -> Status);
        callback!(/// 在当前回调的插件名下写日志 / Log under the active plugin's target.
            LogFn(level: u8, text: Str) -> Status);
        callback!(/// 只能从 on_load 登记 / Register during on_load only.
            ListenFn(kind: u16, priority: u8, flags: u8, call: Option<ListenerFn>, user: u64) -> Status);
        record!(/// 当前事件的实体身份和位置。 / Subject at the event boundary.
            EntitySubject {
                /// 运行时句柄 / Runtime handle.
                entity: Handle,
                /// 持久身份 / Persistent identity.
                uuid: Uuid,
                /// 实体类型 / Entity type.
                entity_type: i32,
                /// 事件发生的位置 / Location.
                location: Location,
            });
        number!(/// 实体生成 / EntitySpawn.
            ENTITY_SPAWN: u16 = 27);
        record!(/// 实体生成 / EntitySpawn.
            EntitySpawn {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 相关玩家，零表示无 / Associated player, zero if absent.
                player: Handle,
                /// 主体 / Subject.
                subject: EntitySubject,
                /// 原因编号 / Reason.
                reason: u8,
            });
        number!(/// 实体移除 / EntityRemove.
            ENTITY_REMOVE: u16 = 28);
        record!(/// 实体移除 / EntityRemove.
            EntityRemove {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 相关玩家，零表示无 / Associated player, zero if absent.
                player: Handle,
                /// 主体 / Subject.
                subject: EntitySubject,
                /// 原因编号 / Reason.
                reason: u8,
            });
        number!(/// 实体受伤 / EntityHurt.
            ENTITY_HURT: u16 = 29);
        record!(/// 实体受伤 / EntityHurt.
            EntityHurt {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 相关玩家，零表示无 / Associated player, zero if absent.
                player: Handle,
                /// 主体 / Subject.
                subject: EntitySubject,
                /// 伤害类型 / Damage type.
                damage_type: i32,
                /// 原始伤害 / Damage before mitigation.
                amount: f32,
                /// 来源实体句柄 / Causing entity handle.
                attacker: Handle,
                /// 来源的持久身份，未知时为零 / Causing UUID, zero when unknown.
                attacker_uuid: Uuid,
            });
        number!(/// 实体死亡 / EntityDeath.
            ENTITY_DEATH: u16 = 30);
        record!(/// 实体死亡 / EntityDeath.
            EntityDeath {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 相关玩家，零表示无 / Associated player, zero if absent.
                player: Handle,
                /// 主体 / Subject.
                subject: EntitySubject,
                /// 伤害类型 / Damage type.
                damage_type: i32,
                /// 来源实体句柄 / Causing entity handle.
                attacker: Handle,
                /// 来源的持久身份，未知时为零 / Causing UUID, zero when unknown.
                attacker_uuid: Uuid,
            });
        number!(/// 玩家攻击实体 / PlayerAttackEntity.
            PLAYER_ATTACK_ENTITY: u16 = 31);
        record!(/// 玩家攻击实体 / PlayerAttackEntity.
            PlayerAttackEntity {
                /// 事件前缀 / Header.
                header: EventHeader,
                /// 相关玩家，零表示无 / Associated player, zero if absent.
                player: Handle,
                /// 主体 / Subject.
                subject: EntitySubject,
            });
        number!(/// 生成原因 / spawn reason.
            SPAWN_OTHER: u8 = 0);
        number!(/// 生成原因 / spawn reason.
            SPAWN_NATURAL: u8 = 1);
        number!(/// 生成原因 / spawn reason.
            SPAWN_SPAWNER: u8 = 2);
        number!(/// 生成原因 / spawn reason.
            SPAWN_BREEDING: u8 = 3);
        number!(/// 生成原因 / spawn reason.
            SPAWN_SPAWN_EGG: u8 = 4);
        number!(/// 生成原因 / spawn reason.
            SPAWN_CONVERSION: u8 = 5);
        number!(/// 生成原因 / spawn reason.
            SPAWN_SUMMON: u8 = 6);
        number!(/// 生成原因 / spawn reason.
            SPAWN_COMMAND: u8 = 7);
        number!(/// 生成原因 / spawn reason.
            SPAWN_DROP: u8 = 8);
        number!(/// 生成原因 / spawn reason.
            SPAWN_PROJECTILE: u8 = 9);
        number!(/// 移除原因 / remove reason.
            REMOVE_OTHER: u8 = 0);
        number!(/// 移除原因 / remove reason.
            REMOVE_DEATH: u8 = 1);
        number!(/// 移除原因 / remove reason.
            REMOVE_DESPAWN: u8 = 2);
        number!(/// 移除原因 / remove reason.
            REMOVE_BUCKET: u8 = 3);
        number!(/// 移除原因 / remove reason.
            REMOVE_MERGE: u8 = 4);
        number!(/// 移除原因 / remove reason.
            REMOVE_CONVERSION: u8 = 5);
        number!(/// 移除原因 / remove reason.
            REMOVE_COMMAND: u8 = 6);
        record!(/// 回调时的玩家状态。 / Player state during this call.
            PlayerInfo {
                /// 玩家 UUID / Player UUID.
                uuid: Uuid,
                /// 维度 / Dimension.
                dimension: Handle,
                /// X.
                x: f64,
                /// Y.
                y: f64,
                /// Z.
                z: f64,
                /// 游戏模式 / Game mode.
                game_mode: u8,
            });
        record!(/// 调用方持有输出缓冲区。len 总是返回所需字节数。 / Caller-owned byte buffer; len receives the required byte count.
            TextBuffer {
                /// 可写地址 / Writable output.
                ptr: *mut u8,
                /// 容量 / Capacity.
                capacity: usize,
                /// 写出长度 / Required length.
                len: usize,
            });
        callback!(/// 执行命令 / Execute a command.
            CommandFn(sender: Handle, arguments: Str, user: u64) -> Status);
        callback!(/// 执行或退役任务 / Run or retire a task.
            TaskFn(player: Handle, user: u64) -> Status);
        record!(/// 回调与插件自有编号。 / Task callbacks and opaque plugin cookie.
            Task {
                /// 执行 / Run.
                call: Option<TaskFn>,
                /// 目标消失 / Target retired.
                retired: Option<TaskFn>,
                /// 不透明编号 / Cookie.
                user: u64,
            });
        callback!(/// 登记根命令 / Register a literal command root.
            RegisterCommandFn(name: Str, level: u8, call: Option<CommandFn>, user: u64) -> Status);
        callback!(/// 读取玩家 / Read player state.
            PlayerInfoFn(player: Handle, out: *mut PlayerInfo) -> Status);
        callback!(/// 读取玩家名 / Read player name.
            PlayerNameFn(player: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 系统消息，零句柄广播 / System message; zero broadcasts.
            MessageFn(player: Handle, text: Str, json: u8) -> Status);
        callback!(/// 读取方块 / Read block state.
            BlockReadFn(dim: Handle, pos: BlockPos, out: *mut Handle) -> Status);
        callback!(/// 写方块 / Set block state.
            BlockWriteFn(dim: Handle, pos: BlockPos, state: Handle) -> Status);
        callback!(/// 查默认方块状态 / Resolve default block state.
            BlockFindFn(name: Str, out: *mut Handle) -> Status);
        callback!(/// 查注册名 / Look up block name.
            BlockNameFn(state: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 读全局游戏刻 / Read global game tick.
            TickFn(out: *mut i64) -> Status);
        callback!(/// 主控任务 / Schedule on the master.
            RunGlobalFn(delay: u32, task: Task) -> Status);
        callback!(/// 按区块调度 / Schedule at a chunk.
            RunAtFn(dim: Handle, chunk_x: i32, chunk_z: i32, delay: u32, task: Task) -> Status);
        callback!(/// 跟随玩家调度 / Schedule on a player.
            RunOnPlayerFn(uuid: Uuid, delay: u32, task: Task) -> Status);
        record!(/// 饥饿状态 / Food and saturation.
            Food {
                /// 饥饿值 / Food level.
                level: i32,
                /// 饱和度 / Saturation.
                saturation: f32,
            });
        record!(/// 玩家经验 / Player experience.
            Experience {
                /// 等级 / Level.
                level: i32,
                /// 累计点数 / Total points.
                total: i32,
                /// 等级内进度 / Fraction of level.
                progress: f32,
            });
        record!(/// 效果实例 / Active status effect.
            MobEffect {
                /// 效果注册编号 / Effect registry ID.
                id: i32,
                /// 持续刻数，-1 表示无限 / Ticks, or -1 for infinite.
                duration: i32,
                /// 零起算等级 / Zero-based amplifier.
                amplifier: u8,
                /// 环境效果 / Ambient flag.
                ambient: u8,
                /// 显示粒子 / Show particles.
                particles: u8,
                /// 显示图标 / Show icon.
                icon: u8,
            });
        record!(/// 物品概要 / Item stack summary.
            Item {
                /// 注册编号 / Registry ID.
                id: i32,
                /// 堆叠数 / Stack count.
                count: i32,
            });
        callback!(/// 生命值 / health points.
            HealthFn(player: Handle, out: *mut f32) -> Status);
        callback!(/// 设置生命值 / Set health points.
            SetHealthFn(player: Handle, value: f32) -> Status);
        callback!(/// 饥饿及饱和度 / Food and saturation.
            FoodFn(player: Handle, out: *mut Food) -> Status);
        callback!(/// 设置饥饿及饱和度 / Set food and saturation.
            SetFoodFn(player: Handle, value: Food) -> Status);
        callback!(/// 等级、经验值及进度 / Level, total experience and progress.
            ExperienceFn(player: Handle, out: *mut Experience) -> Status);
        callback!(/// 设置经验 / Set experience.
            SetExperienceFn(player: Handle, value: Experience) -> Status);
        callback!(/// 设置游戏模式 / Set game mode.
            SetGameModeFn(player: Handle, mode: u8) -> Status);
        callback!(/// 查当前效果 / Read an active effect.
            EffectFn(player: Handle, effect: i32, out: *mut MobEffect) -> Status);
        callback!(/// 施加效果 / Apply a status effect.
            AddEffectFn(player: Handle, value: MobEffect) -> Status);
        callback!(/// 移除效果 / Remove a status effect.
            RemoveEffectFn(player: Handle, effect: i32) -> Status);
        callback!(/// 踢出玩家 / Disconnect a player.
            KickFn(player: Handle, reason: Str) -> Status);
        callback!(/// 发送标题与副标题 / Send title and subtitle.
            TitleFn(player: Handle, title: Str, subtitle: Str) -> Status);
        callback!(/// 发送动作栏 / Show action bar text.
            ActionBarFn(player: Handle, message: Str) -> Status);
        callback!(/// 在玩家位置播放声音 / Play a sound at the player.
            SoundFn(player: Handle, sound: i32, volume: f32, pitch: f32) -> Status);
        callback!(/// 在玩家位置显示粒子 / Show particles at the player.
            ParticlesFn(player: Handle, options: Str, count: i32) -> Status);
        callback!(/// 读取玩家物品栏格 / Read a player inventory slot.
            InventorySlotFn(player: Handle, slot: i32, out: *mut Item) -> Status);
        callback!(/// 设置玩家物品栏格 / Set a player inventory slot.
            SetInventorySlotFn(player: Handle, slot: i32, value: Item) -> Status);
        callback!(/// 请求传送并在落地或作废后通知 / Request a teleport with arrival and retirement callbacks.
            RequestTeleportFn(player: Handle, location: Location, yaw: f32, pitch: f32, task: Task) -> Status);
        record!(/// 每刻位移 / Motion per tick.
            Velocity {
                /// X.
                x: f64,
                /// Y.
                y: f64,
                /// Z.
                z: f64,
            });
        callback!(/// 跟随实体跨岛和跨维度 / Follow an entity across islands and dimensions.
            RunOnEntityFn(uuid: Uuid, delay: u32, task: Task) -> Status);
        callback!(/// 按持久身份查本岛实体 / Look up a local entity by UUID.
            EntityByUuidFn(uuid: Uuid, out: *mut Handle) -> Status);
        callback!(/// 按运行时编号查本岛实体 / Look up a local entity by runtime ID.
            EntityByIdFn(id: i32, out: *mut Handle) -> Status);
        callback!(/// 读取实体身份、类型和位置 / Read entity identity, type and position.
            EntitySubjectFn(entity: Handle, out: *mut EntitySubject) -> Status);
        callback!(/// 读取实体速度 / Read entity velocity.
            EntityVelocityFn(entity: Handle, out: *mut Velocity) -> Status);
        callback!(/// 设置实体速度 / Set entity velocity.
            SetEntityVelocityFn(entity: Handle, value: Velocity) -> Status);
        callback!(/// 移动本岛实体 / Move an entity within its island.
            SetEntityPositionFn(entity: Handle, location: Location) -> Status);
        callback!(/// 转换本岛实体类型 / Convert the type of a local entity.
            SetEntityTypeFn(entity: Handle, kind: i32) -> Status);
        callback!(/// 读取活体生命值 / Read a living entity's health.
            EntityHealthFn(entity: Handle, out: *mut f32) -> Status);
        callback!(/// 设置活体生命值 / Set a living entity's health.
            SetEntityHealthFn(entity: Handle, value: f32) -> Status);
        callback!(/// 读取自定义名的文本组件 / Read the custom name as a JSON text component.
            EntityNameFn(entity: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 写入自定义名，空串清除 / Set a JSON text component or clear it with an empty string.
            SetEntityNameFn(entity: Handle, value: Str) -> Status);
        callback!(/// 读取标签字符串数组 / Read the tags as a JSON array of strings.
            EntityTagsFn(entity: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 添加或删除标签 / Add or remove a tag.
            SetEntityTagFn(entity: Handle, name: Str, present: u8) -> Status);
        callback!(/// 在本岛生成实体 / Spawn an entity on this island.
            SpawnEntityFn(kind: i32, location: Location, out: *mut Handle) -> Status);
        callback!(/// 永久移除本岛实体 / Permanently remove a local entity.
            RemoveEntityFn(entity: Handle) -> Status);
        callback!(/// 上坐骑，零载具表示下坐骑 / Mount a vehicle or dismount with a zero vehicle.
            RideEntityFn(entity: Handle, vehicle: Handle) -> Status);
        callback!(/// 读取本插件本岛的独立随机源 / Draw from this plugin's island random stream.
            IslandRandomFn(out: *mut u64) -> Status);
        callback!(/// 读取本岛插件槽 / Read a slot from this plugin's island storage.
            IslandValueFn(slot: u64, out: *mut TextBuffer) -> Status);
        callback!(/// 写入本岛插件槽 / Write a slot in this plugin's island storage.
            SetIslandValueFn(slot: u64, value: Str) -> Status);
        number!(/// 数据对象种类 / Persistent target kind.
            DATA_PLAYER: u8 = 1);
        number!(/// 数据对象种类 / Persistent target kind.
            DATA_ENTITY: u8 = 2);
        number!(/// 数据对象种类 / Persistent target kind.
            DATA_CHUNK: u8 = 3);
        number!(/// 数据对象种类 / Persistent target kind.
            DATA_BLOCK_ENTITY: u8 = 4);
        number!(/// 数据对象种类 / Persistent target kind.
            DATA_ITEM: u8 = 5);
        callback!(/// 复制玩家背包格、方块容器格或生物装备槽 / Copy an inventory, container or mob equipment slot.
            ItemFromSlotFn(target: DataTarget, slot: i32, out: *mut Handle) -> Status);
        callback!(/// 用副本覆盖玩家背包格、方块容器格或生物装备槽 / Overwrite an inventory, container or mob equipment slot.
            ItemToSlotFn(target: DataTarget, slot: i32, item: Handle) -> Status);
        callback!(/// 创建物品副本 / Create a stack.
            ItemNewFn(value: Item, out: *mut Handle) -> Status);
        callback!(/// 读取种类和数量 / Read stack kind and count.
            ItemInfoFn(item: Handle, out: *mut Item) -> Status);
        callback!(/// 修改副本数量 / Set stack count.
            ItemCountFn(item: Handle, count: i32) -> Status);
        callback!(/// 编码存档 NBT / Encode archive NBT.
            ItemEncodeFn(item: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 解码存档 NBT / Decode archive NBT.
            ItemDecodeFn(bytes: Bytes, out: *mut Handle) -> Status);
        callback!(/// 读取组件；名称与描述使用 JSON / Read a component, using JSON for name and lore.
            ItemComponentFn(item: Handle, name: Str, out: *mut TextBuffer) -> Status);
        callback!(/// 写入组件；空字节清除 / Set a component or remove it with an empty span.
            SetItemComponentFn(item: Handle, name: Str, bytes: Bytes) -> Status);
        callback!(/// 按类型读持久键 / Read a typed persistent value.
            PersistentGetFn(target: DataTarget, key: Str, kind: u8, out: *mut TextBuffer) -> Status);
        callback!(/// 按类型写持久键 / Write a typed persistent value.
            PersistentSetFn(target: DataTarget, key: Str, kind: u8, bytes: Bytes) -> Status);
        callback!(/// 删除本插件的键 / Remove a plugin key.
            PersistentRemoveFn(target: DataTarget, key: Str) -> Status);
        callback!(/// 查询本插件的键 / Test a plugin key.
            PersistentHasFn(target: DataTarget, key: Str, out: *mut u8) -> Status);
        callback!(/// 列出本插件键名的 JSON 数组 / List plugin keys as a JSON array.
            PersistentKeysFn(target: DataTarget, out: *mut TextBuffer) -> Status);
        number!(/// ChunkDelivered / ChunkDelivered.
            CHUNK_DELIVERED: u16 = 32);
        record!(/// ChunkDelivered / ChunkDelivered.
            ChunkDelivered {
                /// 事件前缀 / Event header.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际收下区块的岛 / Island that took the column.
                island: u32,
                /// 区块 X / Chunk X.
                x: i32,
                /// 区块 Z / Chunk Z.
                z: i32,
                /// 交付代数 / Delivery generation.
                generation: u64,
            });
        number!(/// ChunkReclaimed / ChunkReclaimed.
            CHUNK_RECLAIMED: u16 = 33);
        record!(/// ChunkReclaimed / ChunkReclaimed.
            ChunkReclaimed {
                /// 事件前缀 / Event header.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 实际交还区块的岛 / Island that returned the column.
                island: u32,
                /// 区块 X / Chunk X.
                x: i32,
                /// 区块 Z / Chunk Z.
                z: i32,
                /// 收回代数 / Reclaim generation.
                generation: u64,
            });
        number!(/// WeatherChange / WeatherChange.
            WEATHER_CHANGE: u16 = 34);
        record!(/// WeatherChange / WeatherChange.
            WeatherChange {
                /// 事件前缀 / Event header.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 原天气 / Previous weather.
                previous: u8,
                /// 当前天气 / Current weather.
                weather: u8,
            });
        number!(/// TimeJump / TimeJump.
            TIME_JUMP: u16 = 35);
        record!(/// TimeJump / TimeJump.
            TimeJump {
                /// 事件前缀 / Event header.
                header: EventHeader,
                /// 时钟所属维度 / Clock dimension.
                dimension: Handle,
                /// 跳变之前的总刻数 / Previous total clock ticks.
                previous: i64,
                /// 跳变之后的总刻数 / New total clock ticks.
                time: i64,
            });
        number!(/// WorldSave / WorldSave.
            WORLD_SAVE: u16 = 36);
        record!(/// WorldSave / WorldSave.
            WorldSave {
                /// 事件前缀 / Event header.
                header: EventHeader,
                /// 游戏刻 / Game tick.
                game_tick: i64,
                /// SAVE_* 原因 / SAVE_* reason.
                reason: u8,
                /// 显式刷盘标志 / Explicit flush flag.
                flush: u8,
            });
        number!(/// DatapackReload / DatapackReload.
            DATAPACK_RELOAD: u16 = 37);
        record!(/// DatapackReload / DatapackReload.
            DatapackReload {
                /// 事件前缀 / Event header.
                header: EventHeader,
                /// 原数据包代数 / Previous pack generation.
                previous: u64,
                /// 当前数据包代数 / Current pack generation.
                generation: u64,
            });
        number!(/// WEATHER_CLEAR / WEATHER_CLEAR.
            WEATHER_CLEAR: u8 = 0);
        number!(/// WEATHER_RAIN / WEATHER_RAIN.
            WEATHER_RAIN: u8 = 1);
        number!(/// WEATHER_THUNDER / WEATHER_THUNDER.
            WEATHER_THUNDER: u8 = 2);
        number!(/// SAVE_AUTO / SAVE_AUTO.
            SAVE_AUTO: u8 = 0);
        number!(/// SAVE_COMMAND / SAVE_COMMAND.
            SAVE_COMMAND: u8 = 1);
        number!(/// SAVE_SHUTDOWN / SAVE_SHUTDOWN.
            SAVE_SHUTDOWN: u8 = 2);
        record!(/// 调用方持有的二进制输出缓冲区。 / Caller-owned binary output buffer.
            ByteBuffer {
                /// 可写地址 / Writable output.
                ptr: *mut u8,
                /// 容量 / Capacity.
                capacity: usize,
                /// 所需字节数 / Required byte count.
                len: usize,
            });
        number!(/// 非空气方块 / Non-air blocks.
            HEIGHT_WORLD_SURFACE: u8 = 0);
        number!(/// 阻挡运动的方块 / Motion-blocking blocks.
            HEIGHT_OCEAN_FLOOR: u8 = 1);
        number!(/// 阻挡运动的方块和流体 / Motion-blocking blocks and fluids.
            HEIGHT_MOTION_BLOCKING: u8 = 2);
        number!(/// 阻挡运动的方块（除树叶）和流体 / Motion-blocking blocks except leaves, and fluids.
            HEIGHT_MOTION_BLOCKING_NO_LEAVES: u8 = 3);
        callback!(/// 读取一个无名 NBT 复合标签（包括类型字节）。 / Read an unnamed NBT compound, including its type byte.
            ReadBlockEntityFn(dim: Handle, pos: BlockPos, out: *mut ByteBuffer) -> Status);
        callback!(/// 写入无名 NBT 复合标签。 / Write an unnamed NBT compound.
            WriteBlockEntityFn(dim: Handle, pos: BlockPos, value: Bytes) -> Status);
        callback!(/// 读单个方块容器的一个格子。 / Read one slot of a block container.
            ContainerSlotFn(dim: Handle, pos: BlockPos, slot: i32, out: *mut Item) -> Status);
        callback!(/// 写单个方块容器的一个格子。 / Write one slot of a block container.
            SetContainerSlotFn(dim: Handle, pos: BlockPos, slot: i32, value: Item) -> Status);
        callback!(/// 读群系注册编号。 / Read the biome registry ID.
            BiomeFn(dim: Handle, pos: BlockPos, out: *mut u32) -> Status);
        callback!(/// 读指定高度图的首个空闲 Y。 / Read the first free Y of a heightmap.
            HeightmapFn(dim: Handle, x: i32, z: i32, kind: u8, out: *mut i32) -> Status);
        number!(/// Command Sender。 / Command Sender.
            COMMAND_SENDER: u8 = 0);
        number!(/// Command World。 / Command World.
            COMMAND_WORLD: u8 = 1);
        number!(/// Arg Literal。 / Arg Literal.
            ARG_LITERAL: u8 = 0);
        number!(/// Arg Bool。 / Arg Bool.
            ARG_BOOL: u8 = 1);
        number!(/// Arg Integer。 / Arg Integer.
            ARG_INTEGER: u8 = 2);
        number!(/// Arg Long。 / Arg Long.
            ARG_LONG: u8 = 3);
        number!(/// Arg Float。 / Arg Float.
            ARG_FLOAT: u8 = 4);
        number!(/// Arg Double。 / Arg Double.
            ARG_DOUBLE: u8 = 5);
        number!(/// Arg Word。 / Arg Word.
            ARG_WORD: u8 = 6);
        number!(/// Arg Quoted。 / Arg Quoted.
            ARG_QUOTED: u8 = 7);
        number!(/// Arg Greedy。 / Arg Greedy.
            ARG_GREEDY: u8 = 8);
        number!(/// Arg Block Pos。 / Arg Block Pos.
            ARG_BLOCK_POS: u8 = 9);
        number!(/// Arg Entity。 / Arg Entity.
            ARG_ENTITY: u8 = 10);
        number!(/// Arg Player。 / Arg Player.
            ARG_PLAYER: u8 = 11);
        number!(/// Arg Vec3。 / Arg Vec3.
            ARG_VEC3: u8 = 12);
        number!(/// Arg Identifier。 / Arg Identifier.
            ARG_IDENTIFIER: u8 = 13);
        number!(/// Select Single。 / Select Single.
            SELECT_SINGLE: u8 = 1);
        number!(/// Target Player。 / Target Player.
            TARGET_PLAYER: u8 = 1);
        number!(/// 根没有父节点 / Root has no parent.
            COMMAND_ROOT: u32 = 4294967295);
        record!(/// 选择器解析出的实体。 / Resolved selector target.
            CommandTarget {
                /// 本次运行有效的句柄 / Runtime handle.
                handle: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// TARGET_PLAYER 表示在线玩家 / TARGET_PLAYER identifies a player.
                flags: u8,
            });
        record!(/// 已解析参数。kind 决定可读取的字段。 / Parsed argument with kind selecting the readable fields.
            CommandArgument {
                /// 参数名 / Parameter name.
                name: Str,
                /// ARG_* 种类 / ARG_* kind.
                kind: u8,
                /// 布尔和整数值 / Boolean and integer value.
                integer: i64,
                /// 浮点值 / Floating-point value.
                number: f64,
                /// 字符串值 / String value.
                text: Str,
                /// 解析后的坐标 / Resolved coordinates.
                location: Location,
                /// 选择器结果数组 / Resolved selector array.
                targets: *const CommandTarget,
                /// 结果数 / Target count.
                target_count: usize,
            });
        record!(/// 调用期参数视图。 / Call-scoped argument view.
            CommandArguments {
                /// 参数数组 / Argument array.
                ptr: *const CommandArgument,
                /// 参数数 / Argument count.
                len: usize,
            });
        callback!(/// 执行已解析命令 / Execute a parsed command.
            ParsedCommandFn(sender: Handle, arguments: CommandArguments, user: u64) -> Status);
        record!(/// 一个补全请求的快照。 / Snapshot of one suggestion request.
            SuggestionRequest {
                /// 玩家名字 / Player name.
                player: Str,
                /// 玩家 UUID / Player UUID.
                uuid: Uuid,
                /// 玩家权限 / Player permission level.
                level: u8,
                /// 完整输入 / Full input.
                input: Str,
                /// 光标 UTF-16 下标 / Cursor in UTF-16 code units.
                cursor: u32,
                /// 即将替换的文本 / Text to replace.
                remaining: Str,
                /// 已解析参数 / Arguments parsed so far.
                arguments: CommandArguments,
            });
        callback!(/// 写出一个补全候选；在回调期间调用 / Append one value during the callback.
            SuggestionAddFn(output: *mut u8, text: Str) -> Status);
        callback!(/// 从快照产生补全候选 / Compute suggestions from a snapshot.
            SuggestionFn(request: *const SuggestionRequest, add: SuggestionAddFn, output: *mut u8, user: u64) -> Status);
        record!(/// 父节点必须在子节点之前，根必须是字面量。 / Parents precede children and the root is a literal.
            CommandTreeNode {
                /// 父下标或 COMMAND_ROOT / Parent index or COMMAND_ROOT.
                parent: u32,
                /// 字面量或参数名 / Literal or argument name.
                name: Str,
                /// ARG_* 种类 / ARG_* kind.
                kind: u8,
                /// 最低权限 / Minimum permission.
                level: u8,
                /// 选择器可用 SELECT_SINGLE / SELECT_SINGLE for entity selectors.
                flags: u8,
                /// 下限，浮点时为 IEEE 位表示 / Lower bound, encoded as bits for floats.
                min: i64,
                /// 上限，浮点时为 IEEE 位表示 / Upper bound, encoded as bits for floats.
                max: i64,
                /// 节点可执行时的入口 / Entry for an executable node.
                execute: Option<ParsedCommandFn>,
                /// 参数自定义补全入口 / Custom suggestion entry for an argument.
                suggest: Option<SuggestionFn>,
                /// 执行入口自有值 / Execution cookie.
                user: u64,
                /// 补全入口自有值 / Suggestion cookie.
                suggest_user: u64,
            });
        callback!(/// 登记一棵命令树 / Register one command tree.
            RegisterCommandTreeFn(scope: u8, nodes: *const CommandTreeNode, count: usize) -> Status);
        callback!(/// 调度独占任务 / Schedule an exclusive task.
            RunExclusiveFn(delay: u32, task: Task) -> Status);
        record!(/// 独占任务或世界命令持有的统计。 / Counts available in exclusive world access.
            WorldStats {
                /// 在线玩家 / Online players.
                players: u64,
                /// 非玩家实体 / Non-player entities.
                entities: u64,
                /// 已交付区块 / Delivered chunks.
                chunks: u64,
            });
        callback!(/// 申请归插件所有的加载票 / Acquire a plugin-owned load ticket.
            AcquireChunkTicketFn(dim: Handle, chunk_x: i32, chunk_z: i32, out: *mut Handle) -> Status);
        callback!(/// 释放此插件的票 / Release one of this plugin's tickets.
            ReleaseChunkTicketFn(ticket: Handle) -> Status);
        callback!(/// 统计当前借到的全服世界 / Count the exclusively borrowed world.
            WorldStatsFn(out: *mut WorldStats) -> Status);
        callback!(/// 取消聊天并以系统消息重发。 / Cancel chat and resend it as a system message.
            ChatReplaceFn(content: Str, json: u8) -> Status);
        callback!(/// 以已同步的聊天类型与显示组件装饰正文。 / Decorate the body with a synced chat type and display components.
            ChatDecorateFn(chat_type: Str, sender_json: Str, target_json: Str) -> Status);
        number!(/// 目标 / Objective.
            SCORE_READ_OBJECTIVE: u8 = 0);
        number!(/// 分数 / Score.
            SCORE_READ_SCORE: u8 = 1);
        number!(/// 显示位置 / Display slot.
            SCORE_READ_DISPLAY: u8 = 2);
        number!(/// 队伍 / Team.
            SCORE_READ_TEAM: u8 = 3);
        number!(/// 所属队伍 / Team membership.
            SCORE_READ_MEMBERSHIP: u8 = 4);
        number!(/// 新增目标 / Add an objective.
            SCORE_OBJECTIVE_ADD: u8 = 0);
        number!(/// 删除目标 / Remove an objective.
            SCORE_OBJECTIVE_REMOVE: u8 = 1);
        number!(/// 设置目标标题 / Set an objective title.
            SCORE_OBJECTIVE_TITLE: u8 = 2);
        number!(/// 写分数 / Set a score.
            SCORE_SET: u8 = 3);
        number!(/// 清除分数 / Reset a score.
            SCORE_RESET: u8 = 4);
        number!(/// 设置显示位置 / Set a display slot.
            SCORE_DISPLAY: u8 = 5);
        number!(/// 新增队伍 / Add a team.
            TEAM_ADD: u8 = 6);
        number!(/// 删除队伍 / Remove a team.
            TEAM_REMOVE: u8 = 7);
        number!(/// 加入队伍 / Join a team.
            TEAM_JOIN: u8 = 8);
        number!(/// 退出队伍 / Leave a team.
            TEAM_LEAVE: u8 = 9);
        number!(/// 设置队名 / Set a team title.
            TEAM_TITLE: u8 = 10);
        number!(/// 设置前缀 / Set a team prefix.
            TEAM_PREFIX: u8 = 11);
        number!(/// 设置后缀 / Set a team suffix.
            TEAM_SUFFIX: u8 = 12);
        number!(/// 设置颜色 / Set a team color.
            TEAM_COLOR: u8 = 13);
        number!(/// 设置友伤 / Set friendly fire.
            TEAM_FRIENDLY_FIRE: u8 = 14);
        number!(/// 设置名牌可见性 / Set name tag visibility.
            TEAM_VISIBILITY: u8 = 15);
        callback!(/// 读取计分板快照并输出 JSON。 / Read scoreboard snapshot data as JSON.
            ScoreboardReadFn(query: u8, id: Str, argument: Str, slot: u8, out: *mut TextBuffer) -> Status);
        callback!(/// 排队一条计分板写入。 / Queue a scoreboard write.
            ScoreboardWriteFn(operation: u8, id: Str, argument: Str, number: i32, component: Str) -> Status);
        callback!(/// 设置一名玩家的列表页眉、页脚。 / Set one player's tab header and footer.
            TabHeaderFooterFn(player: Handle, header: Str, footer: Str) -> Status);
        callback!(/// 设置或清除玩家的列表显示名。 / Set or clear a player's tab display name.
            TabDisplayNameFn(player: Handle, name: Str) -> Status);
        number!(/// 创建 / Create.
            BOSS_CREATE: u8 = 0);
        number!(/// 删除 / Remove.
            BOSS_REMOVE: u8 = 1);
        number!(/// 标题 / Title.
            BOSS_TITLE: u8 = 2);
        number!(/// 进度 / Progress.
            BOSS_PROGRESS: u8 = 3);
        number!(/// 颜色 / Color.
            BOSS_COLOR: u8 = 4);
        number!(/// 样式 / Overlay.
            BOSS_STYLE: u8 = 5);
        number!(/// 添加观看者 / Add a viewer.
            BOSS_ADD_VIEWER: u8 = 6);
        number!(/// 移除观看者 / Remove a viewer.
            BOSS_REMOVE_VIEWER: u8 = 7);
        callback!(/// 读取自有 Boss 栏快照。 / Read an owned boss bar snapshot.
            BossBarReadFn(id: Str, out: *mut TextBuffer) -> Status);
        callback!(/// 排队修改自有 Boss 栏。 / Queue a change to an owned boss bar.
            BossBarWriteFn(operation: u8, id: Str, value: u32, player: Handle, title: Str) -> Status);
        callback!(/// 装饰当前聊天，聊天类型以内联 JSON 定义提供。 / Decorate this chat using an inline type definition.
            ChatDecorateInlineFn(definition: Str, sender: Str, target: Str) -> Status);
        record!(/// 权限检查对应的在线玩家。 / Online player in a permission check.
            PermissionSubject {
                /// 玩家句柄。 / Player handle.
                player: Handle,
                /// 玩家 UUID。 / Player UUID.
                uuid: Uuid,
                /// 玩家名。 / Player name.
                name: Str,
                /// OP 权限等级。 / OP permission level.
                level: u8,
                /// 玩家所在的维度，1.4 起 / Player's dimension, since 1.4.
                dimension: Handle,
            });
        callback!(/// 检查节点并输出 0 或 1，1.4 起还能输出 PERMISSION_DEFAULT / Check a node and return 0, 1 or, since 1.4, PERMISSION_DEFAULT.
            PermissionProviderFn(subject: *const PermissionSubject, node: Str, user: u64, out: *mut u8) -> Status);
        callback!(/// 登记节点的缺省最低权限。 / Register a node's default minimum level.
            PermissionNodeFn(node: Str, level: u8) -> Status);
        callback!(/// 登记唯一权限提供者。 / Register the sole provider.
            RegisterPermissionProviderFn(provider: Option<PermissionProviderFn>, user: u64) -> Status);
        callback!(/// 查询一名在线玩家的权限。 / Query an online player's permission.
            HasPermissionFn(player: Handle, node: Str, out: *mut u8) -> Status);
        callback!(/// 用节点名称或 OP 等级登记命令树。 / Register a command tree with named or OP permissions.
            RegisterPermissionTreeFn(scope: u8, nodes: *const CommandTreeNode, names: *const Str, count: usize) -> Status);
        callback!(/// 登记收发通道 / Register a messaging channel.
            RegisterChannelFn(channel: Str) -> Status);
        callback!(/// 发送通道载荷 / Send a channel payload.
            SendPayloadFn(player: Handle, channel: Str, data: Bytes) -> Status);
        callback!(/// 查询对端登记 / Query peer registration.
            PlayerChannelFn(player: Handle, channel: Str, out: *mut u8) -> Status);
        callback!(/// 提交异步工作 / Schedule background work.
            RunAsyncFn(task: Task) -> Status);
        callback!(/// 复制当前事件的格列表，容量不足时返回 TOO_OLD 并写回所需个数。
            /// Copy the current event's cell list; TOO_OLD writes back the needed count.
            EventBlocksFn(out: *mut BlockPos, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 只保留给出的格，每格必须仍在列表里且不重复。
            /// Keep only the given cells, each still listed and unique.
            SetEventBlocksFn(blocks: *const BlockPos, count: u32) -> Status);
        callback!(/// 读当前事件的可改数值，含本监听器尚未提交的修改。
            /// Read the current event's editable amount, including this listener's pending edit.
            EventAmountFn(out: *mut i32) -> Status);
        callback!(/// 改当前事件的可改数值，超出事件允许的范围返回 INVALID。
            /// Replace the current event's editable amount; out of range is INVALID.
            SetEventAmountFn(value: i32) -> Status);
        callback!(/// 读当前事件的物品列表，含本监听器尚未提交的修改；容量不够时写入总数并返回 TOO_OLD。
            /// Read the current event's items, including this listener's pending edit; too small a
            /// buffer gets the total and TOO_OLD.
            EventItemsFn(out: *mut Item, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 替换当前物品列表，长度不得增加，只允许有效的非空气物品，数量 1–99。
            /// Replace the current list without growing it. Use valid non-air ids and counts of 1–99.
            SetEventItemsFn(items: *const Item, count: u32) -> Status);
        number!(/// REGISTRY ITEM.
            REGISTRY_ITEM: u8 = 1);
        number!(/// REGISTRY BLOCK.
            REGISTRY_BLOCK: u8 = 2);
        number!(/// REGISTRY ENTITY_TYPE.
            REGISTRY_ENTITY_TYPE: u8 = 3);
        number!(/// REGISTRY EFFECT.
            REGISTRY_EFFECT: u8 = 4);
        number!(/// REGISTRY SOUND.
            REGISTRY_SOUND: u8 = 5);
        number!(/// REGISTRY BIOME.
            REGISTRY_BIOME: u8 = 6);
        number!(/// CONTEXT GLOBAL.
            CONTEXT_GLOBAL: u8 = 1);
        number!(/// CONTEXT ISLAND.
            CONTEXT_ISLAND: u8 = 2);
        number!(/// CONTEXT WORLD.
            CONTEXT_WORLD: u8 = 3);
        number!(/// CONTEXT SUBJECT.
            CONTEXT_SUBJECT: u8 = 4);
        number!(/// CONTEXT ENTITY.
            CONTEXT_ENTITY: u8 = 5);
        number!(/// CONTEXT BLOCKS.
            CONTEXT_BLOCKS: u8 = 6);
        number!(/// CONTEXT PLACING.
            CONTEXT_PLACING: u8 = 7);
        record!(/// 整数半开选区 / Integer box, inclusive min and exclusive max.
            Area {
                dimension: Handle,
                min: BlockPos,
                max: BlockPos,
            });
        record!(/// 物品副本句柄，0 表示空 / Stack copy handles, zero denotes empty.
            SlotEdit {
                expected: Handle,
                replacement: Handle,
                slot: i32,
            });
        callback!(/// 实际回调借用范围 / Current callback borrow kind.
            ContextKindFn(out: *mut u8) -> Status);
        callback!(/// 已加载且归当前回调管理 / Loaded and owned by this callback.
            OwnsChunkFn(dimension: Handle, x: i32, z: i32, out: *mut u8) -> Status);
        callback!(/// 区域内可见玩家，按编号排序 / Owned players inside the box in ID order.
            PlayersInFn(area: Area, out: *mut Handle, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 注册名转编号 / Resolve a namespaced registry key.
            RegistryIdFn(kind: u8, key: Str, out: *mut i32) -> Status);
        callback!(/// 编号转完整注册名 / Get the namespaced registry key.
            RegistryKeyFn(kind: u8, id: i32, out: *mut TextBuffer) -> Status);
        callback!(/// 查询当前世界标签 / Test membership in the active world tag.
            InTagFn(kind: u8, id: i32, tag: Str, out: *mut u8) -> Status);
        callback!(/// 解析方块及属性 / Parse a block state with optional properties.
            ParseStateFn(input: Str, out: *mut Handle) -> Status);
        callback!(/// 输出规范方块状态 / Canonical full block state.
            FormatStateFn(state: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 按 y,z,x 读取，缺格为 UINT64_MAX / Read y,z,x order with UINT64_MAX for missing cells.
            SnapshotBlocksFn(area: Area, out: *mut Handle, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 比较回调内物品副本 / Compare callback-owned stacks.
            ItemMatchesFn(a: Handle, b: Handle, ignore_count: u8, out: *mut u8) -> Status);
        callback!(/// 原子提交，成功写 -1，冲突写槽号 / Atomic batch, -1 on success or the conflicting slot.
            CommitSlotsFn(target: DataTarget, edits: *const SlotEdit, count: u32, conflict: *mut i32) -> Status);
        number!(/// 主控 / Global.
            TASK_GLOBAL: u8 = 1);
        number!(/// 区块 / Chunk.
            TASK_CHUNK: u8 = 2);
        number!(/// 玩家 UUID / Player UUID.
            TASK_PLAYER: u8 = 3);
        number!(/// 实体 UUID / Entity UUID.
            TASK_ENTITY: u8 = 4);
        record!(/// 延迟至少一刻，周期 0 表示单次 / Minimum delay one tick, zero period means once.
            TaskPlan {
                dimension: Handle,
                uuid: Uuid,
                chunk_x: i32,
                chunk_z: i32,
                delay: u32,
                period: u32,
                kind: u8,
            });
        callback!(/// 返回本插件的任务编号 / Return a plugin-owned task ID.
            ScheduleFn(plan: TaskPlan, task: Task, out: *mut Handle) -> Status);
        callback!(/// 取消未来执行，不打断当前回调 / Stop future calls without interrupting a running callback.
            CancelTaskFn(id: Handle, cancelled: *mut u8) -> Status);
        callback!(/// 给本岛玩家显示内联对话框 / Show an inline dialog to one owned player.
            ShowDialogFn(player: Handle, json: Str) -> Status);
        callback!(/// 生物是否启用原版 AI / Whether vanilla AI is enabled.
            EntityAiFn(entity: Handle, enabled: *mut u8) -> Status);
        callback!(/// 切换单个生物的原版 AI / Toggle vanilla AI on one mob.
            SetEntityAiFn(entity: Handle, enabled: u8) -> Status);
        callback!(/// 打开只读虚拟箱，0 为空格 / Open a read-only chest with zero for empty slots.
            OpenChestFn(player: Handle, title: Str, slots: *const Handle, count: u32, user: u64, out: *mut i32) -> Status);
        callback!(/// 查询本插件虚拟箱的标记 / Look up the caller's chest token.
            ChestUserFn(player: Handle, container: i32, out: *mut u64) -> Status);
        callback!(/// 响应虚拟箱点击，空命令只关闭 / Complete a chest click; an empty command just closes.
            FinishChestFn(player: Handle, container: i32, command: Str) -> Status);
        number!(/// 没有有效目标 / No live target.
            ATTACK_TARGET_NONE: u8 = 0);
        number!(/// 玩家目标 / Player target.
            ATTACK_TARGET_PLAYER: u8 = 1);
        number!(/// 非玩家生物目标 / Non-player mob target.
            ATTACK_TARGET_MOB: u8 = 2);
        record!(/// 当前攻击目标的副本 / Snapshot of a live attack target.
            AttackTarget {
                /// 本次运行的句柄，无目标时为零 / Runtime handle or zero for no target.
                entity: Handle,
                /// 目标的持久身份 / Persistent identity of the target.
                uuid: Uuid,
                /// ATTACK_TARGET_NONE、ATTACK_TARGET_PLAYER 或 ATTACK_TARGET_MOB / One of ATTACK_TARGET_NONE, ATTACK_TARGET_PLAYER, ATTACK_TARGET_MOB.
                kind: u8,
            });
        callback!(/// 读取普通僵尸的攻击目标 / Read a regular zombie's current target.
            EntityTargetFn(entity: Handle, out: *mut AttackTarget) -> Status);
        callback!(/// 按 UUID 请求变更目标，允许否决 / Request a cancellable target change by UUID.
            SetEntityTargetFn(entity: Handle, target: Uuid) -> Status);
        callback!(/// 请求清除目标，允许否决 / Request a cancellable clear.
            ClearEntityTargetFn(entity: Handle) -> Status);
        number!(/// 匹配全部非玩家实体 / Match all non-player entity types.
            ENTITY_TYPE_ANY: i32 = -1);
        callback!(/// 复制选区内非玩家实体，按句柄升序 / Copy non-player subjects in handle order. Use ENTITY_TYPE_ANY or an entity registry ID.
            EntitiesInFn(area: Area, entity_type: i32, out: *mut EntitySubject, capacity: u32, count: *mut u32) -> Status);
        record!(/// 线段上的首次可见实体命中 / First unobstructed entity intersection on a segment.
            EntityHit {
                /// 未命中时 entity 为零 / Zero subject handle on a miss.
                subject: EntitySubject,
                /// 世界坐标系中的交点 / Intersection point in world coordinates.
                point: Location,
                /// 起点到交点的距离，单位格 / Distance from the origin in blocks.
                distance: f64,
            });
        callback!(/// 查询最长 64 格的可见实体命中，exclude 为零时不排除 / Trace at most 64 blocks, excluding one handle or zero for none.
            RaycastEntityFn(from: Location, to: Location, exclude: Handle, out: *mut EntityHit) -> Status);
        number!(/// 属性 / Attributes.
            REGISTRY_ATTRIBUTE: u8 = 7);
        number!(/// 伤害类型 / Damage types.
            REGISTRY_DAMAGE_TYPE: u8 = 8);
        number!(/// Flat addition.
            MODIFIER_ADD: u8 = 0);
        number!(/// Add a fraction of the base.
            MODIFIER_MULTIPLY_BASE: u8 = 1);
        number!(/// Multiply the total by one plus the amount.
            MODIFIER_MULTIPLY_TOTAL: u8 = 2);
        number!(/// 生物行为标志 / Mob flag persistent.
            MOB_PERSISTENT: u32 = 1);
        number!(/// 生物行为标志 / Mob flag can_pick_up_loot.
            MOB_CAN_PICK_UP_LOOT: u32 = 2);
        number!(/// 生物行为标志 / Mob flag silent.
            MOB_SILENT: u32 = 4);
        number!(/// 生物行为标志 / Mob flag no_gravity.
            MOB_NO_GRAVITY: u32 = 8);
        number!(/// 生物行为标志 / Mob flag invulnerable.
            MOB_INVULNERABLE: u32 = 16);
        number!(/// 生物行为标志 / Mob flag glowing.
            MOB_GLOWING: u32 = 32);
        number!(/// 装备槽 / Equipment slot main_hand.
            EQUIP_MAIN_HAND: i32 = 98);
        number!(/// 装备槽 / Equipment slot off_hand.
            EQUIP_OFF_HAND: i32 = 99);
        number!(/// 装备槽 / Equipment slot feet.
            EQUIP_FEET: i32 = 100);
        number!(/// 装备槽 / Equipment slot legs.
            EQUIP_LEGS: i32 = 101);
        number!(/// 装备槽 / Equipment slot chest.
            EQUIP_CHEST: i32 = 102);
        number!(/// 装备槽 / Equipment slot head.
            EQUIP_HEAD: i32 = 103);
        number!(/// 装备槽 / Equipment slot body.
            EQUIP_BODY: i32 = 105);
        number!(/// 装备槽 / Equipment slot saddle.
            EQUIP_SADDLE: i32 = 106);
        record!(/// 活体的属性快照 / Living attribute snapshot.
            AttributeInfo {
                /// 当前基础值 / Base.
                base: f64,
                /// 实际生效值 / Effective value.
                value: f64,
                /// 该类型的默认基础值 / Default base.
                default_base: f64,
                /// 最小生效值 / Minimum.
                min: f64,
                /// 最大生效值 / Maximum.
                max: f64,
                /// 生效修饰符总数 / Modifier count.
                modifiers: u32,
            });
        record!(/// 属性修饰符 / Attribute modifier.
            AttributeModifier {
                /// 加数或比例 / Amount or factor.
                amount: f64,
                /// 运算类型 / Operation.
                operation: u8,
            });
        record!(/// 当前世界坐标碰撞箱 / Current bounding box in world coordinates.
            EntityBounds {
                /// min x / min x.
                min_x: f64,
                /// min y / min y.
                min_y: f64,
                /// min z / min z.
                min_z: f64,
                /// max x / max x.
                max_x: f64,
                /// max y / max y.
                max_y: f64,
                /// max z / max z.
                max_z: f64,
            });
        record!(/// 受伤回调的来源信息 / Damage source for the active hurt callback.
            DamageInfo {
                /// 伤害类型编号 / Damage type ID.
                damage_type: i32,
                /// 造成者或零 / Causing entity or zero.
                attacker: Handle,
                /// 直接命中者或零 / Direct entity or zero.
                direct: Handle,
                /// 造成者的 UUID，未知时为零 / Causing UUID or zero.
                attacker_uuid: Uuid,
                /// 原始伤害 / Original amount.
                original: f32,
                /// 造成者是否为玩家 / Caused by a player.
                attacker_is_player: u8,
                /// 本次伤害能否调整 / Editable damage path.
                editable: u8,
            });
        callback!(/// 读取基础值和生效值 / Read base, effective value, default, bounds and modifier count.
            AttributeFn(target: DataTarget, attribute: i32, out: *mut AttributeInfo) -> Status);
        callback!(/// 设置基础值 / Set the persistent base value.
            SetAttributeBaseFn(target: DataTarget, attribute: i32, base: f64) -> Status);
        callback!(/// 还原基础值 / Restore the default base without removing modifiers.
            ResetAttributeBaseFn(target: DataTarget, attribute: i32) -> Status);
        callback!(/// 读取自己的临时修饰符 / Read a temporary modifier owned by this plugin.
            AttributeModifierFn(target: DataTarget, attribute: i32, key: Str, out: *mut AttributeModifier) -> Status);
        callback!(/// 添加或替换自己的临时修饰符 / Upsert an owned transient modifier.
            SetAttributeModifierFn(target: DataTarget, attribute: i32, key: Str, modifier: AttributeModifier) -> Status);
        callback!(/// 移除自己的临时修饰符 / Remove one owned transient modifier.
            RemoveAttributeModifierFn(target: DataTarget, attribute: i32, key: Str) -> Status);
        callback!(/// 清除自己在一项属性上的加成 / Clear owned modifiers on one attribute and return the count.
            ClearAttributeModifiersFn(target: DataTarget, attribute: i32, out: *mut u32) -> Status);
        callback!(/// 查询生物装备槽掉率 / Read a mob equipment drop chance.
            EquipmentDropChanceFn(entity: Handle, slot: i32, out: *mut f32) -> Status);
        callback!(/// 设置生物装备槽掉率 / Set a mob equipment drop chance.
            SetEquipmentDropChanceFn(entity: Handle, slot: i32, chance: f32) -> Status);
        callback!(/// 重置生物装备槽掉率 / Reset the slot to the vanilla default.
            ResetEquipmentDropChanceFn(entity: Handle, slot: i32) -> Status);
        callback!(/// 读取生物行为标志 / Read the mob behavior bit mask.
            MobFlagsFn(entity: Handle, out: *mut u32) -> Status);
        callback!(/// 切换一项生物行为 / Set one mob behavior flag.
            SetMobFlagFn(entity: Handle, flag: u32, enabled: u8) -> Status);
        callback!(/// 读取氧气值 / Read air supply.
            AirSupplyFn(target: DataTarget, out: *mut i32) -> Status);
        callback!(/// 设置氧气值 / Set air supply.
            SetAirSupplyFn(target: DataTarget, value: i32) -> Status);
        callback!(/// 读取冻结刻数 / Read frozen ticks.
            FreezeTicksFn(target: DataTarget, out: *mut i32) -> Status);
        callback!(/// 设置冻结刻数 / Set frozen ticks.
            SetFreezeTicksFn(target: DataTarget, value: i32) -> Status);
        callback!(/// 读取剩余燃烧刻数 / Read fire ticks.
            FireTicksFn(target: DataTarget, out: *mut i32) -> Status);
        callback!(/// 设置剩余燃烧刻数 / Set fire ticks.
            SetFireTicksFn(target: DataTarget, value: i32) -> Status);
        callback!(/// 读取伤害冷却 / Read damage cooldown.
            DamageCooldownFn(target: DataTarget, out: *mut i32) -> Status);
        callback!(/// 设置伤害冷却 / Set damage cooldown.
            SetDamageCooldownFn(target: DataTarget, value: i32) -> Status);
        callback!(/// 读取吸收生命值 / Read absorption.
            AbsorptionFn(target: DataTarget, out: *mut f32) -> Status);
        callback!(/// 设置吸收生命值 / Set absorption.
            SetAbsorptionFn(target: DataTarget, value: f32) -> Status);
        callback!(/// 读取累计摔落距离 / Read fall distance.
            FallDistanceFn(target: DataTarget, out: *mut f64) -> Status);
        callback!(/// 设置累计摔落距离 / Set fall distance.
            SetFallDistanceFn(target: DataTarget, value: f64) -> Status);
        callback!(/// 查询是否着地 / Check whether the target is grounded.
            IsGroundedFn(target: DataTarget, out: *mut u8) -> Status);
        callback!(/// 读取受伤动画剩余刻数 / Read remaining hurt animation ticks.
            HurtTicksFn(target: DataTarget, out: *mut i32) -> Status);
        callback!(/// 读取上次伤害比较值 / Read the last damage used by the cooldown check.
            LastDamageFn(target: DataTarget, out: *mut f32) -> Status);
        callback!(/// 读取眼睛位置 / Read eye coordinates.
            EyeLocationFn(target: DataTarget, out: *mut Location) -> Status);
        callback!(/// 读取世界坐标碰撞箱 / Read world-space bounds.
            EntityBoundsFn(target: DataTarget, out: *mut EntityBounds) -> Status);
        callback!(/// 查询饥饿消耗度 / Read player food exhaustion.
            PlayerExhaustionFn(player: Handle, out: *mut f32) -> Status);
        callback!(/// 设置饥饿消耗度 / Set player food exhaustion.
            SetPlayerExhaustionFn(player: Handle, value: f32) -> Status);
        callback!(/// 读取当前伤害 / Read current damage before mitigation.
            EventDamageFn(out: *mut f32) -> Status);
        callback!(/// 修改当前伤害 / Stage damage before mitigation.
            SetEventDamageFn(value: f32) -> Status);
        callback!(/// 查询此次伤害的来源 / Read the current damage source.
            DamageSourceFn(out: *mut DamageInfo) -> Status);
        number!(/// 导航状态 / Navigation state idle.
            NAV_IDLE: u8 = 0);
        number!(/// 导航状态 / Navigation state moving.
            NAV_MOVING: u8 = 1);
        number!(/// 导航状态 / Navigation state arrived.
            NAV_ARRIVED: u8 = 2);
        number!(/// 导航状态 / Navigation state stuck.
            NAV_STUCK: u8 = 3);
        number!(/// 导航状态 / Navigation state stopped.
            NAV_STOPPED: u8 = 4);
        number!(/// 导航状态 / Navigation state timeout.
            NAV_TIMEOUT: u8 = 5);
        number!(/// 导航状态 / Navigation state paused.
            NAV_PAUSED: u8 = 6);
        record!(/// 插件路径状态 / Plugin navigation status.
            NavigationInfo {
                /// Target.
                target: Location,
                /// Speed.
                speed: f64,
                /// Nodes.
                nodes: u32,
                /// Next.
                next: u32,
                /// Remaining.
                remaining: u32,
                /// Reach.
                reach: i32,
                /// State.
                state: u8,
            });
        record!(/// 自定义 AI 目标 / Custom goal.
            GoalInfo {
                /// User.
                user: u64,
                /// Interval.
                interval: u32,
                /// Priority.
                priority: u8,
                /// Enabled.
                enabled: u8,
                /// Running.
                running: u8,
            });
        record!(/// 世界时钟 / Dimension clock.
            ClockInfo {
                /// Ticks.
                ticks: i64,
                /// Fraction.
                fraction: f32,
                /// Rate.
                rate: f32,
                /// Paused.
                paused: u8,
            });
        record!(/// 天气 / Weather snapshot.
            WeatherInfo {
                /// Rain time.
                rain_time: i32,
                /// Thunder time.
                thunder_time: i32,
                /// Clear time.
                clear_time: i32,
                /// Rain level.
                rain_level: f32,
                /// Thunder level.
                thunder_level: f32,
                /// Kind.
                kind: u8,
            });
        record!(/// 边界 / World border.
            BorderInfo {
                /// X.
                x: f64,
                /// Z.
                z: f64,
                /// Size.
                size: f64,
                /// Target.
                target: f64,
                /// Remaining.
                remaining: i64,
                /// Damage.
                damage: f64,
                /// Buffer.
                buffer: f64,
                /// Warning blocks.
                warning_blocks: i32,
                /// Warning seconds.
                warning_seconds: i32,
            });
        record!(/// 余额和最后变更序号 / Balance and last change sequence.
            AccountInfo {
                /// Balance.
                balance: i64,
                /// Revision.
                revision: u64,
            });
        callback!(/// 测试可达性 / Can navigate to.
            CanNavigateToFn(entity: Handle, point: Location, reach: i32, out: *mut u8) -> Status);
        callback!(/// 开始寻路 / Navigate to.
            NavigateToFn(entity: Handle, point: Location, speed: f64, reach: i32, timeout: u32, out: *mut u32) -> Status);
        callback!(/// 查看导航进度 / Navigation.
            NavigationFn(entity: Handle, out: *mut NavigationInfo) -> Status);
        callback!(/// 读取路径节点 / Navigation node.
            NavigationNodeFn(entity: Handle, index: u32, out: *mut BlockPos) -> Status);
        callback!(/// 停止插件导航 / Stop navigation.
            StopNavigationFn(entity: Handle) -> Status);
        callback!(/// 暂停插件导航 / Pause navigation.
            PauseNavigationFn(entity: Handle) -> Status);
        callback!(/// 恢复插件导航 / Resume navigation.
            ResumeNavigationFn(entity: Handle) -> Status);
        callback!(/// 调整行进速度 / Set navigation speed.
            SetNavigationSpeedFn(entity: Handle, speed: f64) -> Status);
        callback!(/// 设置返航点 / Set home.
            SetHomeFn(entity: Handle, point: Location) -> Status);
        callback!(/// 读取返航点 / Home.
            HomeFn(entity: Handle, out: *mut Location) -> Status);
        callback!(/// 删除返航点 / Clear home.
            ClearHomeFn(entity: Handle) -> Status);
        callback!(/// 发起返航 / Return home.
            ReturnHomeFn(entity: Handle, speed: f64, reach: i32, timeout: u32, out: *mut u32) -> Status);
        callback!(/// 朝向坐标 / Look at.
            LookAtFn(entity: Handle, point: Location) -> Status);
        callback!(/// 请求跳跃 / Mob jump.
            MobJumpFn(entity: Handle) -> Status);
        callback!(/// 注册自定义 AI 目标 / Add goal.
            AddGoalFn(entity: Handle, priority: u8, interval: u32, task: Task) -> Status);
        callback!(/// 读取自定义目标 / Goal.
            GoalFn(entity: Handle, user: u64, out: *mut GoalInfo) -> Status);
        callback!(/// 启停自定义目标 / Set goal enabled.
            SetGoalEnabledFn(entity: Handle, user: u64, enabled: u8) -> Status);
        callback!(/// 调整目标优先级 / Set goal priority.
            SetGoalPriorityFn(entity: Handle, user: u64, priority: u8) -> Status);
        callback!(/// 移除自定义目标 / Remove goal.
            RemoveGoalFn(entity: Handle, user: u64) -> Status);
        callback!(/// 统计本插件目标 / Goal count.
            GoalCountFn(entity: Handle, out: *mut u32) -> Status);
        callback!(/// 清除本插件的目标 / Clear goals.
            ClearGoalsFn(entity: Handle, out: *mut u32) -> Status);
        callback!(/// 读取世界时钟 / World clock.
            WorldClockFn(dim: Handle, out: *mut ClockInfo) -> Status);
        callback!(/// 设置绝对时间 / Set world time.
            SetWorldTimeFn(dim: Handle, ticks: i64) -> Status);
        callback!(/// 增减世界时间 / Add world time.
            AddWorldTimeFn(dim: Handle, ticks: i64) -> Status);
        callback!(/// 设置时间流速 / Set clock rate.
            SetClockRateFn(dim: Handle, rate: f32) -> Status);
        callback!(/// 暂停或恢复时钟 / Set clock paused.
            SetClockPausedFn(dim: Handle, paused: u8) -> Status);
        callback!(/// 读取主世界天气 / World weather.
            WorldWeatherFn(dim: Handle, out: *mut WeatherInfo) -> Status);
        callback!(/// 修改天气 / Set weather.
            SetWeatherFn(dim: Handle, kind: u8, duration: i32) -> Status);
        callback!(/// 读取世界边界 / World border.
            WorldBorderFn(dim: Handle, out: *mut BorderInfo) -> Status);
        callback!(/// 移动边界中心 / Set border center.
            SetBorderCenterFn(dim: Handle, x: f64, z: f64) -> Status);
        callback!(/// 调整边界直径 / Set border size.
            SetBorderSizeFn(dim: Handle, size: f64, ticks: i32) -> Status);
        callback!(/// 设置越界伤害 / Set border damage.
            SetBorderDamageFn(dim: Handle, damage: f64, buffer: f64) -> Status);
        callback!(/// 设置边界警告 / Set border warning.
            SetBorderWarningFn(dim: Handle, blocks: i32, seconds: i32) -> Status);
        callback!(/// 对单名玩家隐藏目标 / Hide from.
            HideFromFn(viewer: Handle, target: DataTarget) -> Status);
        callback!(/// 撤销本插件的隐藏 / Show to.
            ShowToFn(viewer: Handle, target: DataTarget) -> Status);
        callback!(/// 查询合并的隐藏状态 / Is hidden from.
            IsHiddenFromFn(viewer: Handle, target: DataTarget, out: *mut u8) -> Status);
        callback!(/// 查询自身隐藏标记 / Is hidden by me.
            IsHiddenByMeFn(viewer: Handle, target: DataTarget, out: *mut u8) -> Status);
        callback!(/// 统计本插件隐藏目标 / Hidden count.
            HiddenCountFn(viewer: Handle, out: *mut u32) -> Status);
        callback!(/// 还原本插件隐藏的目标 / Clear hidden.
            ClearHiddenFn(viewer: Handle, out: *mut u32) -> Status);
        callback!(/// 查询启用插件数 / Plugin count.
            PluginCountFn(out: *mut u32) -> Status);
        callback!(/// 按序读取插件标识 / Plugin id.
            PluginIdFn(index: u32, out: *mut TextBuffer) -> Status);
        callback!(/// 检查插件在线状态 / Plugin enabled.
            PluginEnabledFn(plugin: Str, out: *mut u8) -> Status);
        callback!(/// 发布版本化服务 / Register service.
            RegisterServiceFn(name: Str, version: u32) -> Status);
        callback!(/// 注销服务 / Unregister service.
            UnregisterServiceFn(name: Str) -> Status);
        callback!(/// 发现服务提供者 / Service provider.
            ServiceProviderFn(name: Str, out: *mut TextBuffer) -> Status);
        callback!(/// 读取服务版本 / Service version.
            ServiceVersionFn(name: Str, out: *mut u32) -> Status);
        callback!(/// 发送异步请求 / Service request.
            ServiceRequestFn(name: Str, version: u32, data: Str, ttl: u32, out: *mut u64) -> Status);
        callback!(/// 读取下一条待处理编号 / Service next.
            ServiceNextFn(name: Str, out: *mut u64) -> Status);
        callback!(/// 查询调用方 / Service sender.
            ServiceSenderFn(request: u64, out: *mut TextBuffer) -> Status);
        callback!(/// 读取请求内容 / Service payload.
            ServicePayloadFn(request: u64, out: *mut TextBuffer) -> Status);
        callback!(/// 提交答复 / Service reply.
            ServiceReplyFn(request: u64, data: Str) -> Status);
        callback!(/// 读取答复 / Service response.
            ServiceResponseFn(request: u64, out: *mut TextBuffer) -> Status);
        callback!(/// 取消或释放请求 / Service cancel.
            ServiceCancelFn(request: u64) -> Status);
        callback!(/// 查询排队数 / Service pending.
            ServicePendingFn(name: Str, out: *mut u32) -> Status);
        callback!(/// 打开或创建货币 / Open currency.
            OpenCurrencyFn(name: Str, decimals: u8) -> Status);
        callback!(/// 查询货币提供者 / Currency provider.
            CurrencyProviderFn(name: Str, out: *mut TextBuffer) -> Status);
        callback!(/// 读取货币精度 / Currency decimals.
            CurrencyDecimalsFn(name: Str, out: *mut u8) -> Status);
        callback!(/// 查询账户 / Account.
            AccountFn(name: Str, player: Uuid, out: *mut AccountInfo) -> Status);
        callback!(/// 查询余额 / Balance.
            BalanceFn(name: Str, player: Uuid, out: *mut i64) -> Status);
        callback!(/// 检查余额 / Can afford.
            CanAffordFn(name: Str, player: Uuid, amount: i64, out: *mut u8) -> Status);
        callback!(/// 入账 / Deposit.
            DepositFn(name: Str, player: Uuid, amount: i64, reference: u64, out: *mut u64) -> Status);
        callback!(/// 扣款 / Withdraw.
            WithdrawFn(name: Str, player: Uuid, amount: i64, reference: u64, out: *mut u64) -> Status);
        callback!(/// 转账 / Transfer.
            TransferFn(name: Str, from: Uuid, to: Uuid, amount: i64, reference: u64, out: *mut u64) -> Status);
        callback!(/// 按请求号核对交易 / Transaction id.
            TransactionIdFn(name: Str, reference: u64, out: *mut u64) -> Status);
        callback!(/// 统计账户数 / Currency accounts.
            CurrencyAccountsFn(name: Str, out: *mut u32) -> Status);
        callback!(/// 读取流通总额 / Currency supply.
            CurrencySupplyFn(name: Str, out: *mut i64) -> Status);
        // ---- 1.4 ----
        number!(/// 这一格不动，或恢复成真的；`snapshot_blocks` 里「读不到」也是它。0 是空气 / Leave this cell alone or restore the real one; the same value marks missing cells in `snapshot_blocks`. Zero is air.
            BLOCK_UNCHANGED: u64 = u64::MAX);
        number!(/// 潜行 / Sneaking.
            VIEW_SNEAKING: u32 = 1);
        number!(/// 疾跑 / Sprinting.
            VIEW_SPRINTING: u32 = 2);
        number!(/// 鞘翅滑翔 / Gliding.
            VIEW_GLIDING: u32 = 4);
        number!(/// 飞行 / Flying.
            VIEW_FLYING: u32 = 8);
        number!(/// 游泳 / Swimming.
            VIEW_SWIMMING: u32 = 16);
        number!(/// 着地 / On the ground.
            VIEW_ON_GROUND: u32 = 32);
        number!(/// 正在用物品 / Using an item.
            VIEW_USING_ITEM: u32 = 64);
        number!(/// 睡觉 / Sleeping.
            VIEW_SLEEPING: u32 = 128);
        record!(/// 玩家此刻的样子 / What a player is doing right now.
            PlayerView {
                /// 朝向 / Yaw.
                yaw: f32,
                /// 俯仰 / Pitch.
                pitch: f32,
                /// 快捷栏选中的格，0–8 / Selected hotbar slot, 0-8.
                selected_slot: i32,
                /// VIEW_* 位 / VIEW_* bits.
                flags: u32,
                /// 每刻位移 / Motion per tick.
                velocity: Velocity,
                /// 往返延迟，毫秒 / Round trip in milliseconds.
                latency_ms: i32,
                /// 眼睛离脚的高度 / Eye height above the feet.
                eye_height: f32,
            });
        number!(/// 客户端语言，如 zh_cn / Client language such as zh_cn.
            PLAYER_TEXT_LANGUAGE: u8 = 1);
        number!(/// 网络地址 / Network address.
            PLAYER_TEXT_ADDRESS: u8 = 2);
        number!(/// 连接时填的域名 / Host name the client connected to.
            PLAYER_TEXT_HOST: u8 = 3);
        number!(/// 客户端品牌 / Client brand.
            PLAYER_TEXT_BRAND: u8 = 4);
        record!(/// 名单里的一个人 / One player in the roster.
            PlayerRef {
                /// 持久身份 / Persistent identity.
                uuid: Uuid,
                /// 在线句柄，不在线是零 / Online handle or zero when offline.
                player: Handle,
                /// HIDE_* 位，显示不显示由插件定 / HIDE_* bits; whether to show them is up to you.
                hidden: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        record!(/// 重生点 / A spawn point.
            SpawnPoint {
                /// 位置 / Where.
                at: Location,
                /// 朝向 / Yaw.
                yaw: f32,
                /// 俯仰 / Pitch.
                pitch: f32,
            });
        number!(/// 身体和他发出的声音、粒子、方块动画 / The body with its sounds, particles and block animations.
            HIDE_BODY: u32 = 1);
        number!(/// 名单、选择器、补全、/list、服务器列表 / Tab list, selectors, suggestions, /list and the server list.
            HIDE_LISTED: u32 = 2);
        number!(/// 选敌、碰撞、压力板、捡东西、放方块遮挡、睡觉人数 / Targeting, collision, pressure plates, pickups, placement and the sleep count.
            HIDE_PHYSICAL: u32 = 4);
        number!(/// 进出、死亡、进度广播 / Join, quit, death and advancement messages.
            HIDE_ANNOUNCED: u32 = 8);
        number!(/// 背包 / Inventory.
            PART_INVENTORY: u32 = 1);
        number!(/// 末影箱 / Ender chest.
            PART_ENDER_CHEST: u32 = 2);
        number!(/// 经验 / Experience.
            PART_EXPERIENCE: u32 = 4);
        number!(/// 生命和饥饿 / Health and food.
            PART_HEALTH: u32 = 8);
        number!(/// 状态效果 / Status effects.
            PART_EFFECTS: u32 = 16);
        number!(/// 游戏模式 / Game mode.
            PART_GAME_MODE: u32 = 32);
        number!(/// 属性 / Attributes.
            PART_ATTRIBUTES: u32 = 64);
        number!(/// 位置和朝向 / Position and rotation.
            PART_LOCATION: u32 = 128);
        number!(/// 全部 / Everything.
            PART_ALL: u32 = 255);
        number!(/// 离线玩家的存档，owner 是 open_player 给的句柄 / An offline player's save; owner is the handle from open_player.
            DATA_PLAYER_FILE: u8 = 6);
        number!(/// 只知道 UUID 的玩家或实体：owner 是高位，pos.x、pos.y 是低位的高、低 32 位 / A player or entity known by UUID only: owner is the high word, pos.x and pos.y the halves of the low word.
            DATA_UUID: u8 = 7);
        number!(/// 设置队伍碰撞规则 / Set the team collision rule.
            TEAM_COLLISION: u8 = 16);
        number!(/// 设置能否看见隐身队友 / Set whether invisible teammates are visible.
            TEAM_SEE_INVISIBLE: u8 = 17);
        number!(/// 总是 / Always.
            NAME_TAG_ALWAYS: u8 = 0);
        number!(/// 从不 / Never.
            NAME_TAG_NEVER: u8 = 1);
        number!(/// 名牌：对别的队伍隐藏；碰撞：只推别的队伍 / Name tags hide from other teams; collision pushes other teams only.
            NAME_TAG_OTHER_TEAMS: u8 = 2);
        number!(/// 名牌：对本队隐藏；碰撞：只推本队 / Name tags hide from the own team; collision pushes the own team only.
            NAME_TAG_OWN_TEAM: u8 = 3);
        number!(/// 这一项不管 / Leave this rule alone.
            NAME_TAG_KEEP: u8 = 255);
        record!(/// 一个插件给玩家名牌加的一层 / One plugin's layer on a player's name tag.
            NameTag {
                /// 结构字节数 / Structure size.
                size: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 前缀 JSON，空串没有 / Prefix component or empty for none.
                prefix: Str,
                /// 后缀 JSON，空串没有 / Suffix component or empty for none.
                suffix: Str,
                /// 颜色 0–15，-1 不管 / Color 0-15, or -1 to leave it alone.
                color: i32,
                /// NAME_TAG_* / NAME_TAG_*.
                visibility: u8,
                /// NAME_TAG_* / NAME_TAG_*.
                collision: u8,
                /// 0、1 或 NAME_TAG_KEEP / 0, 1 or NAME_TAG_KEEP.
                see_invisible: u8,
                /// 保留，零 / Reserved, zero.
                reserved2: u8,
            });
        callback!(/// 读取朝向、姿态、速度和延迟 / Read rotation, posture, motion and latency.
            PlayerViewFn(player: Handle, out: *mut PlayerView, size: u32) -> Status);
        callback!(/// 读取语言、地址、域名或品牌，任何线程 / Read the language, address, host or brand on any thread.
            PlayerTextFn(player: Handle, what: u8, out: *mut TextBuffer) -> Status);
        callback!(/// 列出在线玩家，任何线程 / List online players on any thread.
            OnlinePlayersFn(out: *mut PlayerRef, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 按名字找人，先在线再查来过的，任何线程 / Find a player by name, online first, then known ones, on any thread.
            FindPlayerFn(name: Str, out: *mut PlayerRef) -> Status);
        callback!(/// 按 UUID 找人，任何线程 / Find a player by UUID on any thread.
            PlayerByUuidFn(uuid: Uuid, out: *mut PlayerRef) -> Status);
        callback!(/// 查来过的人最近的名字，任何线程 / Read the last known name on any thread.
            KnownNameFn(uuid: Uuid, out: *mut TextBuffer) -> Status);
        callback!(/// 切换快捷栏 / Change the selected hotbar slot.
            SetHeldSlotFn(player: Handle, slot: i32) -> Status);
        callback!(/// 允许或禁止飞行，speed 为 NaN 时不改 / Grant or revoke flight; a NaN speed leaves it unchanged.
            SetFlightFn(player: Handle, allowed: u8, flying: u8, speed: f32) -> Status);
        callback!(/// 让正死着的人重生，at 为空按官方规则找地方 / Respawn a dead player; null at uses the vanilla rules.
            RespawnFn(player: Handle, at: *const Location) -> Status);
        callback!(/// 列出全部状态效果 / List every active effect.
            EffectsFn(target: DataTarget, out: *mut MobEffect, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 把玩家的几部分存成带数据版本的 NBT，restore_player 读不回来的返回 REFUSED / Save parts of a player as versioned NBT, or REFUSED when restore_player could not read it back.
            CapturePlayerFn(player: Handle, parts: u32, data: *mut TextBuffer) -> Status);
        callback!(/// 把存下的几部分写回玩家 / Write saved parts back to a player.
            RestorePlayerFn(player: Handle, data: Bytes, parts: u32, user: u64, done: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        callback!(/// 读取床或重生锚记的点 / Read the bed or anchor spawn.
            PlayerSpawnFn(player: Handle, out: *mut SpawnPoint) -> Status);
        callback!(/// 设置或清除个人重生点 / Set or clear the personal spawn.
            SetPlayerSpawnFn(player: Handle, at: *const SpawnPoint, forced: u8) -> Status);
        callback!(/// 按 HIDE_* 隐身，0 是现身 / Hide a player by HIDE_* bits, zero to show.
            SetHiddenFn(player: Handle, what: u32) -> Status);
        callback!(/// 设置能否看见隐身的人 / Set whether a player sees hidden ones.
            SetSeesHiddenFn(viewer: Handle, sees: u8) -> Status);
        callback!(/// 设置自己这一层名牌，空指针撤掉 / Set your name tag layer, null to remove it.
            SetNameTagFn(player: Handle, tag: *const NameTag) -> Status);
        callback!(/// 设置列表里的次序，大的在前，缺省是 0 / Set the order in the tab list, higher first, zero by default.
            SetTabOrderFn(player: Handle, order: i32) -> Status);
        callback!(/// 打开离线玩家的存档 / Open an offline player's save.
            OpenPlayerFn(uuid: Uuid, user: u64, done: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        callback!(/// 关掉离线存档，可选存盘 / Close an offline save, optionally writing it.
            ClosePlayerFn(data: Handle, save: u8) -> Status);
        number!(/// 强制显示，不看距离和粒子设置 / Show regardless of distance and particle settings.
            PARTICLE_FORCE: u32 = 1);
        number!(/// 主音量 / Master.
            SOURCE_MASTER: u8 = 0);
        number!(/// 音乐 / Music.
            SOURCE_MUSIC: u8 = 1);
        number!(/// 唱片 / Records.
            SOURCE_RECORDS: u8 = 2);
        number!(/// 天气 / Weather.
            SOURCE_WEATHER: u8 = 3);
        number!(/// 方块 / Blocks.
            SOURCE_BLOCKS: u8 = 4);
        number!(/// 敌对生物 / Hostile creatures.
            SOURCE_HOSTILE: u8 = 5);
        number!(/// 友好生物 / Friendly creatures.
            SOURCE_NEUTRAL: u8 = 6);
        number!(/// 玩家 / Players.
            SOURCE_PLAYERS: u8 = 7);
        number!(/// 环境 / Ambient.
            SOURCE_AMBIENT: u8 = 8);
        number!(/// 语音 / Voice.
            SOURCE_VOICE: u8 = 9);
        number!(/// 界面 / Interface.
            SOURCE_UI: u8 = 10);
        record!(/// 一处粒子 / One particle burst.
            ParticlePoint {
                /// X / X.
                x: f64,
                /// Y / Y.
                y: f64,
                /// Z / Z.
                z: f64,
                /// X 散布 / X spread.
                dx: f32,
                /// Y 散布 / Y spread.
                dy: f32,
                /// Z 散布 / Z spread.
                dz: f32,
                /// 速度 / Speed.
                speed: f32,
                /// 个数 / Count.
                count: i32,
                /// 保留，零 / Reserved, zero.
                reserved: i32,
            });
        record!(/// 一格和要写的状态 / One cell and the state to write.
            BlockWrite {
                /// 位置 / Position.
                pos: BlockPos,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 方块状态或 BLOCK_UNCHANGED / Block state or BLOCK_UNCHANGED.
                state: Handle,
            });
        callback!(/// 发送标题、副标题和时间，-1 不改 / Send a title, subtitle and times, -1 to keep a time.
            TitleJsonFn(player: Handle, title: Str, subtitle: Str, fade_in: i32, stay: i32, fade_out: i32) -> Status);
        callback!(/// 清掉标题，可连时间一起还原 / Clear the title and optionally its times.
            ClearTitleFn(player: Handle, reset: u8) -> Status);
        callback!(/// 发送动作栏组件 / Send an action bar component.
            ActionBarJsonFn(player: Handle, text: Str) -> Status);
        callback!(/// 用组件写原因踢人 / Disconnect with a component reason.
            KickJsonFn(player: Handle, reason: Str) -> Status);
        callback!(/// 设置只给一个人看的侧栏，空标题撤掉 / Set one player's sidebar, empty title to remove it.
            SetSidebarFn(player: Handle, title: Str, lines: *const Str, count: u32) -> Status);
        callback!(/// 只改经验条的显示，-1 恢复 / Change only the displayed experience, -1 to restore.
            ShowExperienceFn(player: Handle, level: i32, progress: f32) -> Status);
        callback!(/// 给一个人看假方块 / Show blocks only one player sees.
            ShowBlocksFn(player: Handle, dim: Handle, cells: *const BlockWrite, count: u32) -> Status);
        callback!(/// 在一组点上显示粒子 / Show particles at a set of points.
            ParticlesAtFn(dim: Handle, options: Str, points: *const ParticlePoint, count: u32, viewers: *const Handle, viewer_count: u32, flags: u32) -> Status);
        callback!(/// 在一个位置播放声音 / Play a sound at a location.
            SoundAtFn(at: Location, sound: Str, source: u8, volume: f32, pitch: f32, viewers: *const Handle, viewer_count: u32) -> Status);
        callback!(/// 推送资源包 / Push a resource pack.
            SendResourcePackFn(player: Handle, id: Uuid, url: Str, sha1: Str, required: u8, prompt: Str) -> Status);
        callback!(/// 撤掉资源包，零 UUID 撤掉全部 / Remove a pack, a zero UUID removes all.
            RemoveResourcePackFn(player: Handle, id: Uuid) -> Status);
        number!(/// 按 xyz 算击退方向 / Knock back away from xyz.
            DAMAGE_FROM: u32 = 1);
        number!(/// 不击退 / No knockback.
            DAMAGE_NO_KNOCKBACK: u32 = 2);
        number!(/// 无视受伤冷却 / Ignore the damage cooldown.
            DAMAGE_IGNORE_COOLDOWN: u32 = 4);
        record!(/// 一次伤害的来源 / Where damage comes from.
            DamageSpec {
                /// 结构字节数 / Structure size.
                size: u32,
                /// 伤害类型编号 / Damage type ID.
                damage_type: i32,
                /// 造成者或零 / Causing entity or zero.
                attacker: Handle,
                /// 直接命中者或零 / Direct entity or zero.
                direct: Handle,
                /// 来源 X / Source X.
                x: f64,
                /// 来源 Y / Source Y.
                y: f64,
                /// 来源 Z / Source Z.
                z: f64,
                /// DAMAGE_* 位 / DAMAGE_* bits.
                flags: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        number!(/// 按碰撞箱 / Use collision shapes.
            RAY_COLLIDER: u32 = 0);
        number!(/// 按轮廓 / Use outline shapes.
            RAY_OUTLINE: u32 = 1);
        number!(/// 液体也算 / Stop at fluids too.
            RAY_FLUIDS: u32 = 2);
        record!(/// 射线打中的方块 / A block hit by a ray.
            BlockHit {
                /// 方块 / Block.
                pos: BlockPos,
                /// 面，没打中是 -1 / Face, or -1 on a miss.
                face: i32,
                /// 交点 X / Hit X.
                x: f64,
                /// 交点 Y / Hit Y.
                y: f64,
                /// 交点 Z / Hit Z.
                z: f64,
                /// 方块状态 / Block state.
                state: Handle,
                /// 离起点多远 / Distance from the origin.
                distance: f64,
            });
        number!(/// 连坐骑整棵树一起 / Bring the whole vehicle tree.
            TELEPORT_VEHICLE: u32 = 1);
        number!(/// 连牵着的（10 格内）一起 / Bring leashed mobs within 10 blocks.
            TELEPORT_LEASHED: u32 = 2);
        number!(/// 在目标附近找能站的地方 / Find a standable spot near the target.
            TELEPORT_SAFE: u32 = 4);
        callback!(/// 按 NBT 生成实体，乘客也行 / Spawn an entity from NBT, passengers included.
            SpawnEntityDataFn(kind: i32, at: Location, yaw: f32, pitch: f32, nbt: Bytes, out: *mut Handle) -> Status);
        callback!(/// 读取实体的完整 NBT / Read an entity's full NBT.
            EntityDataFn(entity: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 合并实体 NBT，不许改 UUID、位置和乘客 / Merge entity NBT except UUID, position and passengers.
            MergeEntityDataFn(entity: Handle, nbt: Bytes) -> Status);
        callback!(/// 设置朝向，NaN 不改 / Set rotation, NaN keeps a value.
            SetEntityRotationFn(entity: Handle, yaw: f32, pitch: f32, head_yaw: f32) -> Status);
        callback!(/// 造成伤害，和 /damage 同一条路 / Deal damage the way /damage does.
            DamageFn(target: DataTarget, amount: f32, spec: *const DamageSpec, dealt: *mut f32) -> Status);
        callback!(/// 在现有速度上加 / Add to the current motion.
            PushFn(target: DataTarget, by: Velocity) -> Status);
        callback!(/// 找线段上第一个方块 / Find the first block on a segment.
            RaycastBlockFn(from: Location, to: Location, flags: u32, out: *mut BlockHit) -> Status);
        callback!(/// 这个身位在那里站不站得下 / Whether this body fits at a location.
            IsFreeFn(body: DataTarget, at: Location, out: *mut u8) -> Status);
        callback!(/// 传送玩家或实体，跨岛跨维度 / Teleport a player or entity across islands and dimensions.
            TeleportFn(who: DataTarget, to: Location, yaw: f32, pitch: f32, flags: u32, user: u64, done: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        callback!(/// 骑上去，零是下来 / Mount a vehicle, zero to dismount.
            MountFn(rider: DataTarget, vehicle: Handle) -> Status);
        callback!(/// 骑着什么 / What it is riding.
            VehicleOfFn(rider: DataTarget, out: *mut Handle) -> Status);
        callback!(/// 列出乘客 / List passengers.
            PassengersOfFn(vehicle: Handle, out: *mut DataTarget, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 列出牵着的生物 / List leashed mobs.
            LeashedByFn(holder: DataTarget, out: *mut Handle, capacity: u32, count: *mut u32) -> Status);
        number!(/// 要么全放要么不动 / Place everything or nothing.
            GIVE_ALL_OR_NOTHING: u8 = 1);
        number!(/// 放不下的掉在脚边 / Drop what does not fit.
            GIVE_DROP_REST: u8 = 2);
        number!(/// 不够就一件不拿 / Take nothing unless there is enough.
            TAKE_ALL_OR_NOTHING: u8 = 1);
        callback!(/// 往玩家或容器里放东西 / Put items into a player or container.
            GiveItemFn(target: DataTarget, item: Handle, count: i32, flags: u8, left: *mut i32) -> Status);
        callback!(/// 按样品拿走东西 / Take items matching a sample.
            TakeItemsFn(target: DataTarget, sample: Handle, count: i32, flags: u8, taken: *mut i32) -> Status);
        callback!(/// 数有多少、还放得下多少 / Count matching items and free room.
            CountItemsFn(target: DataTarget, sample: Handle, count: *mut i32, room: *mut i32) -> Status);
        callback!(/// 掉一件物品，可以只许一个人捡 / Drop an item, optionally for one owner.
            DropItemFn(at: Location, item: Handle, velocity: *const Velocity, owner: *const Uuid, out: *mut Handle) -> Status);
        callback!(/// 设置冷却，0 清掉 / Set a cooldown, zero clears it.
            SetCooldownFn(player: Handle, group: Str, ticks: i32) -> Status);
        callback!(/// 读取剩余冷却 / Read the remaining cooldown.
            CooldownFn(player: Handle, group: Str, left: *mut i32) -> Status);
        callback!(/// 按官方公式给经验点 / Give experience points by the vanilla rules.
            GiveExperienceFn(player: Handle, points: i32) -> Status);
        callback!(/// 磨损一格里的物品 / Wear the item in a slot.
            DamageItemFn(player: Handle, slot: i32, amount: i32) -> Status);
        callback!(/// 抽一次战利品表 / Roll a loot table.
            RollLootFn(table: Str, at: Location, killer: Handle, tool: Handle, seed: u64, items: *mut Handle, capacity: u32, count: *mut u32) -> Status);
        number!(/// 保留物品 / Keep items.
            DEATH_KEEP_ITEMS: u32 = 1);
        number!(/// 保留经验 / Keep experience.
            DEATH_KEEP_EXPERIENCE: u32 = 2);
        number!(/// 物品直接消失 / Items vanish.
            DEATH_VANISH_ITEMS: u32 = 4);
        number!(/// 立刻重生 / Respawn immediately.
            DEATH_RESPAWN_NOW: u32 = 8);
        callback!(/// 复制攻击用的物品 / Copy the weapon of this attack.
            EventWeaponFn(item: *mut Handle) -> Status);
        callback!(/// 复制事件里的一件物品，带组件 / Copy one item of the event with its components.
            EventItemCopyFn(index: u32, item: *mut Handle) -> Status);
        callback!(/// 换掉事件的物品，最多 64 件 / Replace the event's items, at most 64.
            SetEventItemCopiesFn(items: *const Handle, count: u32) -> Status);
        callback!(/// 复制合成材料格 / Copy one ingredient cell.
            EventGridFn(index: u32, item: *mut Handle) -> Status);
        callback!(/// 换掉成品，0 清空 / Replace the result, zero clears it.
            SetEventResultFn(item: Handle) -> Status);
        callback!(/// 换掉告示牌的四行 / Replace the four sign lines.
            SetEventSignLinesFn(lines: *const Str, count: u32) -> Status);
        callback!(/// 换掉击退或速度，每轴 ±10 / Replace knockback or velocity, within 10 per axis.
            SetEventVectorFn(x: f64, y: f64, z: f64) -> Status);
        callback!(/// 决定死亡以后怎么办 / Choose what happens after death.
            SetDeathOutcomeFn(flags: u32) -> Status);
        callback!(/// 这句话只发给这些人 / Send this chat to these players only.
            ChatRecipientsFn(players: *const Handle, count: u32) -> Status);
        callback!(/// 只换显示的正文，签名照走 / Replace the displayed body and keep the signature.
            ChatContentFn(json: Str) -> Status);
        callback!(/// 把广播换成别的话 / Replace the announcement text.
            SetEventTextFn(json: Str) -> Status);
        callback!(/// 用组件写拒绝登录的原因 / Set the login refusal as a component.
            DenyLoginJsonFn(json: Str) -> Status);
        number!(/// 只读 / Read only.
            SLOT_LOCKED: u8 = 0);
        number!(/// 可以拿走 / May be taken.
            SLOT_TAKE: u8 = 1);
        number!(/// 可以放进来 / May be filled.
            SLOT_PLACE: u8 = 2);
        number!(/// 拿和放都行 / May be taken and filled.
            SLOT_FREE: u8 = 3);
        record!(/// 窗口里的一格 / One window slot.
            WindowSlot {
                /// 物品副本，零为空 / Stack copy or zero.
                item: Handle,
                /// SLOT_* / SLOT_*.
                rule: u8,
                /// 保留，零 / Reserved, zero.
                reserved: u8,
                /// 保留，零 / Reserved, zero.
                reserved2: u16,
                /// 保留，零 / Reserved, zero.
                reserved3: u32,
            });
        record!(/// 改窗口里的一格 / A change to one window slot.
            WindowEdit {
                /// 格号 / Slot.
                slot: i32,
                /// SLOT_* / SLOT_*.
                rule: u8,
                /// 保留，零 / Reserved, zero.
                reserved: u8,
                /// 保留，零 / Reserved, zero.
                reserved2: u16,
                /// 物品副本，零为空 / Stack copy or zero.
                item: Handle,
            });
        number!(/// 箱子，9–54 格 / Chest with 9-54 slots.
            WINDOW_CHEST: u8 = 0);
        number!(/// 漏斗，5 格 / Hopper with 5 slots.
            WINDOW_HOPPER: u8 = 1);
        number!(/// 发射器，9 格 / Dispenser with 9 slots.
            WINDOW_DISPENSER: u8 = 2);
        number!(/// 铁砧，3 格，能读改名框 / Anvil with 3 slots and a text field.
            WINDOW_ANVIL: u8 = 3);
        number!(/// 锁住自己的背包 / Lock the player's own inventory.
            WINDOW_LOCK_INVENTORY: u8 = 1);
        number!(/// 点自己背包也上报 / Report clicks in the own inventory.
            WINDOW_REPORT_INVENTORY: u8 = 2);
        number!(/// 关窗前读格子只是看，崩服后仍还给玩家 / Reading a slot before the close records nothing, so a crash still returns it.
            WINDOW_SETTLE_ON_CLOSE: u8 = 4);
        record!(/// 要打开的窗口 / A window to open.
            WindowSpec {
                /// 结构字节数 / Structure size.
                size: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 标题 JSON / Title component.
                title: Str,
                /// WINDOW_* 种类 / WINDOW_* kind.
                kind: u8,
                /// WINDOW_LOCK_INVENTORY、WINDOW_REPORT_INVENTORY、WINDOW_SETTLE_ON_CLOSE 相加 / Sum of WINDOW_LOCK_INVENTORY, WINDOW_REPORT_INVENTORY and WINDOW_SETTLE_ON_CLOSE.
                flags: u8,
                /// 保留，零 / Reserved, zero.
                reserved2: u16,
                /// 格数 / Slot count.
                count: u32,
                /// 各格 / Slots.
                slots: *const WindowSlot,
                /// 插件自有值 / Plugin cookie.
                user: u64,
            });
        record!(/// 商人的一笔交易 / One merchant offer.
            Offer {
                /// 第一种付款 / First payment.
                first: Handle,
                /// 第二种付款，零为没有 / Second payment or zero.
                second: Handle,
                /// 卖出的物品 / Item sold.
                result: Handle,
                /// 最多成交次数 / Trades before it locks.
                max_uses: i32,
                /// 每笔给玩家的经验 / Experience per trade.
                experience: i32,
            });
        callback!(/// 打开自定义窗口 / Open a custom window.
            OpenWindowFn(player: Handle, spec: *const WindowSpec, window: *mut i32) -> Status);
        callback!(/// 复制窗口里的一格 / Copy one window slot.
            WindowItemFn(player: Handle, window: i32, slot: i32, item: *mut Handle) -> Status);
        callback!(/// 改窗口里的几格 / Change window slots.
            SetWindowSlotsFn(player: Handle, window: i32, edits: *const WindowEdit, count: u32) -> Status);
        callback!(/// 读铁砧窗口改名框的字 / Read the text typed in an anvil window.
            WindowTextFn(player: Handle, window: i32, out: *mut TextBuffer) -> Status);
        callback!(/// 关窗口，0 是不管开着什么 / Close a window, zero closes any.
            CloseWindowFn(player: Handle, window: i32) -> Status);
        callback!(/// 打开商人窗口 / Open a merchant window.
            OpenMerchantFn(player: Handle, title: Str, offers: *const Offer, count: u32, user: u64, window: *mut i32) -> Status);
        number!(/// 只写、记光照、发给客户端、标记存盘 / Write, light, send and save only.
            EDIT_QUIET: u32 = 0);
        number!(/// 通知邻居 / Notify neighbors.
            EDIT_NEIGHBORS: u32 = 1);
        number!(/// 重算自己和邻居的形状 / Update own and neighbor shapes.
            EDIT_SHAPES: u32 = 2);
        number!(/// 放置和移除回调 / Run placement and removal callbacks.
            EDIT_CALLBACKS: u32 = 4);
        number!(/// 和 write_block 一样 / Same as write_block.
            EDIT_ALL: u32 = 7);
        record!(/// 维度的固定资料 / Fixed facts about a dimension.
            DimensionInfo {
                /// 最低 Y / Lowest Y.
                min_y: i32,
                /// 高度 / Height.
                height: i32,
                /// 海平面 / Sea level.
                sea_level: i32,
                /// 有没有顶 / Has a ceiling.
                has_ceiling: u8,
                /// 有没有天光 / Has skylight.
                has_skylight: u8,
                /// 保留，零 / Reserved, zero.
                reserved: u16,
                /// 坐标比例 / Coordinate scale.
                coordinate_scale: f64,
                /// 难度 0–3 / Difficulty 0-3.
                difficulty: i32,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
                /// 世界种子 / World seed.
                seed: i64,
            });
        number!(/// 空气 / Air.
            BLOCK_IS_AIR: u32 = 1);
        number!(/// 实心 / Solid.
            BLOCK_IS_SOLID: u32 = 2);
        number!(/// 整格碰撞 / Full collision cube.
            BLOCK_IS_FULL: u32 = 4);
        number!(/// 可替换 / Replaceable.
            BLOCK_IS_REPLACEABLE: u32 = 8);
        number!(/// 流体 / Fluid.
            BLOCK_IS_FLUID: u32 = 16);
        number!(/// 含水 / Waterlogged.
            BLOCK_IS_WATERLOGGED: u32 = 32);
        number!(/// 有方块实体 / Has a block entity.
            BLOCK_HAS_ENTITY: u32 = 64);
        number!(/// 要支撑 / Needs support.
            BLOCK_NEEDS_SUPPORT: u32 = 128);
        number!(/// 受重力 / Falls.
            BLOCK_FALLS: u32 = 256);
        number!(/// 会伤人 / Hurts entities.
            BLOCK_HURTS: u32 = 512);
        record!(/// 一个方块状态的固定资料 / Fixed facts about a block state.
            BlockInfo {
                /// BLOCK_* 位 / BLOCK_* bits.
                flags: u32,
                /// 方块注册号 / Block registry ID.
                block: i32,
                /// 这种方块的第一个状态 / First state of this block.
                first_state: Handle,
                /// 这种方块有几个状态 / Number of states.
                state_count: u32,
                /// 地图颜色编号 / Map color ID.
                map_color: i32,
                /// 发光亮度 / Light emission.
                light: i32,
                /// 硬度，-1 挖不动 / Hardness, -1 is unbreakable.
                hardness: f32,
                /// 抗爆 / Blast resistance.
                blast_resistance: f32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        record!(/// 结构模板的概要 / Summary of a structure template.
            StructureInfo {
                /// 尺寸 / Dimensions.
                extent: BlockPos,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 格数 / Cells.
                blocks: u64,
                /// 方块实体数 / Block entities.
                block_entities: u32,
                /// 实体数 / Entities.
                entities: u32,
                /// 数据版本 / Data version.
                data_version: i32,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
            });
        number!(/// 连实体一起 / Include entities.
            CAPTURE_ENTITIES: u32 = 1);
        number!(/// 先清掉那片原有的实体，玩家除外 / Remove existing entities there first, except players.
            PLACE_CLEAR_ENTITIES: u32 = 1);
        number!(/// 带模板里的实体 / Place the template's entities.
            PLACE_ENTITIES: u32 = 2);
        number!(/// 模板里的空气不写 / Skip the template's air.
            PLACE_SKIP_AIR: u32 = 4);
        number!(/// 就地写完，整片都要在本岛 / Finish now; the whole area must be on this island.
            PLACE_NOW: u32 = 8);
        number!(/// 只写裁剪范围内的 / Write only inside the clip box.
            PLACE_CLIP: u32 = 16);
        record!(/// 怎么放一个结构 / How to place a structure.
            PlaceSpec {
                /// 结构字节数 / Structure size.
                size: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 模板最低角放在哪 / Where the template's lowest corner goes.
                at: BlockPos,
                /// 顺时针几个 90°，0–3 / Clockwise quarter turns, 0-3.
                rotation: u8,
                /// 0 不、1 左右、2 前后 / 0 none, 1 left-right, 2 front-back.
                mirror: u8,
                /// 保留，零 / Reserved, zero.
                reserved2: u16,
                /// EDIT_* 位 / EDIT_* bits.
                edit: u32,
                /// PLACE_* 位 / PLACE_* bits.
                flags: u32,
                /// 世界坐标，含 / Inclusive world corner.
                clip_min: BlockPos,
                /// 世界坐标，不含 / Exclusive world corner.
                clip_max: BlockPos,
            });
        record!(/// 本插件的一张区块票 / One of your chunk tickets.
            ChunkTicket {
                /// 票句柄 / Ticket handle.
                ticket: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 区块 X / Chunk X.
                x: i32,
                /// 区块 Z / Chunk Z.
                z: i32,
                /// 半径，区块 / Radius in chunks.
                radius: i32,
                /// TICKET_* / TICKET_*.
                level: u8,
                /// 写进存档 / Saved with the world.
                persist: u8,
                /// 保留，零 / Reserved, zero.
                reserved: u16,
            });
        number!(/// 只加载 / Load only.
            TICKET_LOAD: u8 = 0);
        number!(/// 方块照走 / Tick blocks.
            TICKET_BLOCKS: u8 = 1);
        number!(/// 实体也走 / Tick entities too.
            TICKET_ENTITIES: u8 = 2);
        number!(/// 报告玩家进出 / Report players crossing.
            WATCH_CROSSING: u32 = 1);
        number!(/// 进出之前问，可以拒绝 / Ask before crossing and allow a veto.
            WATCH_ASK: u32 = 2);
        number!(/// 只给 listen_in 圈范围 / Only bounds listen_in.
            WATCH_LISTEN_ONLY: u32 = 4);
        record!(/// 已发布的运行状况 / Published server health.
            ServerMetrics {
                /// 实际 TPS / Actual TPS.
                tps: f64,
                /// 平均每刻毫秒 / Mean milliseconds per tick.
                mean_mspt: f64,
                /// 最长每刻毫秒 / Peak milliseconds per tick.
                peak_mspt: f64,
                /// 目标 TPS / Target TPS.
                target_tps: f64,
                /// 在线人数 / Online players.
                players: u32,
                /// 人数上限 / Player limit.
                max_players: u32,
                /// 岛数 / Islands.
                islands: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 开服以来的刻数 / Ticks since start.
                uptime_ticks: i64,
                /// 1 是很久没更新 / 1 when not updated for a while.
                stale: u32,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
            });
        record!(/// 一段 16³ 的方块。值从低位起排，不跨 64 位，顺序是 y、z、x / One 16-cube of blocks. Values fill each word from the low bit without straddling, in y, z, x order.
            SectionView {
                /// 调色板 / Palette.
                palette: *const Handle,
                /// 调色板项数 / Palette length.
                palette_count: u32,
                /// 每格几位，0 表示整段都是第一项 / Bits per cell, zero when the whole section is entry 0.
                bits: u32,
                /// 打包数据 / Packed data.
                data: *const u64,
                /// 打包数据有几个 64 位 / Number of 64-bit words.
                data_count: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        record!(/// 一个方块实体 / One block entity.
            BlockEntityView {
                /// 世界坐标 / World position.
                pos: BlockPos,
                /// 种类编号 / Block entity type ID.
                kind: i32,
                /// 无名 NBT 复合标签 / Unnamed NBT compound.
                nbt: Bytes,
            });
        record!(/// 一块区块的只读副本，只在回调内有效 / A read-only chunk copy valid for one callback.
            ChunkView {
                /// 结构字节数 / Structure size.
                size: u32,
                /// 区块 X / Chunk X.
                x: i32,
                /// 区块 Z / Chunk Z.
                z: i32,
                /// 最低段的 Y / Lowest section Y.
                min_section: i32,
                /// 从低到高各段 / Sections from the bottom.
                sections: *const SectionView,
                /// 段数 / Number of sections.
                section_count: u32,
                /// 方块实体数 / Number of block entities.
                block_entity_count: u32,
                /// 四张高度图连着放，按 HEIGHT_* 的顺序，每张 z、x 共 256 项 / Four heightmaps in HEIGHT_* order, 256 z, x entries each.
                heightmaps: *const i32,
                /// 方块实体 / Block entities.
                block_entities: *const BlockEntityView,
                /// 实体数 / Number of entities.
                entity_count: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        callback!(/// 后台线程上收到一块副本，没有这块时 view 为空 / Receive a chunk copy on a background thread; null view when there is none.
            ChunkViewFn(view: *const ChunkView, user: u64) -> Status);
        callback!(/// 两座岛合并时把一个槽两边的值并成一个 / Combine one slot's two values when islands merge.
            MergeFn(slot: u64, kept: Str, dropped: Str, out: *mut TextBuffer, user: u64) -> Status);
        number!(/// 没加载就读盘，不放进世界 / Read unloaded chunks from disk without loading them.
            READ_FROM_DISK: u32 = 1);
        number!(/// 盘上没有就生成 / Generate chunks missing from disk.
            READ_GENERATE: u32 = 2);
        callback!(/// 读取维度名，任何线程 / Read a dimension key on any thread.
            DimensionKeyFn(dim: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 按名字找维度，任何线程 / Find a dimension by key on any thread.
            FindDimensionFn(key: Str, out: *mut Handle) -> Status);
        callback!(/// 列出维度，任何线程 / List dimensions on any thread.
            DimensionsFn(out: *mut Handle, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 读取维度资料，任何线程 / Read dimension facts on any thread.
            DimensionInfoFn(dim: Handle, out: *mut DimensionInfo, size: u32) -> Status);
        callback!(/// 读取游戏规则 / Read a game rule.
            GameRuleFn(dim: Handle, name: Str, out: *mut TextBuffer) -> Status);
        callback!(/// 修改游戏规则 / Change a game rule.
            SetGameRuleFn(dim: Handle, name: Str, value: Str) -> Status);
        callback!(/// 读取世界出生点 / Read the world spawn.
            WorldSpawnFn(out: *mut SpawnPoint) -> Status);
        callback!(/// 设置世界出生点 / Set the world spawn.
            SetWorldSpawnFn(at: SpawnPoint) -> Status);
        callback!(/// 读取方块状态的固定资料，任何线程 / Read block state facts on any thread.
            BlockInfoFn(state: Handle, out: *mut BlockInfo, size: u32) -> Status);
        callback!(/// 旋转或镜像方块状态，任何线程 / Rotate or mirror a block state on any thread.
            TurnStateFn(state: Handle, rotation: u8, mirror: u8, out: *mut Handle) -> Status);
        callback!(/// 列出一片里的方块实体 / List block entities in a box.
            BlockEntitiesInFn(area: Area, out: *mut BlockPos, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 用一种状态填满 / Fill a box with one state.
            FillBlocksFn(area: Area, state: Handle, only: *const Handle, only_count: u32, edit: u32, changed: *mut u32) -> Status);
        callback!(/// 按快照的顺序写一片 / Write a box in snapshot order.
            WriteAreaFn(area: Area, states: *const Handle, count: u32, edit: u32, changed: *mut u32) -> Status);
        callback!(/// 写零散的格 / Write scattered cells.
            WriteBlocksFn(dim: Handle, cells: *const BlockWrite, count: u32, edit: u32, written: *mut u32) -> Status);
        callback!(/// 把一片抓成模板 / Capture a box as a template.
            CaptureStructureFn(area: Area, flags: u32, out: *mut Handle) -> Status);
        callback!(/// 解码官方结构文件，任何线程 / Decode a vanilla structure file on any thread.
            DecodeStructureFn(nbt: Bytes, out: *mut Handle) -> Status);
        callback!(/// 编码成官方结构文件，任何线程 / Encode a vanilla structure file on any thread.
            EncodeStructureFn(structure: Handle, out: *mut TextBuffer) -> Status);
        callback!(/// 读取模板概要，任何线程 / Read a template summary on any thread.
            StructureInfoFn(structure: Handle, out: *mut StructureInfo, size: u32) -> Status);
        callback!(/// 释放模板，任何线程 / Free a template on any thread.
            FreeStructureFn(structure: Handle) -> Status);
        callback!(/// 放置模板，缺省分多刻写 / Place a template, spread over ticks by default.
            PlaceStructureFn(structure: Handle, spec: *const PlaceSpec, user: u64, done: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        callback!(/// 设置群系，按 4×4×4 对齐 / Set biomes on the 4-block grid.
            SetBiomeFn(area: Area, biome: u32, changed: *mut u32) -> Status);
        callback!(/// 等一片区块到齐 / Wait until chunks are loaded.
            WhenLoadedFn(dim: Handle, x: i32, z: i32, radius: i32, timeout: u32, ticket: *mut Handle, user: u64, done: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        callback!(/// 申请带半径和档位的区块票 / Acquire a ticket with a radius and level.
            AcquireChunkTicketAtFn(dim: Handle, x: i32, z: i32, radius: i32, level: u8, persist: u8, out: *mut Handle) -> Status);
        callback!(/// 列出自己的区块票 / List your chunk tickets.
            ChunkTicketsFn(out: *mut ChunkTicket, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 登记一片区域 / Watch a region.
            WatchRegionFn(area: Area, flags: u32, user: u64, out: *mut Handle) -> Status);
        callback!(/// 撤掉区域 / Stop watching a region.
            UnwatchRegionFn(region: Handle) -> Status);
        callback!(/// 只听自己区域里的事件，只在 on_load / Listen inside your regions only, during on_load.
            ListenInFn(kind: u16, priority: u8, flags: u8, call: Option<ListenerFn>, user: u64) -> Status);
        callback!(/// 要哪些原因的方块变化，只在 on_load / Choose the causes of reported block changes, during on_load.
            WatchBlocksFn(causes: u32) -> Status);
        callback!(/// 新建一张地图 / Create a map.
            CreateMapFn(id: *mut i32) -> Status);
        callback!(/// 画地图 / Paint a map.
            PaintMapFn(id: i32, x: u8, y: u8, w: u8, h: u8, colors: Bytes) -> Status);
        callback!(/// 只给一个人看的地图画面 / Send map pixels to one player.
            SendMapFn(player: Handle, id: i32, x: u8, y: u8, w: u8, h: u8, colors: Bytes) -> Status);
        callback!(/// 这一刻还剩多少微秒 / Microseconds left in this island's tick.
            IslandTimeLeftFn(micros: *mut u32) -> Status);
        callback!(/// 读取运行状况，任何线程 / Read server health on any thread.
            ServerMetricsFn(out: *mut ServerMetrics, size: u32) -> Status);
        callback!(/// 后台读一块区块 / Read a chunk in the background.
            ReadChunkFn(dim: Handle, x: i32, z: i32, flags: u32, call: Option<ChunkViewFn>, user: u64) -> Status);
        callback!(/// 丢掉一块，下次重新生成 / Drop a chunk so it generates again.
            RegenerateChunkFn(dim: Handle, x: i32, z: i32, user: u64, done: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        number!(/// 玩家 / Player.
            SENDER_PLAYER: u32 = 1);
        number!(/// 控制台 / Console.
            SENDER_CONSOLE: u32 = 2);
        number!(/// RCON / RCON.
            SENDER_RCON: u32 = 3);
        number!(/// 命令方块 / Command block.
            SENDER_COMMAND_BLOCK: u32 = 4);
        number!(/// 函数 / Function.
            SENDER_FUNCTION: u32 = 5);
        number!(/// 实体 / Entity.
            SENDER_ENTITY: u32 = 6);
        record!(/// 谁在执行命令 / Who runs the command.
            SenderInfo {
                /// SENDER_* / SENDER_*.
                kind: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 玩家或零 / Player or zero.
                player: Handle,
                /// 实体或零 / Entity or zero.
                entity: Handle,
                /// 权限等级 / Permission level.
                level: u32,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
                /// 执行位置 / Where it runs.
                location: Location,
            });
        number!(/// 权限提供者没有意见，按登记的缺省等级算 / The provider has no opinion; use the registered default level.
            PERMISSION_DEFAULT: u8 = 2);
        callback!(/// 回给执行命令的人 / Answer whoever ran the command.
            ReplyFn(text: Str) -> Status);
        callback!(/// 读取执行命令的来源 / Read the command sender.
            SenderInfoFn(out: *mut SenderInfo, size: u32) -> Status);
        callback!(/// 排一条命令，结果值作为 done 的第一个参数 / Queue a command; done gets the result value as its first argument.
            RunCommandFn(as_player: Handle, level: u8, line: Str, user: u64, done: Option<TaskFn>) -> Status);
        callback!(/// 列出权限节点，任何线程 / List permission nodes on any thread.
            PermissionNodeAtFn(index: u32, name: *mut TextBuffer, level: *mut u8) -> Status);
        callback!(/// 重发命令树，0 是所有人 / Resend the command tree, zero for everyone.
            RefreshCommandsFn(player: Handle) -> Status);
        callback!(/// 短名归插件，只在 on_load / Take over a vanilla command name during on_load.
            OverrideCommandFn(root: Str) -> Status);
        record!(/// 一个账户和余额 / One account and its balance.
            AccountRow {
                /// 账户所有者 / Account owner.
                player: Uuid,
                /// 余额 / Balance.
                balance: i64,
            });
        callback!(/// 在回调里写回信 / Write the answer inside the callback.
            ServiceAnswerFn(output: *mut u8, text: Str) -> Status);
        callback!(/// 答复别的插件的同步调用 / Answer another plugin's synchronous call.
            ServiceCallFn(caller: Str, request: Str, answer: ServiceAnswerFn, output: *mut u8, user: u64) -> Status);
        callback!(/// 授权别的插件记账，* 是全部 / Let another plugin post entries, * for all.
            ShareCurrencyFn(name: Str, plugin: Str) -> Status);
        callback!(/// 按余额排名，写最多 capacity 行，count 是写了几行 / Rank accounts by balance, writing up to capacity rows with count set to the rows written.
            CurrencyTopFn(name: Str, offset: u32, out: *mut AccountRow, capacity: u32, count: *mut u32) -> Status);
        callback!(/// 等账本落盘，只在后台任务里 / Wait for the ledger to reach disk, in background tasks only.
            SyncCurrencyFn(name: Str) -> Status);
        callback!(/// 发布可同步调用的服务 / Offer a synchronous service.
            ProvideCallFn(name: Str, version: u32, call: Option<ServiceCallFn>, user: u64) -> Status);
        callback!(/// 同步调用别的插件 / Call another plugin synchronously.
            CallServiceFn(name: Str, version: u32, request: Str, reply: *mut TextBuffer) -> Status);
        number!(/// 没加载 / Not loaded.
            RETIRED_NOT_LOADED: u8 = 1);
        number!(/// 不在线 / Offline.
            RETIRED_OFFLINE: u8 = 2);
        number!(/// 被拒绝 / Refused.
            RETIRED_REFUSED: u8 = 3);
        number!(/// 被后来的一次替换 / Replaced by a later one.
            RETIRED_REPLACED: u8 = 4);
        number!(/// 超时 / Timed out.
            RETIRED_TIMEOUT: u8 = 5);
        number!(/// 目标没了 / Target gone.
            RETIRED_GONE: u8 = 6);
        number!(/// 关服或插件停用 / Server stopping or plugin disabled.
            RETIRED_STOPPING: u8 = 7);
        callback!(/// 取一个能从别的线程用的句柄 / Get a handle usable from other threads.
            RemoteFn(out: *mut Handle) -> Status);
        callback!(/// 从任何线程排任务 / Schedule a task from any thread.
            RemoteScheduleFn(remote: Handle, plan: TaskPlan, task: Task) -> Status);
        callback!(/// 从任何线程写日志 / Log from any thread.
            RemoteLogFn(remote: Handle, level: u8, text: Str) -> Status);
        callback!(/// 把几名玩家的岛合在一起借一次 / Borrow the islands of several players together.
            RunTogetherFn(players: *const Uuid, count: u32, delay: u32, user: u64, call: Option<TaskFn>, retired: Option<TaskFn>) -> Status);
        callback!(/// 为什么没办成，只在 retired 里 / Why it did not happen, inside retired only.
            RetireReasonFn(out: *mut u8) -> Status);
        callback!(/// 这条线程上最近一次失败的原因 / Why the last call on this thread failed.
            LastErrorFn(out: *mut TextBuffer) -> Status);
        callback!(/// 合岛时怎么并一个槽，只在 on_load / How to combine a slot when islands merge, during on_load.
            OnIslandsMergedFn(slot: u64, call: Option<MergeFn>, user: u64) -> Status);
        callback!(/// 跟着世界走的数据目录，on_load 里只能读 / Your data directory inside the world, read-only during on_load.
            WorldDirectoryFn(out: *mut TextBuffer) -> Status);
        record!(/// 宿主函数表，只在末尾追加 / Append-only host function table.
            HostTable {
                /// 结构字节数 / Structure size.
                size: u32,
                /// ABI 小版本 / ABI minor version.
                abi_minor: u16,
                /// 日志 / Logging.
                log: Option<LogFn>,
                /// 监听登记 / Listener registration.
                listen: Option<ListenFn>,
                /// 登记根命令 / Register a literal command root.
                command: Option<RegisterCommandFn>,
                /// 读取玩家 / Read player state.
                player_info: Option<PlayerInfoFn>,
                /// 读取玩家名 / Read player name.
                player_name: Option<PlayerNameFn>,
                /// 系统消息，零句柄广播 / System message; zero broadcasts.
                message: Option<MessageFn>,
                /// 读取方块 / Read block state.
                read_block: Option<BlockReadFn>,
                /// 写方块 / Set block state.
                write_block: Option<BlockWriteFn>,
                /// 查默认方块状态 / Resolve default block state.
                find_block: Option<BlockFindFn>,
                /// 查注册名 / Look up block name.
                block_name: Option<BlockNameFn>,
                /// 读全局游戏刻 / Read global game tick.
                game_tick: Option<TickFn>,
                /// 主控任务 / Schedule on the master.
                run_global: Option<RunGlobalFn>,
                /// 按区块调度 / Schedule at a chunk.
                run_at: Option<RunAtFn>,
                /// 跟随玩家调度 / Schedule on a player.
                run_on_player: Option<RunOnPlayerFn>,
                /// 读取玩家物品栏格 / Read a player inventory slot.
                inventory_slot: Option<InventorySlotFn>,
                /// 设置玩家物品栏格 / Set a player inventory slot.
                set_inventory_slot: Option<SetInventorySlotFn>,
                /// 生命值 / health points.
                health: Option<HealthFn>,
                /// 设置生命值 / Set health points.
                set_health: Option<SetHealthFn>,
                /// 饥饿及饱和度 / Food and saturation.
                food: Option<FoodFn>,
                /// 设置饥饿及饱和度 / Set food and saturation.
                set_food: Option<SetFoodFn>,
                /// 等级、经验值及进度 / Level, total experience and progress.
                experience: Option<ExperienceFn>,
                /// 设置经验 / Set experience.
                set_experience: Option<SetExperienceFn>,
                /// 设置游戏模式 / Set game mode.
                set_game_mode: Option<SetGameModeFn>,
                /// 查当前效果 / Read an active effect.
                effect: Option<EffectFn>,
                /// 施加效果 / Apply a status effect.
                add_effect: Option<AddEffectFn>,
                /// 移除效果 / Remove a status effect.
                remove_effect: Option<RemoveEffectFn>,
                /// 踢出玩家 / Disconnect a player.
                kick: Option<KickFn>,
                /// 发送标题与副标题 / Send title and subtitle.
                title: Option<TitleFn>,
                /// 发送动作栏 / Show action bar text.
                action_bar: Option<ActionBarFn>,
                /// 在玩家位置播放声音 / Play a sound at the player.
                sound: Option<SoundFn>,
                /// 在玩家位置显示粒子 / Show particles at the player.
                particles: Option<ParticlesFn>,
                /// 请求式传送 / Request a teleport.
                request_teleport: Option<RequestTeleportFn>,
                /// 跟随实体跨岛和跨维度 / Follow an entity across islands and dimensions.
                run_on_entity: Option<RunOnEntityFn>,
                /// 按持久身份查本岛实体 / Look up a local entity by UUID.
                entity_by_uuid: Option<EntityByUuidFn>,
                /// 按运行时编号查本岛实体 / Look up a local entity by runtime ID.
                entity_by_id: Option<EntityByIdFn>,
                /// 读取实体身份、类型和位置 / Read entity identity, type and position.
                entity_subject: Option<EntitySubjectFn>,
                /// 读取实体速度 / Read entity velocity.
                entity_velocity: Option<EntityVelocityFn>,
                /// 设置实体速度 / Set entity velocity.
                set_entity_velocity: Option<SetEntityVelocityFn>,
                /// 移动本岛实体 / Move an entity within its island.
                set_entity_position: Option<SetEntityPositionFn>,
                /// 转换本岛实体类型 / Convert the type of a local entity.
                set_entity_type: Option<SetEntityTypeFn>,
                /// 读取活体生命值 / Read a living entity's health.
                entity_health: Option<EntityHealthFn>,
                /// 设置活体生命值 / Set a living entity's health.
                set_entity_health: Option<SetEntityHealthFn>,
                /// 读取自定义名的文本组件 / Read the custom name as a JSON text component.
                entity_name: Option<EntityNameFn>,
                /// 写入自定义名，空串清除 / Set a JSON text component or clear it with an empty string.
                set_entity_name: Option<SetEntityNameFn>,
                /// 读取标签字符串数组 / Read the tags as a JSON array of strings.
                entity_tags: Option<EntityTagsFn>,
                /// 添加或删除标签 / Add or remove a tag.
                set_entity_tag: Option<SetEntityTagFn>,
                /// 在本岛生成实体 / Spawn an entity on this island.
                spawn_entity: Option<SpawnEntityFn>,
                /// 永久移除本岛实体 / Permanently remove a local entity.
                remove_entity: Option<RemoveEntityFn>,
                /// 上坐骑，零载具表示下坐骑 / Mount a vehicle or dismount with a zero vehicle.
                ride_entity: Option<RideEntityFn>,
                /// 读取本插件本岛的独立随机源 / Draw from this plugin's island random stream.
                island_random: Option<IslandRandomFn>,
                /// 读取本岛插件槽 / Read a slot from this plugin's island storage.
                island_value: Option<IslandValueFn>,
                /// 写入本岛插件槽 / Write a slot in this plugin's island storage.
                set_island_value: Option<SetIslandValueFn>,
                /// 复制目标格 / Copy the target slot.
                item_from_slot: Option<ItemFromSlotFn>,
                /// 用副本覆盖目标格 / Overwrite the target slot.
                item_to_slot: Option<ItemToSlotFn>,
                /// 创建物品副本 / Create a stack.
                item_new: Option<ItemNewFn>,
                /// 读取种类和数量 / Read stack kind and count.
                item_info: Option<ItemInfoFn>,
                /// 修改副本数量 / Set stack count.
                item_count: Option<ItemCountFn>,
                /// 编码存档 NBT / Encode archive NBT.
                item_encode: Option<ItemEncodeFn>,
                /// 解码存档 NBT / Decode archive NBT.
                item_decode: Option<ItemDecodeFn>,
                /// 读取组件；名称与描述使用 JSON / Read a component, using JSON for name and lore.
                item_component: Option<ItemComponentFn>,
                /// 写入组件；空字节清除 / Set a component or remove it with an empty span.
                set_item_component: Option<SetItemComponentFn>,
                /// 按类型读持久键 / Read a typed persistent value.
                persistent_get: Option<PersistentGetFn>,
                /// 按类型写持久键 / Write a typed persistent value.
                persistent_set: Option<PersistentSetFn>,
                /// 删除本插件的键 / Remove a plugin key.
                persistent_remove: Option<PersistentRemoveFn>,
                /// 查询本插件的键 / Test a plugin key.
                persistent_has: Option<PersistentHasFn>,
                /// 列出本插件键名的 JSON 数组 / List plugin keys as a JSON array.
                persistent_keys: Option<PersistentKeysFn>,
                /// 读取方块实体 NBT / Read block entity NBT.
                read_block_entity: Option<ReadBlockEntityFn>,
                /// 写入方块实体 NBT / Write block entity NBT.
                write_block_entity: Option<WriteBlockEntityFn>,
                /// 读取容器格 / Read a container slot.
                container_slot: Option<ContainerSlotFn>,
                /// 写入容器格 / Write a container slot.
                set_container_slot: Option<SetContainerSlotFn>,
                /// 查询群系 / Query biome.
                biome: Option<BiomeFn>,
                /// 查询高度图 / Query heightmap.
                heightmap: Option<HeightmapFn>,
                /// 登记命令树 / Register a command tree.
                command_tree: Option<RegisterCommandTreeFn>,
                /// 调度独占任务 / Schedule an exclusive task.
                run_exclusive: Option<RunExclusiveFn>,
                /// 申请区块票 / Acquire a chunk ticket.
                acquire_chunk_ticket: Option<AcquireChunkTicketFn>,
                /// 释放区块票 / Release a chunk ticket.
                release_chunk_ticket: Option<ReleaseChunkTicketFn>,
                /// 全服统计 / World counts.
                world_stats: Option<WorldStatsFn>,
                /// 以系统消息替换聊天。 / Replace chat with a system message.
                chat_replace: Option<ChatReplaceFn>,
                /// 设置聊天装饰。 / Set chat decoration.
                chat_decorate: Option<ChatDecorateFn>,
                /// 查询计分板。 / Query scoreboard.
                scoreboard_read: Option<ScoreboardReadFn>,
                /// 写入计分板。 / Change scoreboard.
                scoreboard_write: Option<ScoreboardWriteFn>,
                /// 设置列表页眉页脚。 / Set tab header and footer.
                tab_header_footer: Option<TabHeaderFooterFn>,
                /// 设置列表显示名。 / Set tab display name.
                tab_display_name: Option<TabDisplayNameFn>,
                /// 读取自有 Boss 栏。 / Read an owned boss bar.
                boss_bar_read: Option<BossBarReadFn>,
                /// 写入自有 Boss 栏。 / Change an owned boss bar.
                boss_bar_write: Option<BossBarWriteFn>,
                /// 内联聊天类型。 / Inline chat type.
                chat_decorate_inline: Option<ChatDecorateInlineFn>,
                /// 登记权限节点。 / Register a permission node.
                permission_node: Option<PermissionNodeFn>,
                /// 登记权限提供者。 / Register the permission provider.
                permission_provider: Option<RegisterPermissionProviderFn>,
                /// 查询权限。 / Check permission.
                has_permission: Option<HasPermissionFn>,
                /// 登记条件命令树。 / Register a tree with permissions.
                permission_tree: Option<RegisterPermissionTreeFn>,
                /// 异步执行 / Background execution.
                run_async: Option<RunAsyncFn>,
                /// 登记通道 / Register a channel.
                register_channel: Option<RegisterChannelFn>,
                /// 发送载荷 / Send a payload.
                send_payload: Option<SendPayloadFn>,
                /// 查询通道 / Query peer registration.
                player_channel: Option<PlayerChannelFn>,
                /// 读取当前事件的格列表（爆炸、骨粉、海绵、树） / Read the current event's cell list.
                event_blocks: Option<EventBlocksFn>,
                /// 把当前事件的格列表换成其中一部分 / Narrow the current event's cell list.
                set_event_blocks: Option<SetEventBlocksFn>,
                /// 读取当前事件的可改数值 / Read the current event's editable amount.
                event_amount: Option<EventAmountFn>,
                /// 改当前事件的可改数值 / Replace the current event's editable amount.
                set_event_amount: Option<SetEventAmountFn>,
                /// 读取当前事件的物品列表 / Read the current event's item list.
                event_items: Option<EventItemsFn>,
                /// 替换当前事件的物品列表 / Replace the current event's item list.
                set_event_items: Option<SetEventItemsFn>,
                /// 实际回调借用范围 / Current callback borrow kind.
                context_kind: Option<ContextKindFn>,
                /// 已加载且归当前回调管理 / Loaded and owned by this callback.
                owns_chunk: Option<OwnsChunkFn>,
                /// 区域内可见玩家，按编号排序 / Owned players inside the box in ID order.
                players_in: Option<PlayersInFn>,
                /// 注册名转编号 / Resolve a namespaced registry key.
                registry_id: Option<RegistryIdFn>,
                /// 编号转完整注册名 / Get the namespaced registry key.
                registry_key: Option<RegistryKeyFn>,
                /// 查询当前世界标签 / Test membership in the active world tag.
                in_tag: Option<InTagFn>,
                /// 解析方块及属性 / Parse a block state with optional properties.
                parse_state: Option<ParseStateFn>,
                /// 输出规范方块状态 / Canonical full block state.
                format_state: Option<FormatStateFn>,
                /// 按 y,z,x 读取，缺格为 UINT64_MAX / Read y,z,x order with UINT64_MAX for missing cells.
                snapshot_blocks: Option<SnapshotBlocksFn>,
                /// 比较回调内物品副本 / Compare callback-owned stacks.
                item_matches: Option<ItemMatchesFn>,
                /// 原子提交，成功写 -1，冲突写槽号 / Atomic batch, -1 on success or the conflicting slot.
                commit_slots: Option<CommitSlotsFn>,
                /// 可取消的单次或重复任务 / Cancellable one-shot or repeating task.
                schedule: Option<ScheduleFn>,
                /// 取消自己的任务 / Cancel an owned task.
                cancel_task: Option<CancelTaskFn>,
                /// 给本岛玩家显示内联对话框 / Show an inline dialog to one owned player.
                show_dialog: Option<ShowDialogFn>,
                /// 生物是否启用原版 AI / Whether vanilla AI is enabled.
                entity_ai: Option<EntityAiFn>,
                /// 切换单个生物的原版 AI / Toggle vanilla AI on one mob.
                set_entity_ai: Option<SetEntityAiFn>,
                /// 打开只读虚拟箱 / Open a read-only chest.
                open_chest: Option<OpenChestFn>,
                /// 查询本插件虚拟箱的标记 / Look up the caller's chest token.
                chest_user: Option<ChestUserFn>,
                /// 完成虚拟箱点击 / Complete a chest click.
                finish_chest: Option<FinishChestFn>,
                /// 查询当前攻击目标 / Read the current attack target.
                entity_target: Option<EntityTargetFn>,
                /// 请求指定攻击目标 / Request a new attack target.
                set_entity_target: Option<SetEntityTargetFn>,
                /// 请求清除攻击目标 / Request clearing the attack target.
                clear_entity_target: Option<ClearEntityTargetFn>,
                /// 查询本岛选区内非玩家实体 / Snapshot non-player entities inside an owned box.
                entities_in: Option<EntitiesInFn>,
                /// 查询首个未被方块遮挡的实体 / Trace the first unobstructed entity.
                raycast_entity: Option<RaycastEntityFn>,
                /// 读取基础值和生效值 / Read base, effective value, default, bounds and modifier count.
                attribute: Option<AttributeFn>,
                /// 设置基础值 / Set the persistent base value.
                set_attribute_base: Option<SetAttributeBaseFn>,
                /// 还原基础值 / Restore the default base without removing modifiers.
                reset_attribute_base: Option<ResetAttributeBaseFn>,
                /// 读取自己的临时修饰符 / Read a temporary modifier owned by this plugin.
                attribute_modifier: Option<AttributeModifierFn>,
                /// 添加或替换自己的临时修饰符 / Upsert an owned transient modifier.
                set_attribute_modifier: Option<SetAttributeModifierFn>,
                /// 移除自己的临时修饰符 / Remove one owned transient modifier.
                remove_attribute_modifier: Option<RemoveAttributeModifierFn>,
                /// 清除自己在一项属性上的加成 / Clear owned modifiers on one attribute and return the count.
                clear_attribute_modifiers: Option<ClearAttributeModifiersFn>,
                /// 查询生物装备槽掉率 / Read a mob equipment drop chance.
                equipment_drop_chance: Option<EquipmentDropChanceFn>,
                /// 设置生物装备槽掉率 / Set a mob equipment drop chance.
                set_equipment_drop_chance: Option<SetEquipmentDropChanceFn>,
                /// 重置生物装备槽掉率 / Reset the slot to the vanilla default.
                reset_equipment_drop_chance: Option<ResetEquipmentDropChanceFn>,
                /// 读取生物行为标志 / Read the mob behavior bit mask.
                mob_flags: Option<MobFlagsFn>,
                /// 切换一项生物行为 / Set one mob behavior flag.
                set_mob_flag: Option<SetMobFlagFn>,
                /// 读取氧气值 / Read air supply.
                air_supply: Option<AirSupplyFn>,
                /// 设置氧气值 / Set air supply.
                set_air_supply: Option<SetAirSupplyFn>,
                /// 读取冻结刻数 / Read frozen ticks.
                freeze_ticks: Option<FreezeTicksFn>,
                /// 设置冻结刻数 / Set frozen ticks.
                set_freeze_ticks: Option<SetFreezeTicksFn>,
                /// 读取剩余燃烧刻数 / Read fire ticks.
                fire_ticks: Option<FireTicksFn>,
                /// 设置剩余燃烧刻数 / Set fire ticks.
                set_fire_ticks: Option<SetFireTicksFn>,
                /// 读取伤害冷却 / Read damage cooldown.
                damage_cooldown: Option<DamageCooldownFn>,
                /// 设置伤害冷却 / Set damage cooldown.
                set_damage_cooldown: Option<SetDamageCooldownFn>,
                /// 读取吸收生命值 / Read absorption.
                absorption: Option<AbsorptionFn>,
                /// 设置吸收生命值 / Set absorption.
                set_absorption: Option<SetAbsorptionFn>,
                /// 读取累计摔落距离 / Read fall distance.
                fall_distance: Option<FallDistanceFn>,
                /// 设置累计摔落距离 / Set fall distance.
                set_fall_distance: Option<SetFallDistanceFn>,
                /// 查询是否着地 / Check whether the target is grounded.
                is_grounded: Option<IsGroundedFn>,
                /// 读取受伤动画剩余刻数 / Read remaining hurt animation ticks.
                hurt_ticks: Option<HurtTicksFn>,
                /// 读取上次伤害比较值 / Read the last damage used by the cooldown check.
                last_damage: Option<LastDamageFn>,
                /// 读取眼睛位置 / Read eye coordinates.
                eye_location: Option<EyeLocationFn>,
                /// 读取世界坐标碰撞箱 / Read world-space bounds.
                entity_bounds: Option<EntityBoundsFn>,
                /// 查询饥饿消耗度 / Read player food exhaustion.
                player_exhaustion: Option<PlayerExhaustionFn>,
                /// 设置饥饿消耗度 / Set player food exhaustion.
                set_player_exhaustion: Option<SetPlayerExhaustionFn>,
                /// 读取当前伤害 / Read current damage before mitigation.
                event_damage: Option<EventDamageFn>,
                /// 修改当前伤害 / Stage damage before mitigation.
                set_event_damage: Option<SetEventDamageFn>,
                /// 查询此次伤害的来源 / Read the current damage source.
                damage_source: Option<DamageSourceFn>,
                /// 测试可达性 / Can navigate to.
                can_navigate_to: Option<CanNavigateToFn>,
                /// 开始寻路 / Navigate to.
                navigate_to: Option<NavigateToFn>,
                /// 查看导航进度 / Navigation.
                navigation: Option<NavigationFn>,
                /// 读取路径节点 / Navigation node.
                navigation_node: Option<NavigationNodeFn>,
                /// 停止插件导航 / Stop navigation.
                stop_navigation: Option<StopNavigationFn>,
                /// 暂停插件导航 / Pause navigation.
                pause_navigation: Option<PauseNavigationFn>,
                /// 恢复插件导航 / Resume navigation.
                resume_navigation: Option<ResumeNavigationFn>,
                /// 调整行进速度 / Set navigation speed.
                set_navigation_speed: Option<SetNavigationSpeedFn>,
                /// 设置返航点 / Set home.
                set_home: Option<SetHomeFn>,
                /// 读取返航点 / Home.
                home: Option<HomeFn>,
                /// 删除返航点 / Clear home.
                clear_home: Option<ClearHomeFn>,
                /// 发起返航 / Return home.
                return_home: Option<ReturnHomeFn>,
                /// 朝向坐标 / Look at.
                look_at: Option<LookAtFn>,
                /// 请求跳跃 / Mob jump.
                mob_jump: Option<MobJumpFn>,
                /// 注册自定义 AI 目标 / Add goal.
                add_goal: Option<AddGoalFn>,
                /// 读取自定义目标 / Goal.
                goal: Option<GoalFn>,
                /// 启停自定义目标 / Set goal enabled.
                set_goal_enabled: Option<SetGoalEnabledFn>,
                /// 调整目标优先级 / Set goal priority.
                set_goal_priority: Option<SetGoalPriorityFn>,
                /// 移除自定义目标 / Remove goal.
                remove_goal: Option<RemoveGoalFn>,
                /// 统计本插件目标 / Goal count.
                goal_count: Option<GoalCountFn>,
                /// 清除本插件的目标 / Clear goals.
                clear_goals: Option<ClearGoalsFn>,
                /// 读取世界时钟 / World clock.
                world_clock: Option<WorldClockFn>,
                /// 设置绝对时间 / Set world time.
                set_world_time: Option<SetWorldTimeFn>,
                /// 增减世界时间 / Add world time.
                add_world_time: Option<AddWorldTimeFn>,
                /// 设置时间流速 / Set clock rate.
                set_clock_rate: Option<SetClockRateFn>,
                /// 暂停或恢复时钟 / Set clock paused.
                set_clock_paused: Option<SetClockPausedFn>,
                /// 读取主世界天气 / World weather.
                world_weather: Option<WorldWeatherFn>,
                /// 修改天气 / Set weather.
                set_weather: Option<SetWeatherFn>,
                /// 读取世界边界 / World border.
                world_border: Option<WorldBorderFn>,
                /// 移动边界中心 / Set border center.
                set_border_center: Option<SetBorderCenterFn>,
                /// 调整边界直径 / Set border size.
                set_border_size: Option<SetBorderSizeFn>,
                /// 设置越界伤害 / Set border damage.
                set_border_damage: Option<SetBorderDamageFn>,
                /// 设置边界警告 / Set border warning.
                set_border_warning: Option<SetBorderWarningFn>,
                /// 对单名玩家隐藏目标 / Hide from.
                hide_from: Option<HideFromFn>,
                /// 撤销本插件的隐藏 / Show to.
                show_to: Option<ShowToFn>,
                /// 查询合并的隐藏状态 / Is hidden from.
                is_hidden_from: Option<IsHiddenFromFn>,
                /// 查询自身隐藏标记 / Is hidden by me.
                is_hidden_by_me: Option<IsHiddenByMeFn>,
                /// 统计本插件隐藏目标 / Hidden count.
                hidden_count: Option<HiddenCountFn>,
                /// 还原本插件隐藏的目标 / Clear hidden.
                clear_hidden: Option<ClearHiddenFn>,
                /// 查询启用插件数 / Plugin count.
                plugin_count: Option<PluginCountFn>,
                /// 按序读取插件标识 / Plugin id.
                plugin_id: Option<PluginIdFn>,
                /// 检查插件在线状态 / Plugin enabled.
                plugin_enabled: Option<PluginEnabledFn>,
                /// 发布版本化服务 / Register service.
                register_service: Option<RegisterServiceFn>,
                /// 注销服务 / Unregister service.
                unregister_service: Option<UnregisterServiceFn>,
                /// 发现服务提供者 / Service provider.
                service_provider: Option<ServiceProviderFn>,
                /// 读取服务版本 / Service version.
                service_version: Option<ServiceVersionFn>,
                /// 发送异步请求 / Service request.
                service_request: Option<ServiceRequestFn>,
                /// 读取下一条待处理编号 / Service next.
                service_next: Option<ServiceNextFn>,
                /// 查询调用方 / Service sender.
                service_sender: Option<ServiceSenderFn>,
                /// 读取请求内容 / Service payload.
                service_payload: Option<ServicePayloadFn>,
                /// 提交答复 / Service reply.
                service_reply: Option<ServiceReplyFn>,
                /// 读取答复 / Service response.
                service_response: Option<ServiceResponseFn>,
                /// 取消或释放请求 / Service cancel.
                service_cancel: Option<ServiceCancelFn>,
                /// 查询排队数 / Service pending.
                service_pending: Option<ServicePendingFn>,
                /// 打开或创建货币 / Open currency.
                open_currency: Option<OpenCurrencyFn>,
                /// 查询货币提供者 / Currency provider.
                currency_provider: Option<CurrencyProviderFn>,
                /// 读取货币精度 / Currency decimals.
                currency_decimals: Option<CurrencyDecimalsFn>,
                /// 查询账户 / Account.
                account: Option<AccountFn>,
                /// 查询余额 / Balance.
                balance: Option<BalanceFn>,
                /// 检查余额 / Can afford.
                can_afford: Option<CanAffordFn>,
                /// 入账 / Deposit.
                deposit: Option<DepositFn>,
                /// 扣款 / Withdraw.
                withdraw: Option<WithdrawFn>,
                /// 转账 / Transfer.
                transfer: Option<TransferFn>,
                /// 按请求号核对交易 / Transaction id.
                transaction_id: Option<TransactionIdFn>,
                /// 统计账户数 / Currency accounts.
                currency_accounts: Option<CurrencyAccountsFn>,
                /// 读取流通总额 / Currency supply.
                currency_supply: Option<CurrencySupplyFn>,
                /// 读取朝向、姿态、速度和延迟 / Read rotation, posture, motion and latency.
                player_view: Option<PlayerViewFn>,
                /// 读取语言、地址、域名或品牌，任何线程 / Read the language, address, host or brand on any thread.
                player_text: Option<PlayerTextFn>,
                /// 列出在线玩家，任何线程 / List online players on any thread.
                online_players: Option<OnlinePlayersFn>,
                /// 按名字找人，先在线再查来过的，任何线程 / Find a player by name, online first, then known ones, on any thread.
                find_player: Option<FindPlayerFn>,
                /// 按 UUID 找人，任何线程 / Find a player by UUID on any thread.
                player_by_uuid: Option<PlayerByUuidFn>,
                /// 查来过的人最近的名字，任何线程 / Read the last known name on any thread.
                known_name: Option<KnownNameFn>,
                /// 切换快捷栏 / Change the selected hotbar slot.
                set_held_slot: Option<SetHeldSlotFn>,
                /// 允许或禁止飞行，speed 为 NaN 时不改 / Grant or revoke flight; a NaN speed leaves it unchanged.
                set_flight: Option<SetFlightFn>,
                /// 让正死着的人重生，at 为空按官方规则找地方 / Respawn a dead player; null at uses the vanilla rules.
                respawn: Option<RespawnFn>,
                /// 列出全部状态效果 / List every active effect.
                effects: Option<EffectsFn>,
                /// 把玩家的几部分存成带数据版本的 NBT / Save parts of a player as versioned NBT.
                capture_player: Option<CapturePlayerFn>,
                /// 把存下的几部分写回玩家 / Write saved parts back to a player.
                restore_player: Option<RestorePlayerFn>,
                /// 读取床或重生锚记的点 / Read the bed or anchor spawn.
                player_spawn: Option<PlayerSpawnFn>,
                /// 设置或清除个人重生点 / Set or clear the personal spawn.
                set_player_spawn: Option<SetPlayerSpawnFn>,
                /// 按 HIDE_* 隐身，0 是现身 / Hide a player by HIDE_* bits, zero to show.
                set_hidden: Option<SetHiddenFn>,
                /// 设置能否看见隐身的人 / Set whether a player sees hidden ones.
                set_sees_hidden: Option<SetSeesHiddenFn>,
                /// 设置自己这一层名牌，空指针撤掉 / Set your name tag layer, null to remove it.
                set_name_tag: Option<SetNameTagFn>,
                /// 设置列表里的次序 / Set the order in the tab list.
                set_tab_order: Option<SetTabOrderFn>,
                /// 打开离线玩家的存档 / Open an offline player's save.
                open_player: Option<OpenPlayerFn>,
                /// 关掉离线存档，可选存盘 / Close an offline save, optionally writing it.
                close_player: Option<ClosePlayerFn>,
                /// 发送标题、副标题和时间，-1 不改 / Send a title, subtitle and times, -1 to keep a time.
                title_json: Option<TitleJsonFn>,
                /// 清掉标题，可连时间一起还原 / Clear the title and optionally its times.
                clear_title: Option<ClearTitleFn>,
                /// 发送动作栏组件 / Send an action bar component.
                action_bar_json: Option<ActionBarJsonFn>,
                /// 用组件写原因踢人 / Disconnect with a component reason.
                kick_json: Option<KickJsonFn>,
                /// 设置只给一个人看的侧栏，空标题撤掉 / Set one player's sidebar, empty title to remove it.
                set_sidebar: Option<SetSidebarFn>,
                /// 只改经验条的显示，-1 恢复 / Change only the displayed experience, -1 to restore.
                show_experience: Option<ShowExperienceFn>,
                /// 给一个人看假方块 / Show blocks only one player sees.
                show_blocks: Option<ShowBlocksFn>,
                /// 在一组点上显示粒子 / Show particles at a set of points.
                particles_at: Option<ParticlesAtFn>,
                /// 在一个位置播放声音 / Play a sound at a location.
                sound_at: Option<SoundAtFn>,
                /// 推送资源包 / Push a resource pack.
                send_resource_pack: Option<SendResourcePackFn>,
                /// 撤掉资源包，零 UUID 撤掉全部 / Remove a pack, a zero UUID removes all.
                remove_resource_pack: Option<RemoveResourcePackFn>,
                /// 按 NBT 生成实体，乘客也行 / Spawn an entity from NBT, passengers included.
                spawn_entity_data: Option<SpawnEntityDataFn>,
                /// 读取实体的完整 NBT / Read an entity's full NBT.
                entity_data: Option<EntityDataFn>,
                /// 合并实体 NBT，不许改 UUID、位置和乘客 / Merge entity NBT except UUID, position and passengers.
                merge_entity_data: Option<MergeEntityDataFn>,
                /// 设置朝向，NaN 不改 / Set rotation, NaN keeps a value.
                set_entity_rotation: Option<SetEntityRotationFn>,
                /// 造成伤害，和 /damage 同一条路 / Deal damage the way /damage does.
                damage: Option<DamageFn>,
                /// 在现有速度上加 / Add to the current motion.
                push: Option<PushFn>,
                /// 找线段上第一个方块 / Find the first block on a segment.
                raycast_block: Option<RaycastBlockFn>,
                /// 这个身位在那里站不站得下 / Whether this body fits at a location.
                is_free: Option<IsFreeFn>,
                /// 传送玩家或实体，跨岛跨维度 / Teleport a player or entity across islands and dimensions.
                teleport: Option<TeleportFn>,
                /// 骑上去，零是下来 / Mount a vehicle, zero to dismount.
                mount: Option<MountFn>,
                /// 骑着什么 / What it is riding.
                vehicle_of: Option<VehicleOfFn>,
                /// 列出乘客 / List passengers.
                passengers_of: Option<PassengersOfFn>,
                /// 列出牵着的生物 / List leashed mobs.
                leashed_by: Option<LeashedByFn>,
                /// 往玩家或容器里放东西 / Put items into a player or container.
                give_item: Option<GiveItemFn>,
                /// 按样品拿走东西 / Take items matching a sample.
                take_items: Option<TakeItemsFn>,
                /// 数有多少、还放得下多少 / Count matching items and free room.
                count_items: Option<CountItemsFn>,
                /// 掉一件物品，可以只许一个人捡 / Drop an item, optionally for one owner.
                drop_item: Option<DropItemFn>,
                /// 设置冷却，0 清掉 / Set a cooldown, zero clears it.
                set_cooldown: Option<SetCooldownFn>,
                /// 读取剩余冷却 / Read the remaining cooldown.
                cooldown: Option<CooldownFn>,
                /// 按官方公式给经验点 / Give experience points by the vanilla rules.
                give_experience: Option<GiveExperienceFn>,
                /// 磨损一格里的物品 / Wear the item in a slot.
                damage_item: Option<DamageItemFn>,
                /// 抽一次战利品表 / Roll a loot table.
                roll_loot: Option<RollLootFn>,
                /// 复制攻击用的物品 / Copy the weapon of this attack.
                event_weapon: Option<EventWeaponFn>,
                /// 复制事件里的一件物品，带组件 / Copy one item of the event with its components.
                event_item_copy: Option<EventItemCopyFn>,
                /// 换掉事件的物品，最多 64 件 / Replace the event's items, at most 64.
                set_event_item_copies: Option<SetEventItemCopiesFn>,
                /// 复制合成材料格 / Copy one ingredient cell.
                event_grid: Option<EventGridFn>,
                /// 换掉成品，0 清空 / Replace the result, zero clears it.
                set_event_result: Option<SetEventResultFn>,
                /// 换掉告示牌的四行 / Replace the four sign lines.
                set_event_sign_lines: Option<SetEventSignLinesFn>,
                /// 换掉击退或速度，每轴 ±10 / Replace knockback or velocity, within 10 per axis.
                set_event_vector: Option<SetEventVectorFn>,
                /// 决定死亡以后怎么办 / Choose what happens after death.
                set_death_outcome: Option<SetDeathOutcomeFn>,
                /// 这句话只发给这些人 / Send this chat to these players only.
                chat_recipients: Option<ChatRecipientsFn>,
                /// 只换显示的正文，签名照走 / Replace the displayed body and keep the signature.
                chat_content: Option<ChatContentFn>,
                /// 把广播换成别的话 / Replace the announcement text.
                set_event_text: Option<SetEventTextFn>,
                /// 用组件写拒绝登录的原因 / Set the login refusal as a component.
                deny_login_json: Option<DenyLoginJsonFn>,
                /// 打开自定义窗口 / Open a custom window.
                open_window: Option<OpenWindowFn>,
                /// 复制窗口里的一格 / Copy one window slot.
                window_item: Option<WindowItemFn>,
                /// 改窗口里的几格 / Change window slots.
                set_window_slots: Option<SetWindowSlotsFn>,
                /// 读铁砧窗口改名框的字 / Read the text typed in an anvil window.
                window_text: Option<WindowTextFn>,
                /// 关窗口，0 是不管开着什么 / Close a window, zero closes any.
                close_window: Option<CloseWindowFn>,
                /// 打开商人窗口 / Open a merchant window.
                open_merchant: Option<OpenMerchantFn>,
                /// 读取维度名，任何线程 / Read a dimension key on any thread.
                dimension_key: Option<DimensionKeyFn>,
                /// 按名字找维度，任何线程 / Find a dimension by key on any thread.
                find_dimension: Option<FindDimensionFn>,
                /// 列出维度，任何线程 / List dimensions on any thread.
                dimensions: Option<DimensionsFn>,
                /// 读取维度资料，任何线程 / Read dimension facts on any thread.
                dimension_info: Option<DimensionInfoFn>,
                /// 读取游戏规则 / Read a game rule.
                game_rule: Option<GameRuleFn>,
                /// 修改游戏规则 / Change a game rule.
                set_game_rule: Option<SetGameRuleFn>,
                /// 读取世界出生点 / Read the world spawn.
                world_spawn: Option<WorldSpawnFn>,
                /// 设置世界出生点 / Set the world spawn.
                set_world_spawn: Option<SetWorldSpawnFn>,
                /// 读取方块状态的固定资料，任何线程 / Read block state facts on any thread.
                block_info: Option<BlockInfoFn>,
                /// 旋转或镜像方块状态，任何线程 / Rotate or mirror a block state on any thread.
                turn_state: Option<TurnStateFn>,
                /// 列出一片里的方块实体 / List block entities in a box.
                block_entities_in: Option<BlockEntitiesInFn>,
                /// 用一种状态填满 / Fill a box with one state.
                fill_blocks: Option<FillBlocksFn>,
                /// 按快照的顺序写一片 / Write a box in snapshot order.
                write_area: Option<WriteAreaFn>,
                /// 写零散的格 / Write scattered cells.
                write_blocks: Option<WriteBlocksFn>,
                /// 把一片抓成模板 / Capture a box as a template.
                capture_structure: Option<CaptureStructureFn>,
                /// 解码官方结构文件，任何线程 / Decode a vanilla structure file on any thread.
                decode_structure: Option<DecodeStructureFn>,
                /// 编码成官方结构文件，任何线程 / Encode a vanilla structure file on any thread.
                encode_structure: Option<EncodeStructureFn>,
                /// 读取模板概要，任何线程 / Read a template summary on any thread.
                structure_info: Option<StructureInfoFn>,
                /// 释放模板，任何线程 / Free a template on any thread.
                free_structure: Option<FreeStructureFn>,
                /// 放置模板，缺省分多刻写 / Place a template, spread over ticks by default.
                place_structure: Option<PlaceStructureFn>,
                /// 设置群系，按 4×4×4 对齐 / Set biomes on the 4-block grid.
                set_biome: Option<SetBiomeFn>,
                /// 等一片区块到齐 / Wait until chunks are loaded.
                when_loaded: Option<WhenLoadedFn>,
                /// 申请带半径和档位的区块票 / Acquire a ticket with a radius and level.
                acquire_chunk_ticket_at: Option<AcquireChunkTicketAtFn>,
                /// 列出自己的区块票 / List your chunk tickets.
                chunk_tickets: Option<ChunkTicketsFn>,
                /// 登记一片区域 / Watch a region.
                watch_region: Option<WatchRegionFn>,
                /// 撤掉区域 / Stop watching a region.
                unwatch_region: Option<UnwatchRegionFn>,
                /// 只听自己区域里的事件，只在 on_load / Listen inside your regions only, during on_load.
                listen_in: Option<ListenInFn>,
                /// 要哪些原因的方块变化，只在 on_load / Choose the causes of reported block changes, during on_load.
                watch_blocks: Option<WatchBlocksFn>,
                /// 新建一张地图 / Create a map.
                create_map: Option<CreateMapFn>,
                /// 画地图 / Paint a map.
                paint_map: Option<PaintMapFn>,
                /// 只给一个人看的地图画面 / Send map pixels to one player.
                send_map: Option<SendMapFn>,
                /// 这一刻还剩多少微秒 / Microseconds left in this island's tick.
                island_time_left: Option<IslandTimeLeftFn>,
                /// 读取运行状况，任何线程 / Read server health on any thread.
                server_metrics: Option<ServerMetricsFn>,
                /// 后台读一块区块 / Read a chunk in the background.
                read_chunk: Option<ReadChunkFn>,
                /// 丢掉一块，下次重新生成 / Drop a chunk so it generates again.
                regenerate_chunk: Option<RegenerateChunkFn>,
                /// 回给执行命令的人 / Answer whoever ran the command.
                reply: Option<ReplyFn>,
                /// 读取执行命令的来源 / Read the command sender.
                sender_info: Option<SenderInfoFn>,
                /// 排一条命令，结果值作为 done 的第一个参数 / Queue a command; done gets the result value as its first argument.
                run_command: Option<RunCommandFn>,
                /// 列出权限节点，任何线程 / List permission nodes on any thread.
                permission_node_at: Option<PermissionNodeAtFn>,
                /// 重发命令树，0 是所有人 / Resend the command tree, zero for everyone.
                refresh_commands: Option<RefreshCommandsFn>,
                /// 短名归插件，只在 on_load / Take over a vanilla command name during on_load.
                override_command: Option<OverrideCommandFn>,
                /// 授权别的插件记账，* 是全部 / Let another plugin post entries, * for all.
                share_currency: Option<ShareCurrencyFn>,
                /// 按余额排名 / Rank accounts by balance.
                currency_top: Option<CurrencyTopFn>,
                /// 等账本落盘，只在后台任务里 / Wait for the ledger to reach disk, in background tasks only.
                sync_currency: Option<SyncCurrencyFn>,
                /// 发布可同步调用的服务 / Offer a synchronous service.
                provide_call: Option<ProvideCallFn>,
                /// 同步调用别的插件 / Call another plugin synchronously.
                call_service: Option<CallServiceFn>,
                /// 取一个能从别的线程用的句柄 / Get a handle usable from other threads.
                remote: Option<RemoteFn>,
                /// 从任何线程排任务 / Schedule a task from any thread.
                remote_schedule: Option<RemoteScheduleFn>,
                /// 从任何线程写日志 / Log from any thread.
                remote_log: Option<RemoteLogFn>,
                /// 把几名玩家的岛合在一起借一次 / Borrow the islands of several players together.
                run_together: Option<RunTogetherFn>,
                /// 为什么没办成，只在 retired 里 / Why it did not happen, inside retired only.
                retire_reason: Option<RetireReasonFn>,
                /// 这条线程上最近一次失败的原因 / Why the last call on this thread failed.
                last_error: Option<LastErrorFn>,
                /// 合岛时怎么并一个槽，只在 on_load / How to combine a slot when islands merge, during on_load.
                on_islands_merged: Option<OnIslandsMergedFn>,
                /// 跟着世界走的数据目录，on_load 里只能读 / Your data directory inside the world, read-only during on_load.
                world_directory: Option<WorldDirectoryFn>,
            });
        record!(/// 装载期间借用的元数据 / Metadata borrowed during on_load.
            LoadInfo {
                /// 结构字节数 / Structure size.
                size: u32,
                /// 绝对 UTF-8 插件目录 / Absolute UTF-8 plugin directory.
                plugin_dir: Str,
            });
        callback!(/// 装载、登记 / Load and register.
            LoadFn(host: *const HostTable, info: *const LoadInfo) -> Status);
        callback!(/// 启用或停用 / Enable or disable.
            LifecycleFn() -> Status);
        record!(/// 入口返回的静态描述符 / Static descriptor returned by the entry point.
            PluginDescriptor {
                /// 结构字节数 / Structure size.
                size: u32,
                /// ABI 主版本 / ABI major version.
                abi_major: u16,
                /// ABI 小版本 / ABI minor version.
                abi_minor: u16,
                /// 世界打开前 / Before the world opens.
                on_load: Option<LoadFn>,
                /// 第一刻前 / Before the first tick.
                on_enable: Option<LifecycleFn>,
                /// 最后一次存盘前，没有别的回调在跑 / Before the final save, with no other callback running.
                on_disable: Option<LifecycleFn>,
            });
        number!(/// 切换手持格 / HeldSlotChange.
            HELD_SLOT_CHANGE: u16 = 38);
        record!(/// 切换手持格 / HeldSlotChange.
            HeldSlotChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 原快捷格 / Previous hotbar slot.
                previous: u8,
                /// 新快捷格 / Requested hotbar slot.
                proposed: u8,
            });
        number!(/// 完成消耗 / ItemConsume.
            ITEM_CONSUME: u16 = 39);
        record!(/// 完成消耗 / ItemConsume.
            ItemConsume {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 使用的手 / Hand.
                hand: u8,
                /// 物品编号 / Item ID.
                item: i32,
                /// 使用前数量 / Stack count before use.
                count: i32,
            });
        number!(/// 拖拽物品 / InventoryDrag.
            INVENTORY_DRAG: u16 = 40);
        record!(/// 拖拽物品 / InventoryDrag.
            InventoryDrag {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 菜单编号 / Container ID.
                container: i32,
                /// 拖拽分配方式 / Distribution mode.
                mode: i32,
                /// 光标物品 / Cursor item.
                item: i32,
                /// 光标数量 / Cursor count.
                count: i32,
                /// 登记顺序的菜单格号，每格两个小端字节 / Little-endian u16 slots in selection order.
                slots: Bytes,
            });
        number!(/// 取合成结果 / CraftResult.
            CRAFT_RESULT: u16 = 41);
        record!(/// 取合成结果 / CraftResult.
            CraftResult {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 菜单编号 / Container ID.
                container: i32,
                /// 菜单注册号 / Menu type.
                menu_type: i32,
                /// 结果格号 / Result slot.
                slot: i32,
                /// 产物编号 / Result item.
                item: i32,
                /// 产物数量 / Result count.
                count: i32,
            });
        number!(/// 驯服成功前 / EntityTame.
            ENTITY_TAME: u16 = 42);
        record!(/// 驯服成功前 / EntityTame.
            EntityTame {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 待驯服的生物 / Animal.
                subject: EntitySubject,
                /// 拟定主人 / Proposed owner.
                owner_uuid: Uuid,
            });
        number!(/// 幼体出生前 / EntityBreed.
            ENTITY_BREED: u16 = 43);
        record!(/// 幼体出生前 / EntityBreed.
            EntityBreed {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 待加入的幼体 / Offspring.
                subject: EntitySubject,
                /// 亲本或零 / First parent or zero.
                parent: Handle,
                /// 另一亲本或零 / Second parent or zero.
                partner: Handle,
            });
        number!(/// 弹射物命中 / ProjectileHit.
            PROJECTILE_HIT: u16 = 44);
        record!(/// 弹射物命中 / ProjectileHit.
            ProjectileHit {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 弹射物 / Projectile.
                subject: EntitySubject,
                /// 命中实体，方块命中为零 / Hit entity or zero for blocks.
                target: Handle,
                /// 命中的格或实体交点所在格 / Hit block or cell of entity contact.
                pos: BlockPos,
                /// 方块面，实体为负一 / Face or minus one for entity hits.
                face: i32,
            });
        number!(/// 攻击目标变化 / TargetChange.
            TARGET_CHANGE: u16 = 45);
        record!(/// 攻击目标变化 / TargetChange.
            TargetChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 选定目标的生物 / Attacking mob.
                subject: EntitySubject,
                /// 原目标或零 / Previous target or zero.
                previous: Handle,
                /// 拟定目标或零 / Proposed target or zero.
                proposed: Handle,
            });
        number!(/// 骑乘关系变化 / EntityRide.
            ENTITY_RIDE: u16 = 46);
        record!(/// 骑乘关系变化 / EntityRide.
            EntityRide {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家句柄，可为零 / Player or zero.
                player: Handle,
                /// 乘客 / Passenger.
                rider: Handle,
                /// 载具 / Vehicle.
                vehicle: Handle,
                /// 上车为一 / One for mounting.
                mounting: u8,
                /// 可取消为一 / One when cancellable.
                can_cancel: u8,
                /// 原因 / Cause.
                reason: u8,
            });
        number!(/// 主动 / Voluntary.
            RIDE_VOLUNTARY: u8 = 0);
        number!(/// 载具移除 / Vehicle removed.
            RIDE_VEHICLE_REMOVED: u8 = 1);
        number!(/// 乘客移除 / Passenger removed.
            RIDE_PASSENGER_REMOVED: u8 = 2);
        number!(/// 换维度 / Dimension change.
            RIDE_DIMENSION: u8 = 3);
        number!(/// 其它强制解绑 / Other forced change.
            RIDE_OTHER: u8 = 4);
        number!(/// 本地控制台命令 / Local console command.
            CONSOLE_COMMAND: u16 = 47);
        record!(/// 解析前的本地控制台输入 / Local console input before parsing.
            ConsoleCommand {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 去掉一个前导斜杠后的输入 / Input with one optional leading slash removed.
                text: Str,
            });
        callback!(/// 复制本次监听器的响应文本 / Copy the current listener's response.
            NetworkReplyFn(value: Str) -> Status);
        number!(/// 认证后登录前 / Authenticated pre-login.
            PRE_LOGIN: u16 = 48);
        record!(/// 登录准入快照 / Login admission snapshot.
            PreLogin {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 认证身份 / Authenticated identity.
                uuid: Uuid,
                /// 认证名字 / Authenticated name.
                name: Str,
                /// 玩家地址 / Player address.
                address: Str,
                /// 当前断开原因 / Current refusal reason.
                reason: Str,
                /// 设置断开原因 / Set refusal reason.
                reply: Option<NetworkReplyFn>,
            });
        number!(/// 服务器列表查询 / Server list request.
            SERVER_LIST_PING: u16 = 49);
        record!(/// 可编辑的服务器列表字段 / Editable server listing.
            ServerListPing {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 列表各项的 JSON，见 docs/plugin-api.md / JSON of every listing field, see docs/plugin-api.md.
                listing: Str,
                /// 写回列表字段 / Replace listing fields.
                reply: Option<NetworkReplyFn>,
            });
        number!(/// 玩家通道载荷 / Player channel payload.
            PLUGIN_MESSAGE: u16 = 50);
        record!(/// 玩家所在岛收到的载荷 / Payload received on the player's island.
            PluginMessage {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 通道 / Channel.
                channel: Str,
                /// 数据 / Bytes.
                data: Bytes,
            });
        number!(/// 爆炸毁方块前 / Explosion about to destroy blocks.
            BLOCK_EXPLODE: u16 = 51);
        record!(/// 爆炸毁方块前；格列表经宿主表读写 / Before an explosion destroys blocks; cells via the host table.
            BlockExplode {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 爆炸中心 / Centre.
                location: Location,
                /// 爆炸强度 / Power.
                power: f32,
                /// 直接来源实体的注册号，没有时为负一 / Direct source entity type or minus one.
                source_type: i32,
                /// 直接来源实体，没有时为零 / Direct source entity or zero.
                source: Handle,
            });
        number!(/// 活塞推拉前 / Piston about to move blocks.
            PISTON_MOVE: u16 = 52);
        record!(/// 活塞推拉前 / Piston about to move blocks.
            PistonMove {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 活塞座 / Piston base.
                pos: BlockPos,
                /// 活塞朝向 / Piston facing.
                direction: u8,
                /// 伸出为一，粘性活塞回拉为零 / One when extending, zero for a sticky pull.
                extending: u8,
                /// 被推动的格，BlockPos 数组 / Moved cells as a BlockPos array.
                moved: Bytes,
                /// 被打掉的格，BlockPos 数组 / Destroyed cells as a BlockPos array.
                destroyed: Bytes,
            });
        number!(/// 流体流入前 / Fluid about to flow.
            FLUID_FLOW: u16 = 53);
        record!(/// 流体流入前 / Fluid about to flow.
            FluidFlow {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 流出的格 / Source cell.
                from: BlockPos,
                /// 流入的格 / Target cell.
                to: BlockPos,
                /// 流向 / Direction.
                direction: u8,
                /// 目标原状态 / Previous target state.
                previous: Handle,
                /// 流入后的流体方块 / Proposed fluid block.
                proposed: Handle,
            });
        number!(/// 火烧毁方块前 / Fire about to burn a block.
            BLOCK_BURN: u16 = 54);
        record!(/// 火烧毁方块前 / Fire about to burn a block.
            BlockBurn {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 火所在格 / Fire cell.
                fire: BlockPos,
                /// 被烧的格 / Burning cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 换成的火或空气 / Fire or air.
                proposed: Handle,
            });
        number!(/// 火蔓延前 / Fire about to spread.
            FIRE_SPREAD: u16 = 55);
        record!(/// 火蔓延前 / Fire about to spread.
            FireSpread {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 火所在格 / Fire cell.
                fire: BlockPos,
                /// 新火的格 / Target cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 新火 / Fire state.
                proposed: Handle,
            });
        number!(/// 随机刻生长前 / Random tick growth.
            BLOCK_GROW: u16 = 56);
        record!(/// 随机刻生长前 / Random tick growth.
            BlockGrow {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 变化的格 / Cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
            });
        number!(/// 蔓延到别的格前 / Spread to another cell.
            BLOCK_SPREAD: u16 = 57);
        record!(/// 蔓延到别的格前 / Spread to another cell.
            BlockSpread {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 来源格 / Source cell.
                source: BlockPos,
                /// 目标格 / Target cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
            });
        number!(/// 树叶消失前 / Leaves about to decay.
            LEAVES_DECAY: u16 = 58);
        record!(/// 树叶消失前 / Leaves about to decay.
            LeavesDecay {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 树叶格 / Leaves cell.
                pos: BlockPos,
                /// 树叶状态 / Leaves state.
                state: Handle,
            });
        number!(/// 方块形成前 / Block about to form.
            BLOCK_FORM: u16 = 59);
        record!(/// 天气、流体、环境或实体让方块形成前 / Before weather, fluids, surroundings or an entity form a block.
            BlockForm {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 变化的格 / Cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
                /// 造成形成的实体或玩家，零表示世界自己 / Forming entity or player, zero for the world.
                entity: Handle,
            });
        number!(/// 方块消退前 / Block about to fade.
            BLOCK_FADE: u16 = 60);
        record!(/// 方块融化、干涸或消退前 / Before a block melts, dries or fades.
            BlockFade {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 变化的格 / Cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
            });
        number!(/// 实体改方块前 / Entity about to change a block.
            ENTITY_CHANGE_BLOCK: u16 = 61);
        record!(/// 生物或玩家改动一格方块前 / Before a mob or player changes one block.
            EntityChangeBlock {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体或玩家 / Entity or player.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 变化的格 / Cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
            });
        number!(/// 骨粉催熟后 / Bone meal growth.
            BLOCK_FERTILIZE: u16 = 62);
        record!(/// 骨粉催熟改动了方块；格列表经宿主表读写 / Bone meal changed blocks; cells via the host table.
            BlockFertilize {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 用骨粉的玩家，零表示发射器 / Player, zero for a dispenser.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 施骨粉的格 / Fertilized cell.
                pos: BlockPos,
            });
        number!(/// 耕地湿度变化前 / Farmland moisture change.
            MOISTURE_CHANGE: u16 = 63);
        record!(/// 耕地变湿或变干前 / Before farmland gets wetter or drier.
            MoistureChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 耕地格 / Farmland cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
            });
        number!(/// 海绵吸水前 / Sponge about to absorb.
            SPONGE_ABSORB: u16 = 64);
        record!(/// 海绵吸水前；要吸掉的格经宿主表读写 / Before a sponge absorbs; cells via the host table.
            SpongeAbsorb {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 海绵格 / Sponge cell.
                pos: BlockPos,
            });
        number!(/// 炼药锅水位变化前 / Cauldron level change.
            CAULDRON_LEVEL_CHANGE: u16 = 65);
        record!(/// 炼药锅里的东西或层数变化前 / Before a cauldron's contents or level change.
            CauldronLevelChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 相关实体或玩家，零表示无 / Entity or player, zero if none.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 炼药锅格 / Cauldron cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 拟写状态 / Proposed state.
                proposed: Handle,
                /// 原因编号 / Reason.
                reason: u8,
            });
        number!(/// 炼药锅变化原因：用桶舀走 / Cauldron change: Scooped with a bucket.
            CAULDRON_BUCKET_FILL: u8 = 0);
        number!(/// 炼药锅变化原因：倒桶 / Cauldron change: Emptied a bucket into it.
            CAULDRON_BUCKET_EMPTY: u8 = 1);
        number!(/// 炼药锅变化原因：装水瓶 / Cauldron change: Filled a bottle.
            CAULDRON_BOTTLE_FILL: u8 = 2);
        number!(/// 炼药锅变化原因：倒水瓶 / Cauldron change: Poured a water bottle.
            CAULDRON_BOTTLE_EMPTY: u8 = 3);
        number!(/// 炼药锅变化原因：洗旗帜 / Cauldron change: Washed a banner.
            CAULDRON_BANNER_WASH: u8 = 4);
        number!(/// 炼药锅变化原因：洗染色物品 / Cauldron change: Washed a dyed item.
            CAULDRON_ARMOR_WASH: u8 = 5);
        number!(/// 炼药锅变化原因：洗潜影盒 / Cauldron change: Washed a shulker box.
            CAULDRON_SHULKER_WASH: u8 = 6);
        number!(/// 炼药锅变化原因：着火的实体灭火 / Cauldron change: A burning entity was extinguished.
            CAULDRON_EXTINGUISH: u8 = 7);
        number!(/// 炼药锅变化原因：雨、雪或滴水石锥 / Cauldron change: Rain, snow or dripstone.
            CAULDRON_NATURAL_FILL: u8 = 8);
        number!(/// 方块传送前 / Block about to teleport.
            BLOCK_TELEPORT: u16 = 66);
        record!(/// 龙蛋传送前 / Before a dragon egg teleports.
            BlockTeleport {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 原位置 / Origin.
                from: BlockPos,
                /// 目标位置 / Destination.
                to: BlockPos,
                /// 方块状态 / Block state.
                state: Handle,
            });
        number!(/// 方块被点着前 / Block about to be ignited.
            BLOCK_IGNITE: u16 = 67);
        record!(/// 闪电、爆炸、火球、末影水晶、打火石、火焰弹、发射器或着火的弹射物点火前 / Before lightning, explosions, fireballs, crystals, flint and steel, fire charges, dispensers or burning projectiles ignite a block.
            BlockIgnite {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 点火的实体、玩家或弹射物的主人，零表示无 / Igniting entity, player or projectile owner; zero if none.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 被点着的格 / Ignited cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 火，或点着的营火、蜡烛 / Fire, or the lit campfire or candle.
                proposed: Handle,
                /// 原因编号 / Cause.
                cause: u8,
            });
        number!(/// 点火原因：闪电 / Ignite cause: Lightning.
            IGNITE_LIGHTNING: u8 = 0);
        number!(/// 点火原因：爆炸放火 / Ignite cause: An explosion's fire.
            IGNITE_EXPLOSION: u8 = 1);
        number!(/// 点火原因：小火球 / Ignite cause: A small fireball.
            IGNITE_FIREBALL: u8 = 2);
        number!(/// 点火原因：末影水晶 / Ignite cause: An end crystal.
            IGNITE_ENDER_CRYSTAL: u8 = 3);
        number!(/// 点火原因：玩家用打火石 / Ignite cause: A player's flint and steel.
            IGNITE_FLINT_AND_STEEL: u8 = 4);
        number!(/// 点火原因：玩家用火焰弹 / Ignite cause: A player's fire charge.
            IGNITE_FIRE_CHARGE: u8 = 5);
        number!(/// 点火原因：发射器里的打火石 / Ignite cause: Flint and steel in a dispenser.
            IGNITE_DISPENSER: u8 = 6);
        number!(/// 点火原因：着火的弹射物 / Ignite cause: A burning projectile.
            IGNITE_ARROW: u8 = 7);
        number!(/// TNT 被点燃前 / TNT about to be primed.
            TNT_PRIME: u16 = 68);
        record!(/// TNT 方块变成点燃的 TNT 实体前 / Before a TNT block becomes primed TNT.
            TntPrime {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 点燃的实体、玩家或弹射物的主人，零表示无 / Priming entity, player or projectile owner; zero if none.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// TNT 格 / TNT cell.
                pos: BlockPos,
                /// 原因编号 / Cause.
                cause: u8,
            });
        number!(/// 点燃原因：火烧到 / Prime cause: Fire.
            PRIME_FIRE: u8 = 0);
        number!(/// 点燃原因：红石信号 / Prime cause: Redstone.
            PRIME_REDSTONE: u8 = 1);
        number!(/// 点燃原因：玩家用打火石或火焰弹 / Prime cause: A player's flint and steel or fire charge.
            PRIME_PLAYER: u8 = 2);
        number!(/// 点燃原因：爆炸 / Prime cause: An explosion.
            PRIME_EXPLOSION: u8 = 3);
        number!(/// 点燃原因：着火的弹射物 / Prime cause: A burning projectile.
            PRIME_PROJECTILE: u8 = 4);
        number!(/// 点燃原因：发射器里的打火石 / Prime cause: Flint and steel in a dispenser.
            PRIME_DISPENSER: u8 = 5);
        number!(/// 树或大型蘑菇长成后 / Tree or huge mushroom grown.
            STRUCTURE_GROW: u16 = 69);
        record!(/// 树苗长成树、蘑菇和菌长成大型蘑菇和大型菌之后；格列表用 event_blocks 读写 / After a sapling, mushroom or fungus grows into its structure; cells via event_blocks.
            StructureGrow {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 用骨粉的玩家，随机刻、发射器和村民为零 / Bone meal player; zero for random ticks, dispensers and villagers.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 树苗、蘑菇或菌所在格 / Sapling, mushroom or fungus cell.
                pos: BlockPos,
                /// 长之前的树苗、蘑菇或菌 / The sapling, mushroom or fungus before growing.
                previous: Handle,
                /// 骨粉催出来的为 1 / One when grown by bone meal.
                bonemeal: u8,
            });
        number!(/// 流动的流体原地变高变低或干涸前 / Flowing fluid about to change level or dry up.
            FLUID_LEVEL_CHANGE: u16 = 70);
        record!(/// FlowingFluid.tick 里非源头的流体按邻格重算出新的高度、和原来不同时，写入之前（Paper 的 FluidLevelChangeEvent） / Before a non-source fluid rewrites its own cell with a recomputed level or air.
            FluidLevelChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 流体格 / Fluid cell.
                pos: BlockPos,
                /// 原状态 / Previous state.
                previous: Handle,
                /// 新的流体方块，干涸时是空气 / New fluid block, or air when drying up.
                proposed: Handle,
            });
        number!(/// 发射器或投掷器发出物品前 / Dispenser or dropper about to dispense.
            BLOCK_DISPENSE: u16 = 71);
        record!(/// 发射器按物品行为发出、投掷器往前面扔出一件物品之前（Paper 的 BlockDispenseEvent） / Before a dispenser runs an item behaviour or a dropper throws an item.
            BlockDispense {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 发射器或投掷器 / Dispenser or dropper cell.
                pos: BlockPos,
                /// 选中格子里的物品编号 / Item id in the chosen slot.
                item: i32,
                /// 选中格子里的数量 / Count in the chosen slot.
                count: i32,
                /// 选中的格子 / Chosen slot.
                slot: u8,
                /// 朝向 / Facing.
                direction: u8,
                /// 投掷器为 1 / One for a dropper.
                dropper: u8,
            });
        number!(/// 熔炉烧掉一个燃料前 / Furnace about to consume fuel.
            FURNACE_BURN: u16 = 72);
        record!(/// 熔炉、高炉或烟熏炉点火消耗一个燃料前；燃烧刻数用 event_amount 读写（Paper 的 FurnaceBurnEvent） / Before a furnace lights up on a fuel item; burn ticks via event_amount.
            FurnaceBurn {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 熔炉格 / Furnace cell.
                pos: BlockPos,
                /// 燃料物品编号 / Fuel item id.
                fuel: i32,
                /// 官方算出的燃烧刻数 / Vanilla burn ticks.
                burn_time: i32,
                /// COOK_* 炉子种类 / COOK_* station.
                station: u8,
            });
        number!(/// 熔炉或营火烧好一件前 / Furnace or campfire about to finish a cook.
            BLOCK_COOK: u16 = 73);
        record!(/// 熔炉、高炉、烟熏炉把原料烧成产物，或营火烤好一件之前（Paper 的 FurnaceSmeltEvent、BlockCookEvent） / Before a furnace or campfire turns an ingredient into its result.
            BlockCook {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 炉子或营火格 / Furnace or campfire cell.
                pos: BlockPos,
                /// 原料物品编号 / Ingredient item id.
                source: i32,
                /// 产物物品编号 / Result item id.
                result: i32,
                /// 产物数量 / Result count.
                count: i32,
                /// COOK_* 炉子种类 / COOK_* station.
                station: u8,
                /// 营火的格子，熔炉为零 / Campfire slot, zero for furnaces.
                slot: u8,
            });
        number!(/// 炉子种类：熔炉 / Station: Furnace.
            COOK_FURNACE: u8 = 0);
        number!(/// 炉子种类：高炉 / Station: Blast furnace.
            COOK_BLAST_FURNACE: u8 = 1);
        number!(/// 炉子种类：烟熏炉 / Station: Smoker.
            COOK_SMOKER: u8 = 2);
        number!(/// 炉子种类：营火 / Station: Campfire.
            COOK_CAMPFIRE: u8 = 3);
        number!(/// 酿造台酿好前 / Brewing stand about to finish.
            BREW: u16 = 74);
        record!(/// 酿造台倒计时到零、把三格药水换成产物之前（Paper 的 BrewEvent） / Before a brewing stand turns its bottles into the results.
            Brew {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 酿造台格 / Brewing stand cell.
                pos: BlockPos,
                /// 材料物品编号 / Ingredient item id.
                ingredient: i32,
                /// 剩余燃料次数 / Remaining fuel uses.
                fuel: i32,
            });
        number!(/// 漏斗或投掷器在容器间搬一件物品前 / Hopper or dropper about to move an item.
            INVENTORY_MOVE_ITEM: u16 = 75);
        record!(/// 漏斗往外送、往里吸，漏斗矿车往里吸，投掷器往前面的容器塞一件物品之前（Paper 的 InventoryMoveItemEvent） / Before a hopper pushes or pulls, a hopper minecart pulls, or a dropper inserts an item between containers.
            InventoryMoveItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 来源容器所在格 / Source container cell.
                from: BlockPos,
                /// 目标容器所在格 / Destination container cell.
                to: BlockPos,
                /// 来源是实体容器时的实体，否则为零 / Source entity container, or zero.
                from_entity: Handle,
                /// 目标是实体容器时的实体，否则为零 / Destination entity container, or zero.
                to_entity: Handle,
                /// 搬的物品编号 / Moved item id.
                item: i32,
                /// 搬的数量 / Moved count.
                count: i32,
                /// 来源发起（漏斗送出、投掷器）为 1，目标吸取为 0 / One when the source pushes, zero when the destination pulls.
                source_initiated: u8,
            });
        number!(/// 音符盒奏响前 / Note block about to play.
            NOTE_PLAY: u16 = 76);
        record!(/// 音符盒被敲、被右键或收到红石信号、排下奏响的方块事件之前（Paper 的 NotePlayEvent） / Before a note block queues its play event from a hit, a use or redstone.
            NotePlay {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 敲或右键的玩家，红石为零 / Player who hit or used it; zero for redstone.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 音符盒 / Note block cell.
                pos: BlockPos,
                /// 乐器，按官方 NoteBlockInstrument 的顺序从零编号 / Instrument, numbered in vanilla NoteBlockInstrument order.
                instrument: u8,
                /// 音高 0–24 / Note 0–24.
                note: u8,
            });
        number!(/// 钟被敲响前 / Bell about to ring.
            BELL_RING: u16 = 77);
        record!(/// 钟被玩家、弹射物、村民、红石或爆炸敲响之前（Paper 的 BellRingEvent） / Before a bell rings from a player, a projectile, a villager, redstone or an explosion.
            BellRing {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 敲钟的实体、玩家或弹射物，红石和爆炸为零 / Ringing entity, player or projectile; zero for redstone and explosions.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 钟 / Bell cell.
                pos: BlockPos,
                /// 敲击方向（Direction 编号），没给方向时是钟的朝向 / Hit direction id, the bell's facing when none is given.
                direction: u8,
            });
        number!(/// 方块收到游戏事件前 / Block about to accept a game event.
            BLOCK_RECEIVE_GAME_EVENT: u16 = 78);
        record!(/// 幽匿感测体、校频幽匿感测体、幽匿尖啸体收下一次振动，或幽匿催发体收下一次死亡之前（Paper 的 BlockReceiveGameEvent 的子集） / Before a sculk sensor, calibrated sensor or shrieker accepts a vibration, or a catalyst accepts a death.
            BlockReceiveGameEvent {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 振动或死亡的来源实体或玩家，没有时为零 / Source entity or player of the event; zero if none.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 收事件的方块 / Receiving block cell.
                pos: BlockPos,
                /// 事件源 X / Event source X.
                x: f64,
                /// 事件源 Y / Event source Y.
                y: f64,
                /// 事件源 Z / Event source Z.
                z: f64,
                /// 游戏事件注册表编号 / Game event registry id.
                game_event: u8,
            });
        number!(/// 方块掉经验前 / Block about to drop experience.
            BLOCK_EXP: u16 = 79);
        record!(/// 矿石、幽匿方块或刷怪笼被破坏、算出要掉的经验之后、生成经验球之前；经验值用 event_amount 读写，不可取消（Paper 的 BlockExpEvent） / After a broken ore, sculk block or spawner computes its experience and before orbs spawn; amount via event_amount, not cancellable.
            BlockExp {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 被破坏的格 / Broken cell.
                pos: BlockPos,
                /// 被破坏的方块 / Broken block state.
                state: Handle,
                /// 官方算出的经验 / Vanilla experience.
                experience: i32,
            });
        number!(/// 传送门或末地平台生成前 / Portal or end platform about to be built.
            PORTAL_CREATE: u16 = 80);
        record!(/// 火点着黑曜石框架生成下界传送门、实体穿过下界传送门时在对面建门，或玩家进末地时补黑曜石平台之前（Paper 的 PortalCreateEvent） / Before fire lights a nether portal, a paired portal is built for a traveller, or the end platform is placed.
            PortalCreate {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 造成生成的实体或玩家，不知道时为零 / Entity or player causing it; zero when unknown.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 要写的格的最小角 / Minimum corner of the cells to write.
                min: BlockPos,
                /// 要写的格的最大角（含） / Maximum corner, inclusive.
                max: BlockPos,
                /// PORTAL_* 原因 / PORTAL_* reason.
                reason: u8,
            });
        number!(/// 传送门生成原因：火点着框架 / Portal reason: fire lit a frame.
            PORTAL_FIRE: u8 = 0);
        number!(/// 传送门生成原因：对面建门 / Portal reason: paired portal for a traveller.
            PORTAL_NETHER_PAIR: u8 = 1);
        number!(/// 传送门生成原因：末地平台 / Portal reason: end platform.
            PORTAL_END_PLATFORM: u8 = 2);
        number!(/// 方块被破坏、掉落物生成前 / Broken block about to drop items.
            BLOCK_DROP_ITEM: u16 = 81);
        record!(/// 方块被玩家挖掉、被爆炸炸掉、被实体破坏或因活塞、水流、失去支撑等被打掉，算出掉落物之后、生成掉落物实体之前；掉落列表用 event_items 读写（Paper 的 BlockDropItemEvent，这里覆盖所有掉落路径） / After a broken block computes its drops and before the item entities spawn; the list via event_items.
            BlockDropItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 挖掉方块的玩家，或间接来源是玩家的爆炸里的那个玩家；其余为零 / Mining player, or the player behind a blast; zero otherwise.
                player: Handle,
                /// 破坏方块的实体或爆炸的直接来源，零表示无 / Breaking entity or blast source; zero if none.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 被破坏的格 / Broken cell.
                pos: BlockPos,
                /// 被破坏的方块状态 / Broken block state.
                state: Handle,
                /// 原因编号 DROP_* / Cause, one of DROP_*.
                cause: u8,
            });
        number!(/// 玩家挖掉 / Mined by a player.
            DROP_PLAYER: u8 = 0);
        number!(/// 爆炸 / An explosion.
            DROP_EXPLOSION: u8 = 1);
        number!(/// 实体破坏（destroyBlock 带实体） / Destroyed by an entity.
            DROP_ENTITY: u8 = 2);
        number!(/// 活塞、水流、失去支撑、树叶腐烂等方块逻辑 / Pistons, water, lost support, leaf decay and other block logic.
            DROP_BLOCK: u8 = 3);
        number!(/// 熔炉、营火或酿造台开始烧一件前 / Furnace, campfire or brewing stand about to start an item.
            COOK_START: u16 = 82);
        record!(/// 熔炉类开始烧下一件原料、营火放上食物、酿造台开始一轮酿造时，定下总时长之前；总刻数用 event_amount 读写，不可取消（Paper 的 FurnaceStartSmeltEvent、CampfireStartEvent、BrewingStartEvent） / Before a furnace starts its next input, a campfire takes food or a brewing stand starts a brew; total ticks via event_amount, not cancellable.
            CookStart {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 方块格 / Block cell.
                pos: BlockPos,
                /// COOK_* 种类，酿造台是 COOK_BREWING_STAND / COOK_* station; COOK_BREWING_STAND for brewing stands.
                station: u8,
                /// 原料或材料物品编号 / Input or ingredient item id.
                item: i32,
                /// 官方算出的总刻数 / Vanilla total ticks.
                total: i32,
            });
        number!(/// 酿造台 / Brewing stand.
            COOK_BREWING_STAND: u8 = 4);
        number!(/// 玩家从熔炉取出成品、拿经验前 / Player taking furnace output and experience.
            FURNACE_EXTRACT: u16 = 83);
        record!(/// 玩家从熔炉、高炉或烟熏炉取出成品、按配方统计生成经验球之前；经验用 event_amount 读写，不可取消（Paper 的 FurnaceExtractEvent） / Before orbs spawn for a player taking furnace output; experience via event_amount, not cancellable.
            FurnaceExtract {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 取出的玩家 / Taking player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 炉子格 / Furnace cell.
                pos: BlockPos,
                /// COOK_* 炉子种类 / COOK_* station.
                station: u8,
                /// 官方算出的经验 / Vanilla experience.
                experience: i32,
            });
        number!(/// 酿造台吃燃料前 / Brewing stand about to consume fuel.
            BREWING_FUEL: u16 = 84);
        record!(/// 酿造台燃料用完、从燃料格吃一个烈焰粉之前；补上的次数用 event_amount 读写（Paper 的 BrewingStandFuelEvent） / Before a brewing stand eats a fuel item; the refilled uses via event_amount.
            BrewingFuel {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 酿造台 / Brewing stand.
                pos: BlockPos,
                /// 燃料物品编号 / Fuel item id.
                fuel: i32,
                /// 官方补上的次数 / Vanilla refilled uses.
                uses: i32,
            });
        number!(/// 漏斗或漏斗矿车吸地上物品前 / Hopper or hopper minecart about to pick up an item entity.
            INVENTORY_PICKUP_ITEM: u16 = 85);
        record!(/// 漏斗方块或漏斗矿车把一个物品实体（整堆或一部分）吸进自己之前（Paper 的 InventoryPickupItemEvent） / Before a hopper block or hopper minecart absorbs an item entity.
            InventoryPickupItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 漏斗格，漏斗矿车是它所在的格 / Hopper cell, or the cell a hopper minecart is in.
                pos: BlockPos,
                /// 漏斗矿车，方块漏斗为零 / Hopper minecart; zero for a hopper block.
                cart: Handle,
                /// 地上的物品实体 / The item entity.
                item_entity: Handle,
                /// 物品编号 / Item id.
                item: i32,
                /// 地上这一堆的数量 / Stack count on the ground.
                count: i32,
            });
        number!(/// 发射器给实体穿装备前 / Dispenser about to equip an entity.
            BLOCK_DISPENSE_ARMOR: u16 = 86);
        record!(/// 发射器把盔甲、鞍、地毯、狼铠这类可装备物品穿到前面的实体身上之前（Paper 的 BlockDispenseArmorEvent） / Before a dispenser equips the entity in front with an equippable item.
            BlockDispenseArmor {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 发射器 / Dispenser.
                pos: BlockPos,
                /// 要穿上装备的实体 / Entity to equip.
                entity: Handle,
                /// 物品编号 / Item id.
                item: i32,
                /// 装备栏位（Equippable 的 slot 编号） / Equipment slot (the Equippable slot id).
                slot: u8,
            });
        number!(/// 发射器剪实体前 / Dispenser about to shear an entity.
            BLOCK_SHEAR_ENTITY: u16 = 87);
        record!(/// 发射器里的剪刀剪羊、哞菇、沼骸、雪傀儡或硫磺立方之前（Paper 的 BlockShearEntityEvent）；剪拴绳不经过这里 / Before a dispenser's shears shear a sheep, mooshroom, bogged, snow golem or sulfur cube; leash snipping is not included.
            BlockShearEntity {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 发射器 / Dispenser.
                pos: BlockPos,
                /// 要剪的实体 / Entity to shear.
                entity: Handle,
                /// 剪刀物品编号 / Shears item id.
                tool: i32,
            });
        number!(/// 合成器合成前 / Crafter about to craft.
            CRAFTER_CRAFT: u16 = 88);
        record!(/// 合成器收到红石信号、找到配方算出成品之后，吐出成品和消耗材料之前；成品用 event_items 读写（Paper 的 CrafterCraftEvent） / After a crafter assembles its result and before it ejects it and spends the grid; the result via event_items.
            CrafterCraft {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 合成器 / Crafter.
                pos: BlockPos,
                /// 官方成品物品编号 / Vanilla result item id.
                item: i32,
                /// 官方成品数量 / Vanilla result count.
                count: i32,
            });
        number!(/// 堆肥桶收下一件物品前 / Composter about to take an item.
            COMPOST_ITEM: u16 = 89);
        record!(/// 玩家右键或漏斗往堆肥桶里放一件可堆肥物品、抽完要加几层之后，写入之前；层数用 event_amount 读写（Paper 的 CompostItemEvent、EntityCompostItemEvent） / After a composter rolls the layers for an item from a player or a hopper and before it writes; layers via event_amount.
            CompostItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 放物品的玩家，漏斗为零 / Composting player; zero for a hopper.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 堆肥桶 / Composter.
                pos: BlockPos,
                /// 物品编号 / Item id.
                item: i32,
                /// 官方抽出的层数，0 表示这次不加层 / Vanilla rolled layers; zero adds none.
                layers: i32,
            });
        number!(/// 刷怪笼或试炼刷怪笼刷出一只前 / Spawner or trial spawner about to spawn a mob.
            SPAWNER_SPAWN: u16 = 90);
        record!(/// 刷怪笼（含刷怪笼矿车）或试炼刷怪笼构造好一只生物、通过全部生成检查之后，放进世界之前（Paper 的 SpawnerSpawnEvent、TrialSpawnerSpawnEvent） / After a spawner or trial spawner builds a mob that passed every spawn check and before it enters the world.
            SpawnerSpawn {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 刷怪笼格，刷怪笼矿车是它所在的格 / Spawner cell; a spawner minecart's own cell.
                pos: BlockPos,
                /// 刚构造、还没进世界的生物 / The mob, built but not yet in the world.
                entity: Handle,
                /// 实体类型 / Entity type.
                entity_type: i32,
                /// 落点 / Spawn location.
                location: Location,
                /// 试炼刷怪笼为 1 / One for a trial spawner.
                trial: u8,
            });
        number!(/// 信标给一个玩家加效果前 / Beacon about to give a player an effect.
            BEACON_EFFECT: u16 = 91);
        record!(/// 信标每 80 刻给范围内每个玩家加主效果或副效果之前，每个玩家每个效果一次（Paper 的 BeaconEffectEvent） / Before a beacon's 80-tick pulse gives one player its primary or secondary effect; once per player and effect.
            BeaconEffect {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 信标 / Beacon.
                pos: BlockPos,
                /// 效果注册表编号 / Effect registry id.
                effect: i32,
                /// 效果等级减一 / Amplifier.
                amplifier: i32,
                /// 持续刻数 / Duration in ticks.
                duration: i32,
                /// 主效果为 1 / One for the primary effect.
                primary: u8,
            });
        number!(/// 宝库或试炼刷怪笼弹出奖励前 / Vault or trial spawner about to dispense loot.
            BLOCK_DISPENSE_LOOT: u16 = 92);
        record!(/// 宝库收下钥匙、算出奖励之后解锁之前，或试炼刷怪笼算出一轮奖励之后弹出之前；奖励用 event_items 读写（Paper 的 BlockDispenseLootEvent） / After a vault resolves its reward for a key and before it unlocks, or a trial spawner resolves a reward and before ejecting; the loot via event_items.
            BlockDispenseLoot {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 插钥匙的玩家，试炼刷怪笼为零 / Key player; zero for a trial spawner.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 宝库或试炼刷怪笼 / Vault or trial spawner.
                pos: BlockPos,
                /// 试炼刷怪笼为 1 / One for a trial spawner.
                trial: u8,
            });
        number!(/// 宝库换状态前 / Vault about to change state.
            VAULT_CHANGE_STATE: u16 = 93);
        record!(/// 宝库在不活动、活动、解锁、弹出四种状态之间切换、写方块之前（Paper 的 VaultChangeStateEvent） / Before a vault switches between inactive, active, unlocking and ejecting and writes its block.
            VaultChangeState {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 插钥匙解锁的玩家，其余为零 / Key player for unlocking; zero otherwise.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 宝库 / Vault.
                pos: BlockPos,
                /// 原状态，VAULT_* / Previous state.
                from: u8,
                /// 新状态，VAULT_* / New state.
                to: u8,
            });
        number!(/// 不活动 / Inactive.
            VAULT_INACTIVE: u8 = 0);
        number!(/// 活动 / Active.
            VAULT_ACTIVE: u8 = 1);
        number!(/// 解锁 / Unlocking.
            VAULT_UNLOCKING: u8 = 2);
        number!(/// 弹出 / Ejecting.
            VAULT_EJECTING: u8 = 3);
        number!(/// 监守者或悦灵收下一次振动前 / Warden or allay about to accept a vibration.
            ENTITY_RECEIVE_GAME_EVENT: u16 = 94);
        record!(/// 监守者或悦灵这类实体监听者通过事件过滤和羊毛遮挡、要把一次游戏事件记成振动候选之前；BlockReceiveGameEvent 的实体侧，Paper 没有对应事件 / Before an entity listener such as a warden or allay records a game event as a vibration candidate; the entity side of BlockReceiveGameEvent, with no Paper counterpart.
            EntityReceiveGameEvent {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 收振动的实体 / Listening entity.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 发出事件的实体或玩家，零表示无 / Source entity or player; zero if none.
                source_entity: Handle,
                /// 游戏事件注册表编号 / Game event registry id.
                event: u8,
                /// 事件源坐标 / Event source position.
                location: Location,
            });
        number!(/// 玩家开始挖一格前 / Player about to start digging a block.
            BLOCK_DAMAGE: u16 = 95);
        record!(/// 生存或冒险模式的玩家开始挖一格（START_DESTROY_BLOCK）、敲过方块算出这一下的进度之后，决定是否当场挖掉之前（Paper 的 BlockDamageEvent）；是否瞬间挖掉用 event_amount 读写，0 或 1 / After a survival or adventure player starts digging and the first hit's progress is known, before deciding whether the block breaks at once; instant break via event_amount, 0 or 1.
            BlockDamage {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 挖方块的玩家 / Digging player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 被挖的格 / Dug cell.
                pos: BlockPos,
                /// 方块状态 / Block state.
                state: Handle,
                /// 点到的面，Direction 编号 / Clicked face, a Direction id.
                face: u8,
                /// 主手物品编号 / Main-hand item id.
                item: i32,
                /// 官方判定是否当场挖掉 / Whether vanilla breaks it at once.
                insta_break: u8,
            });
        number!(/// 玩家中途放弃挖一格 / Player stopped digging a block midway.
            BLOCK_DAMAGE_ABORT: u16 = 96);
        record!(/// 玩家挖到一半放弃（ABORT_DESTROY_BLOCK），清掉裂纹之后（Paper 的 BlockDamageAbortEvent）；不可取消 / After a player aborts digging and the cracks are cleared; not cancellable.
            BlockDamageAbort {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 挖方块的玩家 / Digging player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 放弃的格 / Aborted cell.
                pos: BlockPos,
                /// 方块状态 / Block state.
                state: Handle,
                /// 主手物品编号 / Main-hand item id.
                item: i32,
            });
        number!(/// 放方块前的能否放置判断 / Whether a block may be placed.
            BLOCK_CAN_BUILD: u16 = 97);
        record!(/// 玩家或发射器用方块物品放方块，算出要放的状态和官方的能否放置判断（站得住、不被实体挡住）之后（Paper 的 BlockCanBuildEvent）；能否放置用 event_amount 读写，0 或 1，不可取消 / After a player or dispenser placing a block item computes the state and vanilla's placeability (survival and no entity in the way); placeability via event_amount, 0 or 1, not cancellable.
            BlockCanBuild {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 放方块的玩家，发射器为零 / Placing player; zero for a dispenser.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 要放的格 / Target cell.
                pos: BlockPos,
                /// 要放的方块状态 / State to place.
                state: Handle,
                /// 官方判定能否放置 / Vanilla's placeability.
                buildable: u8,
            });
        number!(/// 玩家右键收获方块前 / Player about to harvest a block.
            PLAYER_HARVEST_BLOCK: u16 = 98);
        record!(/// 玩家右键摘甜浆果、摘发光浆果或用剪刀从满蜜的蜂巢剪下蜜脾，算出收获物之后、掉出来之前（Paper 的 PlayerHarvestBlockEvent）；收获物用 event_items 读写 / After a player's harvest of sweet berries, glow berries or honeycomb computes the items and before they drop; the items via event_items.
            PlayerHarvestBlock {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 收获的玩家 / Harvesting player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 被收获的格 / Harvested cell.
                pos: BlockPos,
                /// 收获前的方块状态 / Block state before the harvest.
                state: Handle,
                /// 用的手，0 主手 1 副手 / Hand, 0 main and 1 off.
                hand: u8,
            });
        number!(/// 玩家剪实体前 / Player about to shear an entity.
            PLAYER_SHEAR_ENTITY: u16 = 99);
        record!(/// 玩家拿剪刀右键可以剪的羊、哞菇、沼骸、雪傀儡或硫磺方块怪，算出要掉的东西之后、剪之前（Paper 的 PlayerShearEntityEvent）；掉落用 event_items 读写 / After a player's shears compute what a shearable sheep, mooshroom, bogged, snow golem or sulfur cube drops and before the cut; the drops via event_items.
            PlayerShearEntity {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 剪的玩家 / Shearing player.
                player: Handle,
                /// 被剪的实体 / Sheared entity.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 剪刀物品编号 / Shears item id.
                tool: i32,
                /// 用的手，0 主手 1 副手 / Hand, 0 main and 1 off.
                hand: u8,
            });
        number!(/// 玩家钓鱼 / Player fishing.
            PLAYER_FISH: u16 = 100);
        record!(/// 抛竿、浮漂刻和收竿。浮漂刻在并行驱动的原检查点同步询问持岛线程，仅 FISH_CAUGHT_FISH 可读写收获物，FISH_FAILED_ATTEMPT 只读。
            /// Cast, bobber tick and reel-in. The parallel driver asks the island thread at the original bobber checks. Only FISH_CAUGHT_FISH exposes items. FISH_FAILED_ATTEMPT is read only.
            PlayerFish {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 钓鱼的玩家 / Fishing player.
                player: Handle,
                /// 浮漂，抛竿时为零 / Bobber; zero when casting.
                hook: Handle,
                /// 钩住的实体，没有为零 / Hooked entity; zero if none.
                caught: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// FISH_* 状态 / FISH_* state.
                state: u8,
                /// 用的手，0 主手 1 副手 / Hand, 0 main and 1 off.
                hand: u8,
            });
        number!(/// 抛竿 / Casting.
            FISH_CAST: u8 = 0);
        number!(/// 钓到东西 / Caught items.
            FISH_CAUGHT_FISH: u8 = 1);
        number!(/// 钩住实体 / Hooked an entity.
            FISH_CAUGHT_ENTITY: u8 = 2);
        number!(/// 浮漂落在地上 / Bobber on the ground.
            FISH_IN_GROUND: u8 = 3);
        number!(/// 空收 / Reeled in empty.
            FISH_REEL_IN: u8 = 4);
        number!(/// 即将咬钩 / About to bite.
            FISH_BITE: u8 = 5);
        number!(/// 咬钩期结束，鱼已跑掉，只通知 / Missed bite, notification only.
            FISH_FAILED_ATTEMPT: u8 = 6);
        number!(/// 已引来鱼，开始接近浮漂 / A fish starts approaching the bobber.
            FISH_LURED: u8 = 7);
        number!(/// 玩家上床前 / Player about to get into bed.
            PLAYER_BED_ENTER: u16 = 101);
        record!(/// 玩家右键床、官方算完能不能睡（时间、怪物、距离、遮挡）之后、躺下和设重生点之前（Paper 的 PlayerBedEnterEvent）；能不能睡用 event_amount 读写，0 或 1 / After a player's bed click computes whether sleep is possible and before lying down or setting spawn; the verdict via event_amount, 0 or 1.
            PlayerBedEnter {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 上床的玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 床头 / Bed head.
                pos: BlockPos,
                /// 官方结果 BED_* / Vanilla result BED_*.
                result: u8,
            });
        number!(/// 能睡 / Sleep possible.
            BED_OK: u8 = 0);
        number!(/// 不是夜里也没有雷暴 / Not night nor thunder.
            BED_NOT_POSSIBLE_NOW: u8 = 1);
        number!(/// 附近有怪物 / Monsters nearby.
            BED_NOT_SAFE: u8 = 2);
        number!(/// 床太远 / Too far away.
            BED_TOO_FAR_AWAY: u8 = 3);
        number!(/// 床上方被挡住 / Obstructed.
            BED_OBSTRUCTED: u8 = 4);
        number!(/// 已经睡着或者不在人世 / Already asleep or dead.
            BED_OTHER_PROBLEM: u8 = 5);
        number!(/// 玩家下床时 / Player leaving bed.
            PLAYER_BED_LEAVE: u16 = 102);
        record!(/// 睡着的玩家起床、被叫醒或被强制叫醒、离开床之前（Paper 的 PlayerBedLeaveEvent），只通知 / Before a sleeping player leaves the bed, woken or forced; notice only.
            PlayerBedLeave {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 下床的玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 床头 / Bed head.
                pos: BlockPos,
                /// 官方 wakeImmediately：受伤、传送、换维度、退出为 1，自己起床和天亮为 0 / Vanilla wakeImmediately: 1 when hurt, teleported, changing dimension or quitting, 0 on getting up or morning.
                forced: u8,
            });
        number!(/// 实体引发的爆炸开始前 / Entity explosion about to start.
            EXPLOSION_PRIME: u16 = 103);
        record!(/// TNT、TNT 矿车、苦力怕、硫磺方块怪、凋灵之首、恶魂火球或末影水晶的爆炸开始之前，发爆炸游戏事件、算射线和伤实体之前（Paper 的 ExplosionPrimeEvent） / Before an explosion of TNT, a TNT minecart, a creeper, a sulfur cube, a wither skull, a ghast fireball or an end crystal starts, ahead of its game event, rays and damage.
            ExplosionPrime {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 爆炸的实体 / Exploding entity.
                source: Handle,
                /// 实体类型编号 / Entity type id.
                source_type: i32,
                /// 爆炸中心 / Explosion centre.
                location: Location,
                /// 爆炸强度 / Explosion power.
                power: f32,
                /// 是否放火 / Whether it sets fire.
                fire: u8,
            });
        number!(/// 非玩家实体穿过传送门前 / Non-player entity about to use a portal.
            ENTITY_PORTAL: u16 = 104);
        record!(/// 非玩家实体在下界传送门、末地传送门或末地折跃门里计时完成、要离开这个岛换维度或折跃之前（Paper 的 EntityPortalEvent）；玩家走 ChangeDimension 和 PlayerTeleport / Before a non-player entity done waiting in a nether portal, end portal or end gateway leaves for its destination; players use ChangeDimension and PlayerTeleport.
            EntityPortal {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 穿门的实体 / Travelling entity.
                entity: Handle,
                /// 实体类型编号 / Entity type id.
                entity_type: i32,
                /// 实体现在的位置 / Current position.
                location: Location,
                /// 目标维度 / Target dimension.
                to: Handle,
                /// 传送门种类 PORTAL_* / Portal kind PORTAL_*.
                portal: u8,
            });
        number!(/// 下界传送门 / Nether portal.
            PORTAL_NETHER: u8 = 0);
        number!(/// 末地传送门 / End portal.
            PORTAL_END: u8 = 1);
        number!(/// 末地折跃门 / End gateway.
            PORTAL_END_GATEWAY: u8 = 2);
        number!(/// 玩家切换潜行、疾跑或飞行前 / Player about to toggle sneaking, sprinting or flight.
            PLAYER_TOGGLE: u16 = 105);
        record!(/// 玩家的潜行键、疾跑或飞行状态要变的时候，写进服务端状态之前（Paper 的 PlayerToggleSneakEvent、PlayerToggleSprintEvent、PlayerToggleFlightEvent）；状态没变的包不触发 / Before a player's sneak key, sprint or flight state changes on the server; packets that change nothing do not fire.
            PlayerToggle {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 切换的是什么 TOGGLE_* / What toggles, TOGGLE_*.
                toggle: u8,
                /// 新状态，1 开 0 关 / New state, 1 on and 0 off.
                state: u8,
            });
        number!(/// 潜行键 / Sneak key.
            TOGGLE_SNEAK: u8 = 0);
        number!(/// 疾跑 / Sprinting.
            TOGGLE_SPRINT: u8 = 1);
        number!(/// 飞行 / Flight.
            TOGGLE_FLIGHT: u8 = 2);
        number!(/// 玩家交换主副手物品前 / Player about to swap hand items.
            PLAYER_SWAP_HANDS: u16 = 106);
        record!(/// 玩家按交换主副手键、两只手的物品不一样、交换之前（Paper 的 PlayerSwapHandItemsEvent，这里只能取消） / Before a player's swap-hands key exchanges two different hand items; cancel only.
            PlayerSwapHands {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 主手物品编号 / Main hand item id.
                main_hand: i32,
                /// 主手数量 / Main hand count.
                main_count: i32,
                /// 副手物品编号 / Off hand item id.
                off_hand: i32,
                /// 副手数量 / Off hand count.
                off_count: i32,
            });
        number!(/// 玩家物品掉耐久前 / Player's item about to lose durability.
            PLAYER_ITEM_DAMAGE: u16 = 107);
        record!(/// 玩家物品按耐久附魔算完这次要扣的耐久之后、写进物品之前（Paper 的 PlayerItemDamageEvent）；扣多少用 event_amount 读写 / After a player's item has its durability loss computed with enchantments and before it is written; the loss via event_amount.
            PlayerItemDamage {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 物品编号 / Item id.
                item: i32,
                /// 装备槽，见 WEAR_* / Equipment slot, see WEAR_*.
                hand: u8,
                /// 附魔前的扣减量 / Loss before enchantments.
                original: i32,
            });
        number!(/// 玩家物品用坏了 / Player's item broke.
            PLAYER_ITEM_BREAK: u16 = 108);
        record!(/// 玩家物品耐久用尽、数量减一之后（Paper 的 PlayerItemBreakEvent），只通知 / After a player's item runs out of durability and shrinks; notice only.
            PlayerItemBreak {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 物品编号 / Item id.
                item: i32,
                /// 装备槽，见 WEAR_* / Equipment slot, see WEAR_*.
                hand: u8,
            });
        number!(/// 主手 / Main hand.
            WEAR_MAIN_HAND: u8 = 0);
        number!(/// 副手 / Off hand.
            WEAR_OFF_HAND: u8 = 1);
        number!(/// 脚 / Feet.
            WEAR_FEET: u8 = 2);
        number!(/// 腿 / Legs.
            WEAR_LEGS: u8 = 3);
        number!(/// 胸 / Chest.
            WEAR_CHEST: u8 = 4);
        number!(/// 头 / Head.
            WEAR_HEAD: u8 = 5);
        number!(/// 生物捡起地上的物品前 / Mob about to pick up an item.
            ENTITY_PICKUP_ITEM: u16 = 109);
        record!(/// 生物在自己的刻里看中脚边一个掉落物、要捡起来之前（Paper 的 EntityPickupItemEvent 的生物那一半；玩家捡东西是 26 ItemPickup）。并行驱动按刻初那一堆询问，落地按地上实际剩余结算 / Before a mob picks up an item it wants in its own tick (the mob half of Paper's EntityPickupItemEvent; players use 26 ItemPickup). The parallel driver asks with the stack at tick start and settles against what is left on the ground.
            EntityPickupItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 捡东西的生物 / Picking mob.
                subject: EntitySubject,
                /// 地上的掉落物实体 / Item entity on the ground.
                item: Handle,
                /// 物品编号 / Item id.
                item_id: i32,
                /// 地上那堆的数量 / Count on the ground.
                count: i32,
            });
        number!(/// 非玩家实体自己传送前 / Non-player entity about to teleport itself.
            ENTITY_TELEPORT: u16 = 110);
        record!(/// 非玩家实体在自己的刻里找好落点、要传送过去之前：末影人、潜影贝、吃紫颂果的生物、跟丢主人的宠物、猫（Paper 的 EntityTeleportEvent）。并行驱动在原检查点同步询问持岛线程 / Before a non-player entity moves to the landing it found in its own tick: endermen, shulkers, mobs eating chorus fruit, pets catching up with their owner, cats. The parallel driver asks the island thread at the original check.
            EntityTeleport {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 传送的实体，位置是出发点 / Teleporting entity at its start.
                subject: EntitySubject,
                /// 落点 / Landing.
                to: Location,
            });
        number!(/// 玩家或实体着火前 / Player or entity about to catch fire.
            ENTITY_COMBUST: u16 = 111);
        record!(/// 玩家或实体着火前。并行驱动在原检查点同步询问持岛线程 / Before ignition. The parallel driver asks the island thread at the original check.
            EntityCombust {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 着火的实体 / Entity catching fire.
                subject: EntitySubject,
                /// 点火来源实体，零表示没有外部实体 / Source entity, zero without an external entity.
                combuster: Handle,
                /// 要着火的刻数 / Fire ticks to set.
                ticks: i32,
                /// 原因，COMBUST_* / Cause, COMBUST_*.
                cause: u8,
            });
        number!(/// 阳光 / Sunlight.
            COMBUST_SUN: u8 = 0);
        number!(/// 火、灵魂火 / Fire or soul fire.
            COMBUST_FIRE: u8 = 1);
        number!(/// 熔岩、熔岩炼药锅 / Lava.
            COMBUST_LAVA: u8 = 2);
        number!(/// 着火的箭 / Burning arrow.
            COMBUST_ARROW: u8 = 3);
        number!(/// 火焰附加或火矢 / Fire Aspect or Flame.
            COMBUST_ENCHANTMENT: u8 = 4);
        number!(/// 小火球 / Small fireball.
            COMBUST_FIREBALL: u8 = 5);
        number!(/// 着火的僵尸空手攻击 / An unarmed burning zombie.
            COMBUST_ZOMBIE: u8 = 6);
        number!(/// 雷击 / Lightning strike.
            COMBUST_LIGHTNING: u8 = 7);
        number!(/// 火球自身燃烧 / A fireball sustaining its own flames.
            COMBUST_PROJECTILE: u8 = 8);
        number!(/// 凋灵骷髅点燃新箭 / A wither skeleton igniting an arrow.
            COMBUST_WITHER_SKELETON: u8 = 9);
        number!(/// 停栖中的末影龙点燃弹射物 / A sitting dragon igniting a projectile.
            COMBUST_DRAGON: u8 = 10);
        number!(/// 掉落物到期 / Item expiry.
            ITEM_DESPAWN: u16 = 112);
        record!(/// 掉落物因年龄将被移除，拒绝时年龄归零 / Refusing age-based removal resets the age to zero.
            ItemDespawn {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 将消失的掉落物 / Expiring item.
                subject: EntitySubject,
                /// 物品编号 / Item id.
                item_id: i32,
                /// 数量 / Count.
                count: i32,
            });
        number!(/// 掉落物合并 / Ground item merge.
            ITEM_MERGE: u16 = 113);
        record!(/// 两个可堆叠的掉落物合并前，拒绝时两堆不变 / Before combining compatible ground items. Refusal leaves both intact.
            ItemMerge {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 并入另一堆的掉落物 / Source item.
                subject: EntitySubject,
                /// 接收的掉落物 / Destination item.
                target: Handle,
                /// 物品编号 / Item id.
                item_id: i32,
                /// 来源堆数量 / Source count.
                count: i32,
                /// 目标堆数量 / Destination count.
                target_count: i32,
            });
        number!(/// 实体复生 / Entity resurrection.
            ENTITY_RESURRECT: u16 = 114);
        record!(/// 致命伤害后，消耗死亡保护物品前。没有物品时初始为取消 / After lethal damage and before consuming protection. Initially cancelled without protection.
            EntityResurrect {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 受伤实体 / Victim.
                subject: EntitySubject,
                /// 受伤玩家，生物为零 / Victim player, zero for a mob.
                player: Handle,
                /// 物品编号，无物品为零 / Item id, zero if absent.
                item_id: i32,
                /// 主手 0、副手 1、没有物品 RESURRECT_NO_HAND / Main 0, off 1 or RESURRECT_NO_HAND.
                hand: u8,
            });
        number!(/// 没有死亡保护物品 / No death protection item.
            RESURRECT_NO_HAND: u8 = 255);
        number!(/// 玩家经验修补 / Player mending.
            PLAYER_ITEM_MEND: u16 = 115);
        record!(/// 抽到损坏的装备后、修补前，修补量可在零与原量之间修改 / Before repairing the selected equipment. Repair can be reduced to any amount down to zero.
            PlayerItemMend {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 拾取者 / Recipient.
                player: Handle,
                /// 经验球 / Experience orb.
                orb: Handle,
                /// 物品编号 / Item id.
                item: i32,
                /// 本次可用经验 / Remaining experience.
                experience: i32,
                /// 原修补量 / Original repair amount.
                original: i32,
                /// 装备槽，沿用 PlayerItemDamage.hand / Equipment slot as in PlayerItemDamage.hand.
                slot: u8,
            });
        number!(/// 创造物品栏操作 / Creative inventory action.
            INVENTORY_CREATIVE: u16 = 116);
        record!(/// 创造模式设槽或向外丢弃物品前 / Before a creative slot write or drop outside the inventory.
            InventoryCreative {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 物品栏槽 1 至 45，拖出为负 / Inventory slot 1 through 45, negative for a drop.
                slot: i32,
                /// 新物品编号，清空为零 / New item id, zero when clearing.
                item: i32,
                /// 新数量 / New count.
                count: i32,
            });
        number!(/// 玩家挥手 / Player arm swing.
            PLAYER_ANIMATION: u16 = 117);
        record!(/// 入站挥空包，向观察者广播和重置攻击计时前 / An inbound punch before broadcasting the swing and resetting the attack timer.
            PlayerAnimation {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 手持物品编号 / Held item id.
                item: i32,
                /// 挥空包只用主手 0 / Punch uses main hand 0.
                hand: u8,
            });
        number!(/// 附魔台确认附魔 / Enchanting table selection.
            ENCHANT_ITEM: u16 = 118);
        record!(/// 抽出非空附魔列表后、消耗等级和青金石前 / After a nonempty roll and before spending levels or lapis.
            EnchantItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 附魔台 / Enchanting table.
                pos: BlockPos,
                /// 附魔前的物品编号 / Item id before enchanting.
                item: i32,
                /// 选项 0、1 或 2 / Selected option 0, 1 or 2.
                button: i32,
                /// 选项显示的等级门槛 / Level requirement shown for the offer.
                required_level: i32,
                /// 抽中的附魔数量 / Number of rolled enchantments.
                enchantments: i32,
            });
        number!(/// 选择商人报价 / Merchant offer selection.
            TRADE_SELECT: u16 = 119);
        record!(/// 选择有效报价后、自动填入付款前 / Before filling payments for a valid offer.
            TradeSelect {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 商人 / Merchant.
                merchant: Handle,
                /// 交易序号，从零开始 / Zero-based offer index.
                index: i32,
                /// 出售的物品编号 / Result item id.
                item: i32,
                /// 单笔数量 / Items sold per trade.
                count: i32,
            });
        number!(/// 玩家与商人成交 / Player trade.
            PLAYER_TRADE: u16 = 120);
        record!(/// 每笔成交写回前，拒绝一笔将取消整次点击 / A refusal cancels the entire click before any trade is applied.
            PlayerTrade {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 商人 / Merchant.
                merchant: Handle,
                /// 交易序号，从零开始 / Zero-based offer index.
                index: i32,
                /// 出售的物品编号 / Result item id.
                item: i32,
                /// 单笔数量 / Items sold per trade.
                count: i32,
                /// 第一种付款物品 / First payment item.
                cost_a: i32,
                /// 第一种实际价格 / Adjusted first cost.
                count_a: i32,
                /// 第二种付款物品，没有时为零 / Second payment item or zero.
                cost_b: i32,
                /// 第二种付款数量 / Second cost.
                count_b: i32,
                /// 成交前已使用次数 / Uses before this trade.
                uses: i32,
                /// 自己用 open_merchant 开的商人给的值，别人开的是 0，1.4 起 / The value you gave open_merchant, zero for a window another plugin opened, since 1.4.
                user: u64,
            });
        number!(/// 选择切石配方 / Select a stonecutting recipe.
            STONECUTTER_SELECT: u16 = 121);
        record!(/// 可取消，配方键只在回调内有效 / Cancellable with a callback-scoped recipe key.
            StonecutterSelect {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 位置 / Position.
                pos: BlockPos,
                /// 从零开始的选项 / Zero-based option.
                index: i32,
                /// 输入物品 / Input item.
                item: i32,
                /// 配方键 / Recipe key.
                recipe: Str,
            });
        number!(/// 选择织布图案 / Select a loom pattern.
            LOOM_SELECT: u16 = 122);
        record!(/// 可在生成预览前取消 / Cancellable before updating the preview.
            LoomSelect {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 位置 / Position.
                pos: BlockPos,
                /// 从零开始的选项 / Zero-based option.
                index: i32,
                /// 图案注册表编号 / Pattern registry id.
                pattern: i32,
                /// 旗帜 / Banner.
                banner: i32,
                /// 染料 / Dye.
                dye: i32,
            });
        number!(/// 工作站结果预览 / Workstation result preview.
            PREPARE_RESULT: u16 = 123);
        record!(/// 可取消最终预览，保留输入 / Cancelling clears the final preview and preserves inputs.
            PrepareResult {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 菜单编号 / Container id.
                container: i32,
                /// 菜单类型 / Menu type.
                menu_type: i32,
                /// 结果格 / Result slot.
                slot: i32,
                /// 结果物品 / Result item.
                item: i32,
                /// 结果数量 / Result count.
                count: i32,
                /// 铁砧等级费用，其余为零 / Anvil level cost or zero.
                cost: i32,
                /// 制图材料，其余为零 / Cartography ingredient or zero.
                addition: i32,
                /// 制图输入地图编号，其余为负一 / Input map id or minus one.
                map_id: i32,
                /// 合成或锻造配方键，其余为空 / Crafting or smithing recipe key, otherwise empty.
                recipe: Str,
            });
        number!(/// 学习配方 / Learn a recipe.
            RECIPE_DISCOVER: u16 = 124);
        record!(/// 可在学习和高亮前取消 / Cancellable before learning and highlighting.
            RecipeDiscover {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 回调期内有效的配方键 / Callback-scoped recipe key.
                recipe: Str,
            });
        number!(/// 配方书摆料 / Recipe book placement.
            RECIPE_BOOK_CLICK: u16 = 125);
        record!(/// 可在移动物品前取消 / Cancellable before moving items.
            RecipeBookClick {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 菜单编号 / Container id.
                container: i32,
                /// 显示编号 / Display id.
                display: i32,
                /// 回调期内有效的配方键 / Callback-scoped recipe key.
                recipe: Str,
                /// 摆尽可能多份 / Place as many as possible.
                use_max_items: u8,
            });
        number!(/// 附魔选项预览 / Enchantment offers.
            PREPARE_ENCHANT: u16 = 126);
        record!(/// 可在发送三个选项前一并取消 / Cancellable as a group before publishing the three offers.
            PrepareEnchant {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 位置 / Position.
                pos: BlockPos,
                /// 输入物品 / Input item.
                item: i32,
                /// 选项 0 等级要求 / Offer 0 cost.
                cost_0: i32,
                /// 选项 1 等级要求 / Offer 1 cost.
                cost_1: i32,
                /// 选项 2 等级要求 / Offer 2 cost.
                cost_2: i32,
                /// 选项 0 提示附魔 / Offer 0 enchantment hint.
                clue_0: i32,
                /// 选项 1 提示附魔 / Offer 1 enchantment hint.
                clue_1: i32,
                /// 选项 2 提示附魔 / Offer 2 enchantment hint.
                clue_2: i32,
                /// 选项 0 提示等级 / Offer 0 level hint.
                level_0: i32,
                /// 选项 1 提示等级 / Offer 1 level hint.
                level_1: i32,
                /// 选项 2 提示等级 / Offer 2 level hint.
                level_2: i32,
            });
        number!(/// 取讲台书 / Take a lectern book.
            LECTERN_TAKE: u16 = 127);
        record!(/// 可在移除书本前取消 / Cancellable before removing the book.
            LecternTake {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 位置 / Position.
                pos: BlockPos,
                /// 书物品编号 / Book item id.
                item: i32,
                /// 当前页，从零开始，空书可能为负一 / Zero-based page, possibly minus one for an empty book.
                page: i32,
            });
        number!(/// 编辑书页或签名 / Edit or sign a book.
            BOOK_EDIT: u16 = 128);
        record!(/// 写入前可取消，书名和书页仅在回调内可读 / Cancellable before writing with callback-scoped title and pages.
            BookEdit {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 快捷栏 0–8 或副手 40 / Hotbar 0–8 or offhand 40.
                slot: i32,
                /// 是否签名 / Signing flag.
                signing: u8,
                /// 书名，不签名为空 / Title, empty when unsigned.
                title: Str,
                /// 书页视图数组 / Array of page views.
                pages: *const Str,
                /// 书页数，最多 100 / Page count, at most 100.
                count: usize,
            });
        number!(/// 有效移动或转向，可取消 / Cancellable validated movement or rotation.
            PLAYER_MOVE: u16 = 129);
        record!(/// 有效移动或转向，可取消 / Cancellable validated movement or rotation.
            PlayerMove {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 原位置 / Previous position.
                from: Location,
                /// 目标位置 / Target position.
                to: Location,
                /// 原偏航角 / Previous yaw.
                from_yaw: f32,
                /// 原俯仰角 / Previous pitch.
                from_pitch: f32,
                /// 目标偏航角 / Target yaw.
                yaw: f32,
                /// 目标俯仰角 / Target pitch.
                pitch: f32,
                /// 客户端报告落地 / Reported ground flag.
                on_ground: u8,
            });
        number!(/// 查询容器后、尝试搬运前可取消 / Cancellable after a container lookup before transfer.
            INVENTORY_SEARCH: u16 = 130);
        record!(/// 查询容器后、尝试搬运前可取消 / Cancellable after a container lookup before transfer.
            InventorySearch {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 发起格 / Initiator cell.
                origin: BlockPos,
                /// 查找格 / Searched cell.
                target: BlockPos,
                /// 漏斗矿车或零 / Hopper minecart or zero.
                cart: Handle,
                /// 命中的容器实体或零 / Selected entity container or zero.
                container: Handle,
                /// 命中方块或实体容器 / A block or entity container was found.
                found: u8,
                /// 吸取为一，送出为零 / One for pull, zero for push.
                pull: u8,
                /// 投掷器为一 / One for a dropper.
                dropper: u8,
            });
        number!(/// 游戏中客户端设置变化，只读 / Changed client settings in play, read only.
            CLIENT_OPTIONS: u16 = 131);
        record!(/// 游戏中客户端设置变化，只读 / Changed client settings in play, read only.
            ClientOptions {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 语言 / Language.
                language: Str,
                /// 请求的视距 / Requested view distance.
                view_distance: i32,
                /// 聊天可见性 / Chat visibility.
                chat_visibility: u8,
                /// 聊天颜色 / Chat colors.
                chat_colors: u8,
                /// 皮肤部件掩码 / Skin part mask.
                model_customisation: u8,
                /// 主手，右为一 / Main hand, one for right.
                main_hand: u8,
                /// 过滤文本 / Filter text.
                text_filtering: u8,
                /// 允许列出 / Allow listing.
                allows_listing: u8,
                /// 粒子设置 / Particle status.
                particle_status: u8,
            });
        number!(/// 游戏中语言变化，只读 / Language changed in play, read only.
            LOCALE_CHANGE: u16 = 132);
        record!(/// 游戏中语言变化，只读 / Language changed in play, read only.
            LocaleChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 原语言 / Previous language.
                previous: Str,
                /// 新语言 / New language.
                language: Str,
            });
        number!(/// 游戏中资源包回应，只读 / Resource pack reply in play, read only.
            RESOURCE_PACK_STATUS: u16 = 133);
        record!(/// 游戏中资源包回应，只读 / Resource pack reply in play, read only.
            ResourcePackStatus {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 资源包标识 / Pack identifier.
                pack: Uuid,
                /// 协议回应序号 0–7 / Protocol response ordinal 0–7.
                action: u8,
            });
        number!(/// 客户端输入变化，只读 / Changed client input, read only.
            PLAYER_INPUT: u16 = 134);
        record!(/// 客户端输入变化，只读 / Changed client input, read only.
            PlayerInput {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次输入位 / Previous input bits.
                previous: u8,
                /// 新输入位 / New input bits.
                flags: u8,
            });
        number!(/// 地面起跳前可取消 / Cancellable before a ground jump.
            PLAYER_JUMP: u16 = 135);
        record!(/// 地面起跳前可取消 / Cancellable before a ground jump.
            PlayerJump {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 起跳前位置 / Position before the jump.
                from: Location,
                /// 客户端请求位置 / Requested position.
                to: Location,
            });
        number!(/// 已提交踢出，退出前只读 / Committed kick before quit, read only.
            PLAYER_KICK: u16 = 136);
        record!(/// 已提交踢出，退出前只读 / Committed kick before quit, read only.
            PlayerKick {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 断开包的网络文本组件 / Network text component from the disconnect packet.
                reason: Bytes,
            });
        number!(/// 授予新判据前可取消 / Cancellable before granting a new criterion.
            ADVANCEMENT_CRITERION: u16 = 137);
        record!(/// 授予新判据前可取消 / Cancellable before granting a new criterion.
            AdvancementCriterion {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 进度键 / Advancement key.
                advancement: Str,
                /// 判据名 / Criterion name.
                criterion: Str,
            });
        number!(/// 完成进度后发奖励前只读 / Read only after completion before rewards.
            ADVANCEMENT_DONE: u16 = 138);
        record!(/// 完成进度后发奖励前只读 / Read only after completion before rewards.
            AdvancementDone {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 进度键 / Advancement key.
                advancement: Str,
            });
        number!(/// 登记告示牌编辑者之前 / Before authorizing a sign editor.
            PLAYER_OPEN_SIGN: u16 = 139);
        record!(/// 登记告示牌编辑者之前 / Before authorizing a sign editor.
            PlayerOpenSign {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 告示牌坐标 / Sign position.
                pos: BlockPos,
                /// 背面为零，正面为一 / Back is zero and front is one.
                side: u8,
            });
        number!(/// 写入冷却前可取消 / Cancellable before setting a cooldown.
            PLAYER_ITEM_COOLDOWN: u16 = 140);
        record!(/// 写入冷却前可取消 / Cancellable before setting a cooldown.
            PlayerItemCooldown {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 物品编号 / Item id.
                item: i32,
                /// 拟写入的刻数 / Proposed ticks.
                ticks: i32,
                /// 生效的冷却组键 / Effective cooldown group key.
                group: Str,
            });
        number!(/// 玩家系绳或转移牵引者前 / Before attaching or transferring a lead.
            PLAYER_LEASH_ENTITY: u16 = 141);
        record!(/// 玩家系绳或转移牵引者前 / Before attaching or transferring a lead.
            PlayerLeashEntity {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 被牵引实体 / Leashed entity.
                entity: Handle,
                /// 新牵引者 / New holder.
                holder: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
            });
        number!(/// 玩家解开或剪断绳子前 / Before a player unties or cuts a lead.
            PLAYER_UNLEASH_ENTITY: u16 = 142);
        record!(/// 玩家解开或剪断绳子前 / Before a player unties or cuts a lead.
            PlayerUnleashEntity {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 被牵引实体 / Leashed entity.
                entity: Handle,
                /// 原牵引者 / Previous holder.
                holder: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
            });
        number!(/// 实体刻中牵引关系即将失效，只读 / Read only before a leash breaks during a tick.
            ENTITY_UNLEASH: u16 = 143);
        record!(/// 实体刻中牵引关系即将失效，只读 / Read only before a leash breaks during a tick.
            EntityUnleash {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 被牵引实体 / Leashed entity.
                subject: EntitySubject,
                /// 旧牵引者，未解析时为零 / Former holder or zero if unresolved.
                holder: Handle,
                /// 断绳原因 / Break reason.
                reason: u8,
            });
        number!(/// 超出拉伸极限 / Beyond snap distance.
            UNLEASH_DISTANCE: u8 = 0);
        number!(/// 一端不可交互 / Either end is unavailable.
            UNLEASH_INVALID: u8 = 1);
        number!(/// 未能恢复牵引者 / Holder restoration timed out.
            UNLEASH_TIMEOUT: u8 = 2);
        number!(/// 玩家或生物状态效果变化前 / Before a player or mob effect changes.
            ENTITY_POTION_EFFECT: u16 = 144);
        record!(/// 玩家或生物状态效果变化前 / Before a player or mob effect changes.
            EntityPotionEffect {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 受影响的实体 / Affected entity.
                subject: EntitySubject,
                /// 旧效果，缺失时编号为 -1 / Old effect or id -1.
                previous: MobEffect,
                /// 传入效果，移除时编号为 -1 / Incoming effect or id -1 on removal.
                proposed: MobEffect,
                /// 变化类型 / Transition kind.
                action: u8,
            });
        number!(/// 首次施加 / First application.
            POTION_ADD: u8 = 0);
        number!(/// 尝试合并 / Attempted merge.
            POTION_UPDATE: u8 = 1);
        number!(/// 单项移除 / Explicit removal.
            POTION_REMOVE: u8 = 2);
        number!(/// 批量清除 / Bulk removal.
            POTION_CLEAR: u8 = 3);
        number!(/// 自然失效 / Expiration.
            POTION_EXPIRE: u8 = 4);
        number!(/// 恢复隐藏层 / Restore a hidden effect.
            POTION_RESTORE: u8 = 5);
        number!(/// 击退前，可取消 / Before knockback, cancellable.
            ENTITY_KNOCKBACK: u16 = 145);
        record!(/// 击退前，可取消 / Before knockback, cancellable.
            EntityKnockback {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 抗性结算后的力度 / Strength after resistance.
                strength: f64,
                /// 新速度 x 分量 / Proposed velocity on x.
                x: f64,
                /// 新速度 y 分量 / Proposed velocity on y.
                y: f64,
                /// 新速度 z 分量 / Proposed velocity on z.
                z: f64,
            });
        number!(/// 实体掉落一堆物品前，可取消 / Before an entity drops a stack, cancellable.
            ENTITY_DROP_ITEM: u16 = 146);
        record!(/// 实体掉落一堆物品前，可取消 / Before an entity drops a stack, cancellable.
            EntityDropItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 物品编号 / Item id.
                item_id: i32,
                /// 数量 / Count.
                count: i32,
            });
        number!(/// 切换滑翔前，可取消 / Before gliding changes, cancellable.
            ENTITY_TOGGLE_GLIDE: u16 = 147);
        record!(/// 切换滑翔前，可取消 / Before gliding changes, cancellable.
            EntityToggleGlide {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 新状态，1 开启，0 关闭 / Proposed state, 1 on or 0 off.
                enabled: u8,
            });
        number!(/// 切换游泳前，可取消 / Before swimming changes, cancellable.
            ENTITY_TOGGLE_SWIM: u16 = 148);
        record!(/// 切换游泳前，可取消 / Before swimming changes, cancellable.
            EntityToggleSwim {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 新状态，1 开启，0 关闭 / Proposed state, 1 on or 0 off.
                enabled: u8,
            });
        number!(/// 触发压力板或绊线前，可取消 / Before triggering a plate or wire, cancellable.
            ENTITY_INTERACT: u16 = 149);
        record!(/// 触发压力板或绊线前，可取消 / Before triggering a plate or wire, cancellable.
            EntityInteract {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 触发实体或玩家 / Triggering entity or player.
                entity: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 位置 / Position.
                pos: BlockPos,
                /// 方块状态 / Block state.
                state: Handle,
            });
        number!(/// 更改展示框内容前，可取消 / Before editing a frame, cancellable.
            PLAYER_ITEM_FRAME_CHANGE: u16 = 150);
        record!(/// 更改展示框内容前，可取消 / Before editing a frame, cancellable.
            PlayerItemFrameChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 展示框 / Frame.
                frame: Handle,
                /// 放入或框内的物品 / Inserted or displayed item.
                item_id: i32,
                /// 动作 / Frame action.
                action: u8,
            });
        number!(/// 放入 / Insert.
            FRAME_INSERT: u8 = 0);
        number!(/// 旋转 / Rotate.
            FRAME_ROTATE: u8 = 1);
        number!(/// 取下 / Pop.
            FRAME_REMOVE: u8 = 2);
        number!(/// 使用命名牌前，可取消 / Before applying a name tag, cancellable.
            PLAYER_NAME_ENTITY: u16 = 151);
        record!(/// 使用命名牌前，可取消 / Before applying a name tag, cancellable.
            PlayerNameEntity {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 目标 / Target.
                entity: Handle,
                /// 新名字的 SNBT 文本组件 / Proposed text component as SNBT.
                name: Str,
            });
        number!(/// 激流释放前，可取消 / Before riptide, cancellable.
            PLAYER_RIPTIDE: u16 = 152);
        record!(/// 激流释放前，可取消 / Before riptide, cancellable.
            PlayerRiptide {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 主手 0，副手 1 / Main hand 0, off hand 1.
                hand: u8,
                /// 激流力度 / Spin strength.
                strength: f32,
            });
        number!(/// 烟花助推前，可取消 / Before boosting, cancellable.
            PLAYER_ELYTRA_BOOST: u16 = 153);
        record!(/// 烟花助推前，可取消 / Before boosting, cancellable.
            PlayerElytraBoost {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 主手 0，副手 1 / Main hand 0, off hand 1.
                hand: u8,
                /// 手中烟花数 / Held rocket count.
                count: i32,
            });
        number!(/// 护甲同步时，只读 / Armor change at sync, read only.
            PLAYER_ARMOR_CHANGE: u16 = 154);
        record!(/// 护甲同步时，只读 / Armor change at sync, read only.
            PlayerArmorChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 装备槽 2–5 / Equipment slot 2–5.
                slot: u8,
                /// 旧物品，空为 -1 / Old item or -1.
                previous: i32,
                /// 新物品，空为 -1 / New item or -1.
                current: i32,
            });
        number!(/// 设置个人重生点前，可取消 / Before setting a personal spawn, cancellable.
            PLAYER_SET_SPAWN: u16 = 155);
        record!(/// 设置个人重生点前，可取消 / Before setting a personal spawn, cancellable.
            PlayerSetSpawn {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 目标维度 / Target dimension.
                dimension: Handle,
                /// 目标格 / Destination.
                pos: BlockPos,
                /// 水平朝向 / Yaw.
                yaw: f32,
                /// 俯仰 / Pitch.
                pitch: f32,
                /// 原因 / Reason.
                cause: u8,
                /// 是否强制 / Forced spawn flag.
                forced: u8,
            });
        number!(/// 床 / Bed.
            SET_SPAWN_BED: u8 = 0);
        number!(/// 重生锚 / Respawn anchor.
            SET_SPAWN_ANCHOR: u8 = 1);
        number!(/// 命令 / Command.
            SET_SPAWN_COMMAND: u8 = 2);
        number!(/// 停止使用物品，只读 / Stopped using an item, read only.
            PLAYER_STOP_USING_ITEM: u16 = 156);
        record!(/// 停止使用物品，只读 / Stopped using an item, read only.
            PlayerStopUsingItem {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 主手 0，副手 1 / Main hand 0, off hand 1.
                hand: u8,
                /// 开始使用时的物品 / Original item.
                item_id: i32,
                /// 已使用刻数 / Elapsed ticks.
                ticks: i32,
            });
        number!(/// 喷溅前，可取消 / Before splashing, cancellable.
            POTION_SPLASH: u16 = 157);
        record!(/// 喷溅前，可取消 / Before splashing, cancellable.
            PotionSplash {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 投掷者，未知为零 / Thrower or zero.
                owner: Handle,
                /// 基础药水，无为 -1 / Base potion or -1.
                potion: i32,
            });
        number!(/// 滞留药水破碎前，可取消 / Before a lingering splash, cancellable.
            LINGERING_POTION_SPLASH: u16 = 158);
        record!(/// 滞留药水破碎前，可取消 / Before a lingering splash, cancellable.
            LingeringPotionSplash {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 投掷者，未知为零 / Thrower or zero.
                owner: Handle,
                /// 基础药水，无为 -1 / Base potion or -1.
                potion: i32,
            });
        number!(/// 云施加效果前逐个询问，可取消 / Before cloud application per target, cancellable.
            AREA_EFFECT_CLOUD_APPLY: u16 = 159);
        record!(/// 云施加效果前逐个询问，可取消 / Before cloud application per target, cancellable.
            AreaEffectCloudApply {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 目标 / Target.
                target: Handle,
                /// 当前半径 / Current radius.
                radius: f32,
            });
        number!(/// 经验瓶撒经验前，可取消 / Before experience is awarded, cancellable.
            EXP_BOTTLE: u16 = 160);
        record!(/// 经验瓶撒经验前，可取消 / Before experience is awarded, cancellable.
            ExpBottle {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 抽出的经验 / Rolled experience.
                experience: i32,
            });
        number!(/// 烟花爆炸前，可取消 / Before firework explosion, cancellable.
            FIREWORK_EXPLODE: u16 = 161);
        record!(/// 烟花爆炸前，可取消 / Before firework explosion, cancellable.
            FireworkExplode {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 发射者，未知为零 / Owner or zero.
                owner: Handle,
            });
        number!(/// 玩家放下实体前，可取消 / Before entity placement, cancellable.
            ENTITY_PLACE: u16 = 162);
        record!(/// 玩家放下实体前，可取消 / Before entity placement, cancellable.
            EntityPlace {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 拟生成位置 / Spawn location.
                location: Location,
                /// 实体类型 / Entity type.
                entity_type: i32,
            });
        number!(/// 给羊染色前，可取消 / Before dyeing wool, cancellable.
            SHEEP_DYE_WOOL: u16 = 163);
        record!(/// 给羊染色前，可取消 / Before dyeing wool, cancellable.
            SheepDyeWool {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 玩家，施法时为零 / Player or zero for a spell.
                player: Handle,
                /// 原颜色 / Old dye.
                previous: i32,
                /// 新颜色 / Proposed dye.
                proposed: i32,
            });
        number!(/// 长毛前，可取消 / Before wool regrowth, cancellable.
            SHEEP_REGROW_WOOL: u16 = 164);
        record!(/// 长毛前，可取消 / Before wool regrowth, cancellable.
            SheepRegrowWool {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
            });
        number!(/// 分裂前，可取消 / Before splitting, cancellable.
            SLIME_SPLIT: u16 = 165);
        record!(/// 分裂前，可取消 / Before splitting, cancellable.
            SlimeSplit {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 原尺寸 / Parent size.
                size: i32,
                /// 子代数量 / Child count.
                count: i32,
            });
        number!(/// 雷击充能前，可取消 / Before lightning charges a creeper, cancellable.
            CREEPER_POWER: u16 = 166);
        record!(/// 雷击充能前，可取消 / Before lightning charges a creeper, cancellable.
            CreeperPower {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 雷电 / Lightning bolt.
                bolt: Handle,
            });
        number!(/// 雷击转化猪前，可取消 / Before lightning converts a pig, cancellable.
            PIG_ZAP: u16 = 167);
        record!(/// 雷击转化猪前，可取消 / Before lightning converts a pig, cancellable.
            PigZap {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 雷电 / Lightning bolt.
                bolt: Handle,
            });
        number!(/// 炽足兽冷热变化前，可取消 / Before strider temperature changes, cancellable.
            STRIDER_TEMPERATURE_CHANGE: u16 = 168);
        record!(/// 炽足兽冷热变化前，可取消 / Before strider temperature changes, cancellable.
            StriderTemperatureChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 变冷为 1 / One when turning cold.
                cold: u8,
            });
        number!(/// 蝙蝠切换休息前，可取消 / Before a bat toggles rest, cancellable.
            BAT_TOGGLE_SLEEP: u16 = 169);
        record!(/// 蝙蝠切换休息前，可取消 / Before a bat toggles rest, cancellable.
            BatToggleSleep {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 开始休息为 1 / One when starting rest.
                resting: u8,
            });
        number!(/// 猪灵抛出交易物前，可取消 / Before barter rewards, cancellable.
            PIGLIN_BARTER: u16 = 170);
        record!(/// 猪灵抛出交易物前，可取消 / Before barter rewards, cancellable.
            PiglinBarter {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 回报堆数 / Reward stack count.
                stacks: i32,
            });
        number!(/// 村民转职前，可取消 / Before changing profession, cancellable.
            VILLAGER_CAREER_CHANGE: u16 = 171);
        record!(/// 村民转职前，可取消 / Before changing profession, cancellable.
            VillagerCareerChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 旧职业 / Old profession.
                previous: i32,
                /// 新职业 / Proposed profession.
                proposed: i32,
            });
        number!(/// 商人获得交易前，可取消 / Before acquiring an offer, cancellable.
            VILLAGER_ACQUIRE_TRADE: u16 = 172);
        record!(/// 商人获得交易前，可取消 / Before acquiring an offer, cancellable.
            VillagerAcquireTrade {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 首项支付物品 / First payment item.
                cost: i32,
                /// 结果物品 / Result item.
                result: i32,
                /// 结果数量 / Result count.
                count: i32,
                /// 现有使用次数 / Current uses.
                uses: i32,
                /// 最大使用次数 / Maximum uses.
                max_uses: i32,
            });
        number!(/// 补货前，可取消 / Before replenishing an offer, cancellable.
            VILLAGER_REPLENISH_TRADE: u16 = 173);
        record!(/// 补货前，可取消 / Before replenishing an offer, cancellable.
            VillagerReplenishTrade {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 首项支付物品 / First payment item.
                cost: i32,
                /// 结果物品 / Result item.
                result: i32,
                /// 结果数量 / Result count.
                count: i32,
                /// 现有使用次数 / Current uses.
                uses: i32,
                /// 最大使用次数 / Maximum uses.
                max_uses: i32,
            });
        number!(/// 骑马起跳前，可取消 / Before a mounted jump, cancellable.
            HORSE_JUMP: u16 = 174);
        record!(/// 骑马起跳前，可取消 / Before a mounted jump, cancellable.
            HorseJump {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 骑手 / Rider.
                rider: Handle,
                /// 跳跃蓄力 / Jump charge.
                scale: i32,
            });
        number!(/// 动物进入求爱前，可取消 / Before entering love mode, cancellable.
            ENTITY_ENTER_LOVE_MODE: u16 = 175);
        record!(/// 动物进入求爱前，可取消 / Before entering love mode, cancellable.
            EntityEnterLoveMode {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 喂食者 / Feeder.
                player: Handle,
                /// 持续刻数 / Duration.
                ticks: i32,
            });
        number!(/// 释放法术前，可取消 / Before casting, cancellable.
            ENTITY_SPELL_CAST: u16 = 176);
        record!(/// 释放法术前，可取消 / Before casting, cancellable.
            EntitySpellCast {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 实体 / Entity.
                subject: EntitySubject,
                /// 法术编号 / Spell id.
                spell: i32,
            });
        number!(/// 惯用手变更，只读 / Preferred hand changed, read only.
            PLAYER_CHANGED_MAIN_HAND: u16 = 177);
        record!(/// 惯用手变更，只读 / Preferred hand changed, read only.
            PlayerChangedMainHand {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 原惯用手，左 0 右 1 / Previous arm, left 0 or right 1.
                previous: u8,
                /// 新惯用手 / New arm.
                current: u8,
            });
        number!(/// 取用弹药前，可取消 / Before drawing ammunition, cancellable.
            PLAYER_READY_ARROW: u16 = 178);
        record!(/// 取用弹药前，可取消 / Before drawing ammunition, cancellable.
            PlayerReadyArrow {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 主手 0，副手 1 / Main hand 0, off hand 1.
                hand: u8,
                /// 武器物品编号 / Weapon item ID.
                weapon: i32,
                /// 弹药物品编号 / Ammunition item ID.
                ammo: i32,
                /// 取用前的数量 / Stack size before drawing.
                count: i32,
            });
        number!(/// 施加速度前，可取消 / Before applying velocity, cancellable.
            PLAYER_VELOCITY: u16 = 179);
        record!(/// 施加速度前，可取消 / Before applying velocity, cancellable.
            PlayerVelocity {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 新速度 x / Proposed velocity x.
                x: f64,
                /// 新速度 y / Proposed velocity y.
                y: f64,
                /// 新速度 z / Proposed velocity z.
                z: f64,
            });
        number!(/// 放入或取出盆栽前，可取消 / Before planting or emptying a flower pot, cancellable.
            PLAYER_FLOWER_POT_MANIPULATE: u16 = 180);
        record!(/// 放入或取出盆栽前，可取消 / Before planting or emptying a flower pot, cancellable.
            PlayerFlowerPotManipulate {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 花盆位置 / Pot position.
                pos: BlockPos,
                /// 原状态 / Previous block state.
                previous: Handle,
                /// 拟生效状态 / Proposed block state.
                current: Handle,
                /// 种入 1，取出 0 / Plant 1, take 0.
                planting: u8,
            });
        number!(/// 玩家生命值变化，只读 / Health changed on a player.
            PLAYER_HEALTH_CHANGE: u16 = 181);
        record!(/// 玩家生命值变化，只读 / Health changed on a player, read only.
            PlayerHealthChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: f32,
                /// 当前值 / Current value.
                current: f32,
            });
        number!(/// 玩家吸收生命值变化，只读 / Absorption changed on a player.
            PLAYER_ABSORPTION_CHANGE: u16 = 182);
        record!(/// 玩家吸收生命值变化，只读 / Absorption changed on a player, read only.
            PlayerAbsorptionChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: f32,
                /// 当前值 / Current value.
                current: f32,
            });
        number!(/// 玩家氧气值变化，只读 / Air supply changed on a player.
            PLAYER_AIR_CHANGE: u16 = 183);
        record!(/// 玩家氧气值变化，只读 / Air supply changed on a player, read only.
            PlayerAirChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 玩家冻结刻数变化，只读 / Frozen ticks changed on a player.
            PLAYER_FREEZE_CHANGE: u16 = 184);
        record!(/// 玩家冻结刻数变化，只读 / Frozen ticks changed on a player, read only.
            PlayerFreezeChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 玩家着火状态变化，只读 / Burning state changed on a player.
            PLAYER_BURNING_CHANGE: u16 = 185);
        record!(/// 玩家着火状态变化，只读 / Burning state changed on a player, read only.
            PlayerBurningChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 玩家经验等级变化，只读 / Experience level changed on a player.
            PLAYER_LEVEL_CHANGE: u16 = 186);
        record!(/// 玩家经验等级变化，只读 / Experience level changed on a player, read only.
            PlayerLevelChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 玩家饱和度变化，只读 / Saturation changed on a player.
            PLAYER_SATURATION_CHANGE: u16 = 187);
        record!(/// 玩家饱和度变化，只读 / Saturation changed on a player, read only.
            PlayerSaturationChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: f32,
                /// 当前值 / Current value.
                current: f32,
            });
        number!(/// 玩家消耗度变化，只读 / Exhaustion changed on a player.
            PLAYER_EXHAUSTION_CHANGE: u16 = 188);
        record!(/// 玩家消耗度变化，只读 / Exhaustion changed on a player, read only.
            PlayerExhaustionChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: f32,
                /// 当前值 / Current value.
                current: f32,
            });
        number!(/// 玩家着地状态变化，只读 / Grounded state changed on a player.
            PLAYER_GROUND_CHANGE: u16 = 189);
        record!(/// 玩家着地状态变化，只读 / Grounded state changed on a player, read only.
            PlayerGroundChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 玩家持物变化，只读 / Held stack changed.
            PLAYER_HAND_CHANGE: u16 = 190);
        record!(/// 玩家持物变化，只读 / Held stack changed, read only.
            PlayerHandChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 槽号 / Equipment slot ID.
                slot: i32,
                /// 原物品 / Previous item.
                previous: Item,
                /// 当前物品 / Current item.
                current: Item,
            });
        number!(/// 玩家属性变化，只读 / Player attribute changed.
            PLAYER_ATTRIBUTE_CHANGE: u16 = 191);
        record!(/// 玩家属性变化，只读 / Player attribute changed, read only.
            PlayerAttributeChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 属性注册编号 / Attribute registry ID.
                attribute: i32,
                /// 原基础值 / Previous base.
                old_base: f64,
                /// 当前基础值 / Current base.
                base: f64,
                /// 上次生效值 / Previous effective value.
                previous: f64,
                /// 当前生效值 / Current effective value.
                current: f64,
            });
        number!(/// 生物生命值变化，只读 / Health changed on a mob.
            ENTITY_HEALTH_CHANGE: u16 = 192);
        record!(/// 生物生命值变化，只读 / Health changed on a mob, read only.
            EntityHealthChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: f32,
                /// 当前值 / Current value.
                current: f32,
            });
        number!(/// 生物氧气值变化，只读 / Air supply changed on a mob.
            ENTITY_AIR_CHANGE: u16 = 193);
        record!(/// 生物氧气值变化，只读 / Air supply changed on a mob, read only.
            EntityAirChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 生物冻结刻数变化，只读 / Frozen ticks changed on a mob.
            ENTITY_FREEZE_CHANGE: u16 = 194);
        record!(/// 生物冻结刻数变化，只读 / Frozen ticks changed on a mob, read only.
            EntityFreezeChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 生物着火状态变化，只读 / Burning state changed on a mob.
            ENTITY_BURNING_CHANGE: u16 = 195);
        record!(/// 生物着火状态变化，只读 / Burning state changed on a mob, read only.
            EntityBurningChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 生物着地状态变化，只读 / Grounded state changed on a mob.
            ENTITY_GROUND_CHANGE: u16 = 196);
        record!(/// 生物着地状态变化，只读 / Grounded state changed on a mob, read only.
            EntityGroundChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 生物攻击姿态变化，只读 / Aggressive stance changed on a mob.
            ENTITY_AGGRESSION_CHANGE: u16 = 197);
        record!(/// 生物攻击姿态变化，只读 / Aggressive stance changed on a mob, read only.
            EntityAggressionChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 生物幼年状态变化，只读 / Baby state changed on a mob.
            ENTITY_BABY_CHANGE: u16 = 198);
        record!(/// 生物幼年状态变化，只读 / Baby state changed on a mob, read only.
            EntityBabyChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 生物入水状态变化，只读 / Water contact changed on a mob.
            ENTITY_WATER_CHANGE: u16 = 199);
        record!(/// 生物入水状态变化，只读 / Water contact changed on a mob, read only.
            EntityWaterChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: u8,
                /// 当前值 / Current value.
                current: u8,
            });
        number!(/// 生物身上箭矢数量变化，只读 / Embedded arrows changed on a mob.
            ENTITY_ARROW_COUNT_CHANGE: u16 = 200);
        record!(/// 生物身上箭矢数量变化，只读 / Embedded arrows changed on a mob, read only.
            EntityArrowCountChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 生物身上蜂针数量变化，只读 / Embedded stingers changed on a mob.
            ENTITY_STINGER_COUNT_CHANGE: u16 = 201);
        record!(/// 生物身上蜂针数量变化，只读 / Embedded stingers changed on a mob, read only.
            EntityStingerCountChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: i32,
                /// 当前值 / Current value.
                current: i32,
            });
        number!(/// 生物行为标志变化，只读 / Mob flags changed on a mob.
            ENTITY_FLAGS_CHANGE: u16 = 202);
        record!(/// 生物行为标志变化，只读 / Mob flags changed on a mob, read only.
            EntityFlagsChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 上次值 / Previous value.
                previous: u32,
                /// 当前值 / Current value.
                current: u32,
            });
        number!(/// 生物装备变化，只读 / Mob equipment changed.
            ENTITY_EQUIPMENT_CHANGE: u16 = 203);
        record!(/// 生物装备变化，只读 / Mob equipment changed, read only.
            EntityEquipmentChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 槽号 / Equipment slot ID.
                slot: i32,
                /// 原物品 / Previous item.
                previous: Item,
                /// 当前物品 / Current item.
                current: Item,
            });
        number!(/// 生物属性变化，只读 / Mob attribute changed.
            ENTITY_ATTRIBUTE_CHANGE: u16 = 204);
        record!(/// 生物属性变化，只读 / Mob attribute changed, read only.
            EntityAttributeChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 变化主体 / Changed mob.
                subject: EntitySubject,
                /// 属性注册编号 / Attribute registry ID.
                attribute: i32,
                /// 原基础值 / Previous base.
                old_base: f64,
                /// 当前基础值 / Current base.
                base: f64,
                /// 上次生效值 / Previous effective value.
                previous: f64,
                /// 当前生效值 / Current effective value.
                current: f64,
            });
        number!(/// 其他 / Other.
            TELEPORT_BY_OTHER: u32 = 0);
        number!(/// 插件 / Plugin.
            TELEPORT_BY_PLUGIN: u32 = 1);
        number!(/// 命令 / Command.
            TELEPORT_BY_COMMAND: u32 = 2);
        number!(/// 末影珍珠 / Ender pearl.
            TELEPORT_BY_ENDER_PEARL: u32 = 3);
        number!(/// 紫颂果 / Chorus fruit.
            TELEPORT_BY_CHORUS_FRUIT: u32 = 4);
        number!(/// 传送门 / Portal.
            TELEPORT_BY_PORTAL: u32 = 5);
        number!(/// 旁观者菜单 / Spectator menu.
            TELEPORT_BY_SPECTATOR: u32 = 6);
        number!(/// 床和重生锚 / Bed or respawn anchor.
            TELEPORT_BY_RESPAWN_POINT: u32 = 7);
        number!(/// 死亡掉落物生成前 / Drops before they spawn.
            ENTITY_DROPS: u16 = 205);
        record!(/// 玩家和生物的掉落算好、生成之前。物品和经验可改，不能取消 / Drops of a player or mob, computed but not spawned. Items and experience are editable; no veto.
            EntityDrops {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 主体 / Subject.
                subject: EntitySubject,
                /// 造成者或零 / Causing entity or zero.
                attacker: Handle,
                /// 造成者的 UUID，未知为零 / Causing UUID or zero.
                attacker_uuid: Uuid,
            });
        number!(/// 扣完血之后，只读 / After damage was applied.
            ENTITY_DAMAGED: u16 = 206);
        record!(/// 玩家和生物扣完血之后，只读 / After a player or mob lost health, read only.
            EntityDamaged {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 受伤的 / Who was hurt.
                target: DataTarget,
                /// 造成者或零 / Causing entity or zero.
                attacker: Handle,
                /// 造成者的 UUID，未知为零 / Causing UUID or zero.
                attacker_uuid: Uuid,
                /// 伤害类型 / Damage type.
                damage_type: i32,
                /// 扣掉的血 / Health lost.
                dealt: f32,
                /// 吸收掉的 / Damage absorbed.
                absorbed: f32,
                /// 1 是这一下打死了 / 1 when this hit killed.
                killed: u32,
            });
        number!(/// 带本插件数据的实体随区块载入，只读 / An entity with your data loaded.
            ENTITY_LOADED: u16 = 207);
        record!(/// 随区块载入、带着本插件持久键的实体，只读 / An entity carrying your persistent keys arrived with its chunk, read only.
            EntityLoaded {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 主体 / Subject.
                subject: EntitySubject,
            });
        number!(/// 对话框或聊天的自定义点击，只读 / A custom click from a dialog or chat.
            CUSTOM_CLICK: u16 = 208);
        record!(/// 只发给命名空间等于插件 ID 的插件，只读 / Sent only to the plugin whose ID is the namespace, read only.
            CustomClick {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 点击 ID / Click ID.
                id: Str,
                /// 附带的 NBT，可以为空 / Attached NBT, may be empty.
                payload: Bytes,
            });
        number!(/// 窗口里 / In the window.
            CLICK_WINDOW: u32 = 0);
        number!(/// 自己背包 / In the own inventory.
            CLICK_INVENTORY: u32 = 1);
        number!(/// 窗外 / Outside.
            CLICK_OUTSIDE: u32 = 2);
        number!(/// 点插件窗口 / A click in your window.
            WINDOW_CLICK: u16 = 209);
        record!(/// 应用之前，可取消 / Before it applies, cancellable.
            WindowClick {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 窗口编号 / Window.
                window: i32,
                /// 格号，窗外是 -1 / Slot, or -1 outside.
                slot: i32,
                /// 点击类型 / Click type.
                input: i32,
                /// 按钮 / Button.
                button: i32,
                /// CLICK_* / CLICK_*.
                region: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 打开时给的值 / Cookie from opening.
                user: u64,
            });
        number!(/// 玩家自己关的 / Closed by the player.
            CLOSED_BY_PLAYER: u32 = 1);
        number!(/// 插件关的 / Closed by a plugin.
            CLOSED_BY_PLUGIN: u32 = 2);
        number!(/// 被另一个窗口顶掉 / Replaced by another window.
            CLOSED_REPLACED: u32 = 3);
        number!(/// 人走了、死了或换了维度 / Player left, died or changed dimension.
            CLOSED_GONE: u32 = 4);
        number!(/// 其他 / Other.
            CLOSED_OTHER: u32 = 0);
        number!(/// 插件窗口关掉了，只读 / Your window closed.
            WINDOW_CLOSE: u16 = 210);
        record!(/// 只读，回调里还能 window_item / Read only; window_item still works inside.
            WindowClose {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 窗口编号 / Window.
                window: i32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 打开时给的值 / Cookie from opening.
                user: u64,
                /// CLOSED_* / CLOSED_*.
                reason: u32,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
            });
        number!(/// 玩家快死了 / A player is about to die.
            PLAYER_DYING: u16 = 211);
        record!(/// 进入死亡流程之前，可取消，取消后停在 1 点血 / Before the death sequence; cancelling leaves one health point.
            PlayerDying {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 伤害类型 / Damage type.
                damage_type: i32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 造成者或零 / Causing entity or zero.
                attacker: Handle,
                /// 造成者的 UUID，未知为零 / Causing UUID or zero.
                attacker_uuid: Uuid,
                /// 直接命中者或零 / Direct entity or zero.
                direct: Handle,
                /// 1 是玩家造成的 / 1 when a player caused it.
                attacker_is_player: u32,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
            });
        number!(/// 进服 / Join.
            ANNOUNCE_JOIN: u32 = 1);
        number!(/// 离服 / Quit.
            ANNOUNCE_QUIT: u32 = 2);
        number!(/// 死亡 / Death.
            ANNOUNCE_DEATH: u32 = 3);
        number!(/// 进度 / Advancement.
            ANNOUNCE_ADVANCEMENT: u32 = 4);
        number!(/// 进出、死亡、进度的广播 / A join, quit, death or advancement message.
            ANNOUNCEMENT: u16 = 212);
        record!(/// 广播之前，可取消，可换文字 / Before it is broadcast; cancellable and the text is editable.
            Announcement {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 玩家 UUID / Player UUID.
                uuid: Uuid,
                /// ANNOUNCE_* / ANNOUNCE_*.
                kind: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 凶手或零 / Killer or zero.
                killer: Handle,
                /// JSON 组件 / JSON component.
                text: Str,
            });
        number!(/// 放行 / Allowed.
            VERDICT_ALLOWED: u32 = 0);
        number!(/// 封禁 / Banned.
            VERDICT_BANNED: u32 = 1);
        number!(/// 不在白名单 / Not whitelisted.
            VERDICT_WHITELIST: u32 = 2);
        number!(/// IP 被封 / Address banned.
            VERDICT_IP_BANNED: u32 = 3);
        number!(/// 满员 / Server full.
            VERDICT_FULL: u32 = 4);
        number!(/// 原版检查完的登录结论 / The vanilla login verdict.
            LOGIN_VERDICT: u16 = 213);
        record!(/// 取消位先按原版结论置好，清掉就放行 / The veto starts as the vanilla verdict; clear it to let the player in.
            LoginVerdict {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 认证身份 / Authenticated identity.
                uuid: Uuid,
                /// 名字 / Name.
                name: Str,
                /// 地址 / Address.
                address: Str,
                /// VERDICT_* / VERDICT_*.
                verdict: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 拒绝原因 JSON / Refusal component.
                reason: Str,
                /// 换掉原因，JSON / Replace the reason, as JSON.
                reply: Option<NetworkReplyFn>,
            });
        number!(/// 容器里一格变了，只读 / A container slot changed.
            CONTAINER_CHANGE: u16 = 214);
        record!(/// 点完之后按真正变了的格报，只读 / Reported per slot that really changed after a click, read only.
            ContainerChange {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 窗口编号 / Window.
                container: i32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 方块位置 / Block position.
                pos: BlockPos,
                /// 保留，零 / Reserved, zero.
                reserved2: u32,
                /// 实体容器或零 / Entity container or zero.
                entity: Handle,
                /// 容器格 / Container slot.
                slot: i32,
                /// 原物品 / Previous item.
                before: Item,
                /// 现物品 / Current item.
                after: Item,
                /// 保留，零 / Reserved, zero.
                reserved3: u32,
            });
        number!(/// 玩家 / Player.
            CAUSE_PLAYER: u8 = 1);
        number!(/// 连带掉落 / Lost its support.
            CAUSE_DROP: u8 = 2);
        number!(/// 流体 / Fluid.
            CAUSE_FLUID: u8 = 3);
        number!(/// 火 / Fire.
            CAUSE_FIRE: u8 = 4);
        number!(/// 爆炸 / Explosion.
            CAUSE_EXPLOSION: u8 = 5);
        number!(/// 生物 / Mob.
            CAUSE_MOB: u8 = 6);
        number!(/// 活塞 / Piston.
            CAUSE_PISTON: u8 = 7);
        number!(/// 生长 / Growth.
            CAUSE_GROWTH: u8 = 8);
        number!(/// 红石 / Redstone.
            CAUSE_REDSTONE: u8 = 9);
        number!(/// 插件 / Plugin.
            CAUSE_PLUGIN: u8 = 10);
        number!(/// 命令 / Command.
            CAUSE_COMMAND: u8 = 11);
        record!(/// 一格的变化 / One changed cell.
            BlockChange {
                /// 位置 / Position.
                pos: BlockPos,
                /// CAUSE_* / CAUSE_*.
                cause: u8,
                /// 保留，零 / Reserved, zero.
                reserved: u8,
                /// 保留，零 / Reserved, zero.
                reserved2: u16,
                /// 原状态 / Previous state.
                before: Handle,
                /// 现状态 / Current state.
                after: Handle,
                /// 是谁干的，未知为零 / Who did it or zero.
                actor: Handle,
                /// UUID，未知为零 / UUID or zero.
                actor_uuid: Uuid,
                /// 实体种类，未知为 -1 / Entity type or -1.
                actor_type: i32,
                /// 保留，零 / Reserved, zero.
                reserved3: u32,
            });
        number!(/// 一批方块变化，只读 / A batch of block changes.
            BLOCK_CHANGES: u16 = 215);
        record!(/// 方块阶段之后交，最多 4096 条一批，只读 / Handed over after the block phase, at most 4096 per batch, read only.
            BlockChanges {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 维度 / Dimension.
                dimension: Handle,
                /// 变化 / Changes.
                changes: *const BlockChange,
                /// 条数 / Number of changes.
                count: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
            });
        number!(/// 走 / Walking.
            CROSS_WALK: u32 = 1);
        number!(/// 坐骑 / Riding.
            CROSS_RIDE: u32 = 2);
        number!(/// 传送 / Teleport.
            CROSS_TELEPORT: u32 = 3);
        number!(/// 重生 / Respawn.
            CROSS_RESPAWN: u32 = 4);
        number!(/// 换维度 / Dimension change.
            CROSS_DIMENSION: u32 = 5);
        number!(/// 进服 / Join.
            CROSS_JOIN: u32 = 6);
        number!(/// 离服 / Quit.
            CROSS_QUIT: u32 = 7);
        number!(/// 区域增删 / The region was added or removed.
            CROSS_REGION: u32 = 8);
        number!(/// 玩家进出区域 / A player crosses a region.
            REGION_CROSS: u16 = 216);
        record!(/// 登记时说了之前问、而且是走、坐骑或传送时可取消 / Cancellable when the region asks first and the player walks, rides or teleports.
            RegionCross {
                /// 事件前缀 / Event prefix.
                header: EventHeader,
                /// 玩家 / Player.
                player: Handle,
                /// 区域 / Region.
                region: Handle,
                /// 登记时给的值 / Cookie from watching.
                user: u64,
                /// 1 是进，0 是出 / 1 entering, 0 leaving.
                entered: u32,
                /// CROSS_* / CROSS_*.
                cause: u32,
                /// 1 是这一次可以拒绝 / 1 when this crossing accepts a veto.
                can_cancel: u32,
                /// 保留，零 / Reserved, zero.
                reserved: u32,
                /// 从哪 / From.
                from: Location,
                /// 到哪 / To.
                to: Location,
            });
        callback!(/// 动态库导出的唯一入口 / Exported library entry point.
            EntryFn() -> *const PluginDescriptor);
    };
}
