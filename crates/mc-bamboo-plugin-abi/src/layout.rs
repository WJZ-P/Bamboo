use super::*;
use core::mem::{align_of, offset_of, size_of};

const P: usize = size_of::<usize>();
const U: usize = align_of::<u64>();
const fn aligned(n: usize, a: usize) -> usize {
    n.next_multiple_of(a)
}

macro_rules! layout {
    ($ty:ty, $size:expr, $align:expr; $($field:tt: $offset:expr),+) => {
        const _: () = {
            assert!(size_of::<$ty>() == $size);
            assert!(align_of::<$ty>() == $align);
            $(assert!(offset_of!($ty, $field) == $offset);)+
        };
    };
}

layout!(Status, 4, 4; 0: 0);
layout!(Str, P * 2, P; ptr: 0, len: P);
layout!(Bytes, P * 2, P; ptr: 0, len: P);
layout!(EventHeader, 8, 4; size: 0, kind: 4, flags: 6);
layout!(BlockPos, 12, 4; x: 0, y: 4, z: 8);
layout!(PlayerJoin, 16, U; header: 0, player: 8);
layout!(PlayerQuit, 16, U; header: 0, player: 8);
layout!(PlayerChat, 16 + 2 * P, U; header: 0, player: 8, text: 16);
layout!(PlayerCommand, 16 + 2 * P, U; header: 0, player: 8, text: 16);
const STATE: usize = aligned(36, U);
layout!(BlockBreak, STATE + 8, U; header: 0, player: 8, dimension: 16, pos: 24, previous: STATE);
layout!(BlockPlace, STATE + 16, U; header: 0, player: 8, dimension: 16, pos: 24, previous: STATE, placed: STATE + 8);
layout!(HostTable, 8 + 2 * P, P; size: 0, abi_minor: 4, log: 8, listen: 8 + P);
layout!(LoadInfo, 3 * P, P; size: 0, plugin_dir: P);
layout!(PluginDescriptor, 8 + 3 * P, P; size: 0, abi_major: 4, abi_minor: 6, on_load: 8, on_enable: 8 + P, on_disable: 8 + 2 * P);
