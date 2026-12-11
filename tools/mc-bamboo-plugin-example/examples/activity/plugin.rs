//! 在动作所属岛观察物品栏与实体变化。 / Observe inventory and entity actions on their owning islands.
use bamboo_plugin::{Event, EventData, Logger, Plugin, Registrar, Status, abi};

struct Activity(Logger);

impl Plugin for Activity {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::INVENTORY_DRAG,
            abi::HELD_SLOT_CHANGE,
            abi::ITEM_CONSUME,
            abi::CRAFT_RESULT,
            abi::ENTITY_TAME,
            abi::ENTITY_BREED,
            abi::TARGET_CHANGE,
            abi::PROJECTILE_HIT,
            abi::ENTITY_RIDE,
        ] {
            reg.monitor(kind, false, 0)?;
        }
        Ok(Self(reg.logger()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        let action = match &event.data {
            EventData::InventoryDrag(v, slots) => {
                format!("drag player={} slots={}", v.player, slots.len() / 2)
            }
            EventData::HeldSlotChange(v) => {
                format!("select player={} slot={}", v.player, v.proposed)
            }
            EventData::ItemConsume(v) => format!("consume player={} item={}", v.player, v.item),
            EventData::CraftResult(v) => format!(
                "craft player={} item={} count={}",
                v.player, v.item, v.count
            ),
            EventData::EntityTame(v) => {
                format!("tame entity={} owner={}", v.subject.entity, v.player)
            }
            EventData::EntityBreed(v) => format!(
                "birth offspring={} parents={},{}",
                v.subject.entity, v.parent, v.partner
            ),
            EventData::TargetChange(v) => format!(
                "target entity={} previous={} proposed={}",
                v.subject.entity, v.previous, v.proposed
            ),
            EventData::ProjectileHit(v) => format!(
                "hit projectile={} target={} face={}",
                v.subject.entity, v.target, v.face
            ),
            EventData::EntityRide(v) => format!(
                "ride rider={} vehicle={} mounting={} reason={} can_cancel={}",
                v.rider, v.vehicle, v.mounting, v.reason, v.can_cancel
            ),
            _ => return Ok(()),
        };
        self.0.log(
            abi::LOG_DEBUG,
            &format!("{action} cancelled={}", event.cancelled()),
        );
        Ok(())
    }
}

bamboo_plugin::export_plugin!(Activity);
