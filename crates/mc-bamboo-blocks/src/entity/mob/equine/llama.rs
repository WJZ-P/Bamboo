//! 羊驼自己的随机化：力量（`setRandomStrength`）、毛色，以及繁殖时的继承。
//!
//! Llama-only randomization: strength, colour and their inheritance.

use super::{EquineState, Inheritance, JavaRandom, RandomSource};

/// `Llama.finalizeSpawn`：先抽力量（4% 概率上限是 5）。
///
/// `Llama.finalizeSpawn`: draw strength (a 4% chance of a cap of 5).
pub(super) fn roll_strength(state: &mut EquineState, random: &dyn RandomSource) {
    let max = if random.next_float() < 0.04 { 5 } else { 3 };
    state.strength = 1 + random.next_int(max);
}

/// `Llama.getBreedOffspring`：力量在父母较大值内抽，3% 再加一，毛色随机取一方。
///
/// Strength drawn under the stronger parent plus a 3% bonus; colour from either parent.
pub(super) fn inherit(
    child: &mut EquineState,
    a: Inheritance,
    b: Inheritance,
    random: &mut JavaRandom,
) {
    let base = 1 + random.next_int_bounded(a.strength.max(b.strength).max(1));
    let bonus = i32::from(random.next_float() < 0.03);
    child.strength = (base + bonus).min(5);
    child.variant = if random.next_boolean() {
        a.variant
    } else {
        b.variant
    };
}
