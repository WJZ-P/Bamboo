//! 漏斗只重放抽取失败的槽位读取。抽签、战利品解包和真正的写入始终现场执行。
//! 整刻仍有随机数和实体依赖，不能加入通用触发器白名单。
//!
//! Only replay a rejected pull. Selection, loot unpacking and writes always run
//! live. The enclosing tick still depends on random draws and entities.

use mc_bamboo_core::BlockPos;
use mc_bamboo_protocol::item::ItemStack;

use crate::{World, hopper::HOPPER_CONTAINER_SIZE};

type Slot = (i32, i32);
type Target = [Slot; HOPPER_CONTAINER_SIZE];

fn plain(stack: &ItemStack) -> Option<Slot> {
    (stack.added.is_empty() && stack.removed.is_empty() && stack.bundle_selected.is_none())
        .then_some((stack.item, stack.count))
}

/// 每个漏斗至多记上次失败的一次。带组件的物品走原路径，不保留任意长度的玩家数据。
/// Keep at most one miss per hopper. Bypass patched stacks to bound retained player data.
pub(crate) struct RejectedPull {
    uid: i32,
    source: Box<[Slot]>,
    target: Target,
}

impl RejectedPull {
    pub(crate) fn read_target(world: &mut World, pos: BlockPos) -> Option<Target> {
        world.peek_container(pos, |container| {
            if container.size() != HOPPER_CONTAINER_SIZE {
                return None;
            }
            let mut slots = [(0, 0); HOPPER_CONTAINER_SIZE];
            for (index, slot) in slots.iter_mut().enumerate() {
                *slot = plain(&container.get(index))?;
            }
            Some(slots)
        })?
    }

    pub(crate) fn record(world: &World, target: Option<Target>, uid: i32) -> Option<Box<Self>> {
        let target = target?;
        let items = crate::hopper::vehicle_items(world, uid)?;
        if items.len() > 27 {
            return None;
        }
        let source = items.iter().map(plain).collect::<Option<Box<[_]>>>()?;
        Some(Box::new(Self {
            uid,
            source,
            target,
        }))
    }

    pub(crate) fn replay(&self, world: &World, target: Option<Target>, uid: i32) -> bool {
        uid == self.uid
            && crate::hopper::vehicle_items(world, uid).is_some_and(|items| {
                items.len() == self.source.len()
                    && items
                        .iter()
                        .zip(&self.source)
                        .all(|(item, slot)| plain(item) == Some(*slot))
            })
            && target == Some(self.target)
    }
}
