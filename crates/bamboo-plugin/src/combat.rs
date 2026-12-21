//! Native combat, equipment and living state.
use crate::{
    Api, Status, abi,
    context::{read, result},
};
use abi::Handle;
impl Api {
    /// 读取基础值和生效值 / Read base, effective value, default, bounds and modifier count.
    pub fn attribute(
        self,
        target: abi::DataTarget,
        attribute: i32,
    ) -> Result<abi::AttributeInfo, Status> {
        let f = self.0.attribute.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, attribute, out) })
    }
    /// 设置基础值 / Set the persistent base value.
    pub fn set_attribute_base(
        self,
        target: abi::DataTarget,
        attribute: i32,
        base: f64,
    ) -> Result<(), Status> {
        let f = self.0.set_attribute_base.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, attribute, base) })
    }
    /// 还原基础值 / Restore the default base without removing modifiers.
    pub fn reset_attribute_base(
        self,
        target: abi::DataTarget,
        attribute: i32,
    ) -> Result<(), Status> {
        let f = self.0.reset_attribute_base.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, attribute) })
    }
    /// 读取自己的临时修饰符 / Read a temporary modifier owned by this plugin.
    pub fn attribute_modifier(
        self,
        target: abi::DataTarget,
        attribute: i32,
        key: &str,
    ) -> Result<abi::AttributeModifier, Status> {
        let f = self.0.attribute_modifier.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, attribute, abi::Str::borrowed(key), out) })
    }
    /// 添加或替换自己的临时修饰符 / Upsert an owned transient modifier.
    pub fn set_attribute_modifier(
        self,
        target: abi::DataTarget,
        attribute: i32,
        key: &str,
        modifier: abi::AttributeModifier,
    ) -> Result<(), Status> {
        let f = self.0.set_attribute_modifier.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, attribute, abi::Str::borrowed(key), modifier) })
    }
    /// 移除自己的临时修饰符 / Remove one owned transient modifier.
    pub fn remove_attribute_modifier(
        self,
        target: abi::DataTarget,
        attribute: i32,
        key: &str,
    ) -> Result<(), Status> {
        let f = self.0.remove_attribute_modifier.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, attribute, abi::Str::borrowed(key)) })
    }
    /// 清除自己在一项属性上的加成 / Clear owned modifiers on one attribute and return the count.
    pub fn clear_attribute_modifiers(
        self,
        target: abi::DataTarget,
        attribute: i32,
    ) -> Result<u32, Status> {
        let f = self.0.clear_attribute_modifiers.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, attribute, out) })
    }
    /// 查询生物装备槽掉率 / Read a mob equipment drop chance.
    pub fn equipment_drop_chance(self, entity: Handle, slot: i32) -> Result<f32, Status> {
        let f = self.0.equipment_drop_chance.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, slot, out) })
    }
    /// 设置生物装备槽掉率 / Set a mob equipment drop chance.
    pub fn set_equipment_drop_chance(
        self,
        entity: Handle,
        slot: i32,
        chance: f32,
    ) -> Result<(), Status> {
        let f = self.0.set_equipment_drop_chance.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, slot, chance) })
    }
    /// 重置生物装备槽掉率 / Reset the slot to the vanilla default.
    pub fn reset_equipment_drop_chance(self, entity: Handle, slot: i32) -> Result<(), Status> {
        let f = self.0.reset_equipment_drop_chance.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, slot) })
    }
    /// 读取生物行为标志 / Read the mob behavior bit mask.
    pub fn mob_flags(self, entity: Handle) -> Result<u32, Status> {
        let f = self.0.mob_flags.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 切换一项生物行为 / Set one mob behavior flag.
    pub fn set_mob_flag(self, entity: Handle, flag: u32, enabled: bool) -> Result<(), Status> {
        let f = self.0.set_mob_flag.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, flag, enabled.into()) })
    }
    /// 读取氧气值 / Read air supply.
    pub fn air_supply(self, target: abi::DataTarget) -> Result<i32, Status> {
        let f = self.0.air_supply.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 设置氧气值 / Set air supply.
    pub fn set_air_supply(self, target: abi::DataTarget, value: i32) -> Result<(), Status> {
        let f = self.0.set_air_supply.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, value) })
    }
    /// 读取冻结刻数 / Read frozen ticks.
    pub fn freeze_ticks(self, target: abi::DataTarget) -> Result<i32, Status> {
        let f = self.0.freeze_ticks.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 设置冻结刻数 / Set frozen ticks.
    pub fn set_freeze_ticks(self, target: abi::DataTarget, value: i32) -> Result<(), Status> {
        let f = self.0.set_freeze_ticks.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, value) })
    }
    /// 读取剩余燃烧刻数 / Read fire ticks.
    pub fn fire_ticks(self, target: abi::DataTarget) -> Result<i32, Status> {
        let f = self.0.fire_ticks.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 设置剩余燃烧刻数 / Set fire ticks.
    pub fn set_fire_ticks(self, target: abi::DataTarget, value: i32) -> Result<(), Status> {
        let f = self.0.set_fire_ticks.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, value) })
    }
    /// 读取伤害冷却 / Read damage cooldown.
    pub fn damage_cooldown(self, target: abi::DataTarget) -> Result<i32, Status> {
        let f = self.0.damage_cooldown.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 设置伤害冷却 / Set damage cooldown.
    pub fn set_damage_cooldown(self, target: abi::DataTarget, value: i32) -> Result<(), Status> {
        let f = self.0.set_damage_cooldown.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, value) })
    }
    /// 读取吸收生命值 / Read absorption.
    pub fn absorption(self, target: abi::DataTarget) -> Result<f32, Status> {
        let f = self.0.absorption.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 设置吸收生命值 / Set absorption.
    pub fn set_absorption(self, target: abi::DataTarget, value: f32) -> Result<(), Status> {
        let f = self.0.set_absorption.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, value) })
    }
    /// 读取累计摔落距离 / Read fall distance.
    pub fn fall_distance(self, target: abi::DataTarget) -> Result<f64, Status> {
        let f = self.0.fall_distance.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 设置累计摔落距离 / Set fall distance.
    pub fn set_fall_distance(self, target: abi::DataTarget, value: f64) -> Result<(), Status> {
        let f = self.0.set_fall_distance.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, value) })
    }
    /// 查询是否着地 / Check whether the target is grounded.
    pub fn is_grounded(self, target: abi::DataTarget) -> Result<bool, Status> {
        let f = self.0.is_grounded.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) }).map(|v| v != 0)
    }
    /// 读取受伤动画剩余刻数 / Read remaining hurt animation ticks.
    pub fn hurt_ticks(self, target: abi::DataTarget) -> Result<i32, Status> {
        let f = self.0.hurt_ticks.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 读取上次伤害比较值 / Read the last damage used by the cooldown check.
    pub fn last_damage(self, target: abi::DataTarget) -> Result<f32, Status> {
        let f = self.0.last_damage.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 读取眼睛位置 / Read eye coordinates.
    pub fn eye_location(self, target: abi::DataTarget) -> Result<abi::Location, Status> {
        let f = self.0.eye_location.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 读取世界坐标碰撞箱 / Read world-space bounds.
    pub fn entity_bounds(self, target: abi::DataTarget) -> Result<abi::EntityBounds, Status> {
        let f = self.0.entity_bounds.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, out) })
    }
    /// 查询饥饿消耗度 / Read player food exhaustion.
    pub fn player_exhaustion(self, player: Handle) -> Result<f32, Status> {
        let f = self.0.player_exhaustion.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, out) })
    }
    /// 设置饥饿消耗度 / Set player food exhaustion.
    pub fn set_player_exhaustion(self, player: Handle, value: f32) -> Result<(), Status> {
        let f = self.0.set_player_exhaustion.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, value) })
    }
    /// 读取当前伤害 / Read current damage before mitigation.
    pub fn event_damage(self) -> Result<f32, Status> {
        let f = self.0.event_damage.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 修改当前伤害 / Stage damage before mitigation.
    pub fn set_event_damage(self, value: f32) -> Result<(), Status> {
        let f = self.0.set_event_damage.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(value) })
    }
    /// 查询此次伤害的来源 / Read the current damage source.
    pub fn damage_source(self) -> Result<abi::DamageInfo, Status> {
        let f = self.0.damage_source.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
}
