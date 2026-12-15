#![cfg(target_arch = "wasm32")]

// 此处专门测量恰好展开为 16 个标量参数的边界。
// This case deliberately lowers to exactly 16 scalar parameters.
#[expect(clippy::too_many_arguments)]
mod bindings {
    wit_bindgen::generate!({ path: "../wit" });
}

use bindings::{Damage, Guest, Hurt, health};

struct ProbeGuest;

impl Guest for ProbeGuest {
    fn empty() {}

    fn on_hurt(event: Hurt) -> u16 {
        Self::typed_hurt(event.header.flags, 0, event.payload)
    }

    fn typed_hurt(flags: u16, _: u64, payload: Damage) -> u16 {
        flags | u16::from(payload.amount > 0.0 && payload.subject.entity != payload.attacker)
    }

    fn chat(player: u64, text: String) -> u32 {
        text.len() as u32 ^ player as u32
    }

    fn compute(n: u32, mut seed: u64) -> u64 {
        for _ in 0..n {
            seed = seed.wrapping_mul(6364136223846793005).rotate_left(11) ^ 17;
        }
        seed
    }

    fn reads(n: u32) -> f32 {
        (0..n)
            .map(|i| health(u64::from(i & 1)).unwrap_or(0.0))
            .sum()
    }

    fn local_reads(n: u32) -> f32 {
        (0..n).map(|i| [19.0, 20.0][(i & 1) as usize]).sum()
    }

    fn pages() -> u32 {
        core::arch::wasm32::memory_size(0) as u32
    }

    fn spin() {
        loop {
            core::hint::spin_loop();
        }
    }
}

bindings::export!(ProbeGuest with_types_in bindings);
