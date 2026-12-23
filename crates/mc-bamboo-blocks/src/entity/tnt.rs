//! 点燃的 TNT，官方 `PrimedTnt`。
//!
//! 它也不调 `baseTick`：重力、移动、方块效果都在 `tick` 里自己做，引信归零时炸掉。
//! 实体伤害和掉落物不在范围里，爆炸只破坏方块、连锁点燃别的 TNT。

use mc_bamboo_core::Vec3;

use crate::entity::{
    Entity, EntityKind, PrimedTnt,
    ctx::{Command, EntityCtx},
    physics,
};

/// `PrimedTnt.tick()`。爆炸整段是一条意图命令，处理函数里有完整的 `&mut World`，
/// 所以射线、洗牌、连锁引信和掉落物的 `level.random` 取数顺序和精确模式一致。
pub(crate) fn tick_tnt(me: &mut Entity, mut data: PrimedTnt, ctx: &mut dyn EntityCtx) {
    me.apply_gravity();
    let movement = me.delta;
    me.move_entity(ctx, movement);
    me.apply_effects_from_blocks(ctx.blocks()).emit(me, ctx);
    me.delta = me.delta.scale(physics::air_drag());
    if me.on_ground {
        me.delta = me.delta.multiply(0.7, -0.5, 0.7);
    }

    data.fuse -= 1;
    // 归零的那一拍也要把引信写回去：实体这一拍还在，同步和比对都看得到 0。
    me.kind = EntityKind::Tnt(data);
    // 没炸的那一拍官方接着调 `updateFluidInteraction`：水流（0.014）和岩浆流推它、在水里清摔落
    // 距离。`PrimedTnt` 不调 `baseTick`，`firstTick` 一直是真，所以掉进水里从不溅水。
    // When it does not explode, vanilla then runs `updateFluidInteraction`: the water (0.014)
    // and lava currents push it and water resets the fall distance. `PrimedTnt` never runs
    // `baseTick`, so `firstTick` stays true and it never splashes.
    if data.fuse > 0 {
        me.update_projectile_fluid(ctx);
    } else {
        // 先把这一刻的公开数据和 owner 抓下来，再 `discard`：爆炸里死掉的玩家
        // 死亡消息要读 TNT 的显示名（`entity.minecraft.tnt` + `show_entity`），
        // 而 `discard` 之后它已经不在实体表里。
        //
        // Capture the public data and owner before `discard`: a player killed by the blast
        // needs the TNT's display name (`entity.minecraft.tnt` + `show_entity`) in the death
        // message, but the entity has left the table by then.
        let source = Box::new(me.clone().split().public);
        let owner = data.owner.or_else(|| {
            let uid = super::arrow::resolve_owner(ctx, data.owner_uuid?)?;
            (uid < super::FIRST_ENTITY_ID
                || ctx
                    .other(uid)
                    .is_some_and(|entity| matches!(entity.kind, super::KindPublic::Mob(_))))
            .then_some(uid)
        });
        me.discard();
        // 插件事件（Paper 的 `ExplosionPrimeEvent`）：TNT 先 `discard` 再问，拒绝时只是消失，
        // 不炸。
        // The plugin event: the TNT is discarded first, so a refusal only makes it vanish.
        if super::hooks::rejects_explosion(me, me.kind.entity_type(), 4.0, false) {
            return;
        }
        // 爆炸点是 `getY(0.0625)`，不是实体原点。
        let center = Vec3::new(me.position.x, me.y_at(0.0625), me.position.z);
        ctx.emit(
            Command::Explode {
                used_portal: data.used_portal,
                center,
                radius: 4.0,
                source,
                owner,
                owner_uuid: data.owner_uuid,
            },
            me,
        );
    }
    me.set_requires_precise_position(me.horizontal_collision || me.vertical_collision);
}
