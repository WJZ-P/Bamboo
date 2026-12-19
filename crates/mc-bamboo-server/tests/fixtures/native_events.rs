//! 环回测试的动态库。观察回调把宿主最终采用的取消位留给测试。
//! Library for the loopback test. Monitors record the final cancellation flags.
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use std::{fs, path::PathBuf};

struct Guard(PathBuf);

impl Plugin for Guard {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::BLOCK_DAMAGE,
            abi::ITEM_DESPAWN,
            abi::INVENTORY_CREATIVE,
            abi::PLAYER_ANIMATION,
            abi::LECTERN_TAKE,
            abi::PLAYER_MOVE,
            abi::RESOURCE_PACK_STATUS,
            abi::ADVANCEMENT_CRITERION,
            abi::ADVANCEMENT_DONE,
            abi::PLAYER_OPEN_SIGN,
            abi::PLAYER_ITEM_COOLDOWN,
            abi::PLAYER_LEASH_ENTITY,
            abi::PLAYER_UNLEASH_ENTITY,
            abi::ENTITY_UNLEASH,
            abi::ENTITY_POTION_EFFECT,
            abi::ENTITY_KNOCKBACK,
            abi::ENTITY_DROP_ITEM,
            abi::ENTITY_TOGGLE_GLIDE,
            abi::ENTITY_TOGGLE_SWIM,
            abi::ENTITY_INTERACT,
            abi::PLAYER_ITEM_FRAME_CHANGE,
            abi::PLAYER_NAME_ENTITY,
            abi::PLAYER_RIPTIDE,
            abi::PLAYER_ELYTRA_BOOST,
            abi::PLAYER_ARMOR_CHANGE,
            abi::PLAYER_SET_SPAWN,
            abi::PLAYER_STOP_USING_ITEM,
            abi::POTION_SPLASH,
            abi::LINGERING_POTION_SPLASH,
            abi::AREA_EFFECT_CLOUD_APPLY,
            abi::EXP_BOTTLE,
            abi::FIREWORK_EXPLODE,
            abi::ENTITY_PLACE,
            abi::SHEEP_DYE_WOOL,
            abi::SHEEP_REGROW_WOOL,
            abi::SLIME_SPLIT,
            abi::CREEPER_POWER,
            abi::PIG_ZAP,
            abi::STRIDER_TEMPERATURE_CHANGE,
            abi::BAT_TOGGLE_SLEEP,
            abi::PIGLIN_BARTER,
            abi::VILLAGER_CAREER_CHANGE,
            abi::VILLAGER_ACQUIRE_TRADE,
            abi::VILLAGER_REPLENISH_TRADE,
            abi::HORSE_JUMP,
            abi::ENTITY_ENTER_LOVE_MODE,
            abi::ENTITY_SPELL_CAST,
            abi::PLAYER_CHANGED_MAIN_HAND,
            abi::PLAYER_READY_ARROW,
            abi::PLAYER_VELOCITY,
            abi::PLAYER_FLOWER_POT_MANIPULATE,
        ] {
            reg.event(kind, abi::NORMAL, false, u64::from(kind))?;
            reg.monitor(kind, false, u64::from(kind))?;
        }
        Ok(Self(reg.plugin_dir().to_owned()))
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }

    fn on_disable(&self) -> Status {
        if fs::write(self.0.join("stopped"), []).is_ok() {
            Status::OK
        } else {
            Status::INVALID
        }
    }

    fn on_event(&self, event: &mut Event<'_>, kind: u64) -> Result<(), Status> {
        let refuse = match event.data {
            EventData::BlockDamage(e) => (e.pos.x, e.pos.y, e.pos.z) == (10, -60, 8),
            EventData::ItemDespawn(e) => e.subject.entity != 0 && e.count == 3,
            EventData::InventoryCreative(e) => e.slot == 36 && e.count == 7,
            EventData::PlayerAnimation(e) => e.hand == 0,
            EventData::LecternTake(e) => (e.pos.x, e.pos.y, e.pos.z) == (8, -60, 10),
            EventData::PlayerMove(e) => e.from.x == 8.5 && e.to.x == 8.625,
            EventData::AdvancementCriterion("minecraft:story/root", "crafting_table") => {
                !self.0.join(format!("denied-{kind}")).exists()
            }
            EventData::AdvancementDone("minecraft:story/root") => {
                if event.set_cancelled(true) != Status::INVALID {
                    return Err(Status::INVALID);
                }
                false
            }
            EventData::AdvancementCriterion(..) | EventData::AdvancementDone(_) => return Ok(()),
            EventData::PlayerOpenSign(e) => (e.pos.x, e.pos.y, e.pos.z, e.side) == (6, -60, 8, 1),
            EventData::PlayerItemCooldown(_, ticks, key) => {
                key == "minecraft:goat_horn" && ticks == 140
            }
            EventData::PlayerLeashEntity(e) => {
                e.entity != 0
                    && e.holder == e.player
                    && !self.0.join(format!("denied-{kind}")).exists()
            }
            EventData::PlayerUnleashEntity(e) => e.entity != 0 && e.holder == e.player,
            EventData::EntityUnleash(e) => {
                if e.holder == 0
                    || e.reason != abi::UNLEASH_DISTANCE
                    || event.set_cancelled(true) != Status::INVALID
                {
                    return Err(Status::INVALID);
                }
                false
            }
            EventData::EntityPotionEffect(e) => {
                e.action == abi::POTION_ADD && e.previous.id == -1 && e.proposed.duration == 160
            }
            EventData::EntityKnockback(e) => e.strength > 0. && e.subject.entity != 0,
            EventData::EntityDropItem(e) => {
                if e.count <= 0 || e.subject.entity == 0 {
                    return Err(Status::INVALID);
                }
                fs::write(self.0.join(format!("drop-{}", e.subject.entity_type)), [])
                    .map_err(|_| Status::INVALID)?;
                true
            }
            EventData::EntityToggleGlide(e) => {
                e.enabled == 1 && !self.0.join(format!("denied-{kind}")).exists()
            }
            EventData::EntityToggleSwim(e) => e.enabled == 1,
            EventData::EntityInteract(e) => e.entity != 0,
            EventData::PlayerItemFrameChange(e) => e.action == abi::FRAME_INSERT,
            EventData::PlayerNameEntity(entity, name) => entity != 0 && name.contains("Maple"),
            EventData::PlayerRiptide(e) => e.hand == 0 && e.strength == 1.5,
            EventData::PlayerElytraBoost(e) => e.hand == 0 && e.count > 0,
            EventData::PlayerArmorChange(e) if e.slot != 4 || e.previous != -1 || e.current < 0 => {
                return Err(Status::INVALID);
            }
            EventData::PlayerStopUsingItem(e) => {
                if e.hand != 0 || event.set_cancelled(true) != Status::INVALID {
                    return Err(Status::INVALID);
                }
                fs::write(
                    self.0.join(format!("stop-{}", e.item_id)),
                    e.ticks.to_le_bytes(),
                )
                .map_err(|_| Status::INVALID)?;
                false
            }
            EventData::PlayerChangedMainHand(e) => {
                if (e.previous, e.current) != (1, 0) || event.set_cancelled(true) != Status::INVALID
                {
                    return Err(Status::INVALID);
                }
                false
            }
            EventData::PlayerReadyArrow(e) => e.hand == 0 && e.count == 3,
            EventData::PlayerVelocity(e) => e.y == 0. && (e.x != 0. || e.z != 0.),
            EventData::PlayerFlowerPotManipulate(e) => e.planting == 1 && e.previous != e.current,
            EventData::PlayerArmorChange(_) => {
                if event.set_cancelled(true) != Status::INVALID {
                    return Err(Status::INVALID);
                }
                false
            }
            EventData::PlayerSetSpawn(e) => e.cause == abi::SET_SPAWN_COMMAND && e.forced == 1,
            EventData::PotionSplash(e) => e.subject.entity != 0,
            EventData::LingeringPotionSplash(e) => {
                e.subject.entity != 0 && !self.0.join(format!("denied-{kind}")).exists()
            }
            EventData::AreaEffectCloudApply(e) => e.target != 0 && e.radius > 0.,
            EventData::ExpBottle(e) => (3..=11).contains(&e.experience),
            EventData::FireworkExplode(e) => e.subject.entity != 0,
            EventData::EntityPlace(e) => e.player != 0,
            EventData::SheepDyeWool(e) => e.previous != e.proposed,
            EventData::SheepRegrowWool(e) => e.subject.entity != 0,
            EventData::SlimeSplit(e) => e.size > 1 && (2..=4).contains(&e.count),
            EventData::CreeperPower(e) => e.bolt != 0,
            EventData::PigZap(e) => e.bolt != 0,
            EventData::StriderTemperatureChange(e) => e.cold == 1,
            EventData::BatToggleSleep(e) => e.resting == 0,
            EventData::PiglinBarter(e) => e.stacks > 0,
            EventData::VillagerCareerChange(e) => e.previous != e.proposed,
            EventData::VillagerAcquireTrade(e) => e.count > 0,
            EventData::VillagerReplenishTrade(e) => e.uses > 0,
            EventData::HorseJump(e) => e.rider != 0 && e.scale == 80,
            EventData::EntityEnterLoveMode(e) => e.player != 0 && e.ticks == 600,
            EventData::EntitySpellCast(e) => (1..=5).contains(&e.spell),
            EventData::ResourcePackStatus(e) => {
                if (e.pack.high, e.pack.low, e.action) != (7, 11, 3)
                    || event.set_cancelled(true) != Status::INVALID
                {
                    return Err(Status::INVALID);
                }
                false
            }
            _ => return Err(Status::INVALID),
        };
        if refuse && event.set_cancelled(true) != Status::OK {
            return Err(Status::INVALID);
        }
        fs::write(self.0.join(format!("received-{kind}")), []).map_err(|_| Status::INVALID)
    }

    fn on_monitor(&self, event: &Event<'_>, kind: u64) -> Result<(), Status> {
        // 后续滑翔要再移动，药水也可能再变，按原场景分别记录。
        // Later gliding moves again and potions may change, so keep the original samples separate.
        match event.data {
            EventData::PlayerMove(e) if e.to.x != 8.625 => return Ok(()),
            EventData::EntityPotionEffect(e) if e.proposed.duration != 160 => return Ok(()),
            EventData::PlayerVelocity(e) => {
                // The spear lunge is horizontal. Check every velocity veto,
                // but don't let a later, allowed impulse overwrite its sample.
                let horizontal = e.y == 0. && (e.x != 0. || e.z != 0.);
                if event.cancelled() != horizontal {
                    return Err(Status::INVALID);
                }
                if !horizontal {
                    return Ok(());
                }
            }
            _ => {}
        }
        if event.cancelled() {
            fs::write(self.0.join(format!("denied-{kind}")), []).map_err(|_| Status::INVALID)?;
        }
        fs::write(
            self.0.join(format!("observed-{kind}")),
            [u8::from(event.cancelled())],
        )
        .map_err(|_| Status::INVALID)
    }
}
bamboo_plugin::export_plugin!(Guard);
