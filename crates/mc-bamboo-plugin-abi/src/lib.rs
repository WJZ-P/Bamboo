#![no_std]
//! 原生插件契约。指针和视图仅在所属回调期间有效，句柄仅在当前服务实例内有效。
//! Native plugin contract. Views are borrowed for one call and handles are local to one server.

macro_rules! number {
    ($(#[$doc:meta])* $name:ident: $ty:ty = $value:expr) => {
        $(#[$doc])* pub const $name: $ty = $value;
    };
}

macro_rules! status {
    ($($name:ident = $value:literal),* $(,)?) => {
        /// 宿主和插件之间的结果码。未知值也是错误。
        /// Host/plugin result code. Unknown values also indicate failure.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(transparent)]
        pub struct Status(pub i32);
        impl Status {
            $(#[doc = stringify!($name)] pub const $name: Self = Self($value);)*
        }
    };
}

macro_rules! alias {
    ($(#[$doc:meta])* $name:ident = $ty:ty) => {
        $(#[$doc])* pub type $name = $ty;
    };
}

macro_rules! callback {
    ($(#[$doc:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty) => {
        $(#[$doc])* pub type $name = unsafe extern "C" fn($($arg: $ty),*) -> $ret;
    };
}

macro_rules! record {
    ($(#[$doc:meta])* $name:ident { $($(#[$field_doc:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        $(#[$doc])* #[repr(C)] #[derive(Clone, Copy, Debug, Default)]
        pub struct $name { $($(#[$field_doc])* pub $field: $ty,)* }
    };
}

include!("contract.rs");
records!();

impl DataTarget {
    /// 目标玩家。 / A player target.
    pub fn player(owner: Handle) -> Self {
        Self {
            kind: DATA_PLAYER,
            owner,
            ..Self::default()
        }
    }
    /// 目标实体。 / A non-player entity target.
    pub fn entity(owner: Handle) -> Self {
        Self {
            kind: DATA_ENTITY,
            owner,
            ..Self::default()
        }
    }
    /// 目标区块，使用区块坐标。 / A chunk target in chunk coordinates.
    pub fn chunk(dimension: Handle, x: i32, z: i32) -> Self {
        Self {
            kind: DATA_CHUNK,
            owner: dimension,
            pos: BlockPos { x, y: 0, z },
        }
    }
    /// 目标方块实体。 / A block entity in block coordinates.
    pub fn block_entity(dimension: Handle, pos: BlockPos) -> Self {
        Self {
            kind: DATA_BLOCK_ENTITY,
            owner: dimension,
            pos,
        }
    }
}
impl Str {
    /// 借用 UTF-8 文本；调用者必须在原字符串失效前用完。
    /// Borrow UTF-8 text for use within the source string's lifetime.
    pub fn borrowed(text: &str) -> Self {
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
        }
    }

    /// # Safety
    /// 非空切片指向至少 len 个可读字节，并在返回的借用期内保持不变。
    /// A nonempty view must reference len readable, immutable bytes for the returned lifetime.
    pub unsafe fn as_str<'a>(self) -> Option<&'a str> {
        if self.len == 0 {
            return Some("");
        }
        if self.ptr.is_null() || self.len > isize::MAX as usize {
            return None;
        }
        core::str::from_utf8(unsafe { core::slice::from_raw_parts(self.ptr, self.len) }).ok()
    }
}

impl Bytes {
    /// 借用二进制数据。 / Borrow binary data.
    pub fn borrowed(bytes: &[u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }

    /// # Safety
    /// 非空视图在返回的借用期内必须指向至少 len 个可读且不变的字节。
    /// A nonempty view must reference len readable, immutable bytes for the returned lifetime.
    pub unsafe fn as_slice<'a>(self) -> Option<&'a [u8]> {
        if self.len == 0 {
            return Some(&[]);
        }
        if self.ptr.is_null() || self.len > isize::MAX as usize {
            return None;
        }
        Some(unsafe { core::slice::from_raw_parts(self.ptr, self.len) })
    }
}

mod layout;

/// 已定义的事件种数。 / Number of defined event kinds.
pub const EVENT_COUNT: usize = ENTITY_ATTRIBUTE_CHANGE as usize + 1;

/// 事件可以采用监听器返回的取消位。 / Whether listeners may veto this event.
pub const fn cancellable(kind: u16) -> bool {
    kind < EVENT_COUNT as u16
        && !matches!(
            kind,
            PLUGIN_MESSAGE
                | PLAYER_JOIN
                | PLAYER_QUIT
                | PLAYER_DEATH
                | PLAYER_RESPAWN
                | CONTAINER_CLOSE
                | ENTITY_REMOVE
                | ENTITY_DEATH
                | CHUNK_DELIVERED
                | CHUNK_RECLAIMED
                | WEATHER_CHANGE
                | TIME_JUMP
                | WORLD_SAVE
                | DATAPACK_RELOAD
                | BLOCK_EXP
                | BLOCK_DROP_ITEM
                | BLOCK_DAMAGE_ABORT
                | BLOCK_CAN_BUILD
                | PLAYER_BED_LEAVE
                | PLAYER_ITEM_BREAK
                | COOK_START
                | FURNACE_EXTRACT
                | CLIENT_OPTIONS
                | LOCALE_CHANGE
                | RESOURCE_PACK_STATUS
                | PLAYER_INPUT
                | PLAYER_KICK
                | ADVANCEMENT_DONE
                | ENTITY_UNLEASH
                | PLAYER_ARMOR_CHANGE
                | PLAYER_CHANGED_MAIN_HAND
                | PLAYER_STOP_USING_ITEM
                | PLAYER_HEALTH_CHANGE
                | PLAYER_ABSORPTION_CHANGE
                | PLAYER_AIR_CHANGE
                | PLAYER_FREEZE_CHANGE
                | PLAYER_BURNING_CHANGE
                | PLAYER_LEVEL_CHANGE
                | PLAYER_SATURATION_CHANGE
                | PLAYER_EXHAUSTION_CHANGE
                | PLAYER_GROUND_CHANGE
                | PLAYER_HAND_CHANGE
                | PLAYER_ATTRIBUTE_CHANGE
                | ENTITY_HEALTH_CHANGE
                | ENTITY_AIR_CHANGE
                | ENTITY_FREEZE_CHANGE
                | ENTITY_BURNING_CHANGE
                | ENTITY_GROUND_CHANGE
                | ENTITY_AGGRESSION_CHANGE
                | ENTITY_BABY_CHANGE
                | ENTITY_WATER_CHANGE
                | ENTITY_ARROW_COUNT_CHANGE
                | ENTITY_STINGER_COUNT_CHANGE
                | ENTITY_FLAGS_CHANGE
                | ENTITY_EQUIPMENT_CHANGE
                | ENTITY_ATTRIBUTE_CHANGE
        )
}

/// 同一主版本中，宿主必须满足插件所需的小版本。 / The host must provide the minor revision required by the plugin.
pub const fn supports_minor(host: u16, required: u16) -> bool {
    host >= required
}

/// 并行计算中由持岛线程同步答复的事件。 / Events answered by the island during parallel compute.
pub const ORDERED_DAMAGE_EVENTS: u128 = (1 << ENTITY_HURT) | (1 << ENTITY_DEATH);

/// 在持岛线程通过实体表裁决。 / Decisions through the live table on the owner.
pub const ENTITY_TABLE_EVENTS: u128 =
    (1 << ENTITY_REMOVE) | (1 << ENTITY_SPAWN) | (1 << ENTITY_BREED);

/// 并行驱动中需绑定的低区监听。 / Low listeners bound during parallel ticks.
pub const ORDERED_ENTITY_EVENTS: u128 = ORDERED_DAMAGE_EVENTS
    | (1 << ENTITY_TAME)
    | (1 << PROJECTILE_HIT)
    | (1 << EXPLOSION_PRIME)
    | (1 << ENTITY_COMBUST)
    | (1 << ENTITY_PICKUP_ITEM)
    | (1 << ITEM_DESPAWN)
    | (1 << ITEM_MERGE)
    | (1 << PLAYER_FISH)
    | (1 << TARGET_CHANGE)
    | (1 << ENTITY_TELEPORT)
    | (1 << ENTITY_RESURRECT);

/// 并行驱动中需绑定的高区监听。 / High listeners bound during parallel ticks.
pub const ORDERED_EXTENDED_EVENTS: u128 = (1 << (ENTITY_UNLEASH - 128))
    | (1 << (ENTITY_POTION_EFFECT - 128))
    | (1 << (ENTITY_KNOCKBACK - 128))
    | (1 << (ENTITY_DROP_ITEM - 128))
    | (1 << (ENTITY_TOGGLE_SWIM - 128))
    | (1 << (POTION_SPLASH - 128))
    | (1 << (LINGERING_POTION_SPLASH - 128))
    | (1 << (AREA_EFFECT_CLOUD_APPLY - 128))
    | (1 << (EXP_BOTTLE - 128))
    | (1 << (FIREWORK_EXPLODE - 128))
    | (1 << (SLIME_SPLIT - 128))
    | (1 << (PIGLIN_BARTER - 128))
    | (1 << (VILLAGER_CAREER_CHANGE - 128))
    | (1 << (VILLAGER_ACQUIRE_TRADE - 128))
    | (1 << (VILLAGER_REPLENISH_TRADE - 128));

/// 要求实体在岛线程按精确顺序执行的监听位。 / Events requiring precise island-thread entity ticks.
pub const PRECISE_ENTITY_EVENTS: u128 = 1 << ENTITY_RIDE;

/// 高编号事件需要精确驱动的位，从 128 起算。 / Precise entity event bits relative to 128.
pub const PRECISE_EXTENDED_EVENTS: u128 = (1 << (SHEEP_DYE_WOOL - 128))
    | (1 << (SHEEP_REGROW_WOOL - 128))
    | (1 << (CREEPER_POWER - 128))
    | (1 << (PIG_ZAP - 128))
    | (1 << (STRIDER_TEMPERATURE_CHANGE - 128))
    | (1 << (BAT_TOGGLE_SLEEP - 128))
    | (1 << (ENTITY_SPELL_CAST - 128));

#[doc(hidden)]
pub mod component;
