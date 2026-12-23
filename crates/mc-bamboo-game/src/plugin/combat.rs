//! Native living-state operations. Resolve ownership before touching the actual game object.
use super::*;
use crate::command::{
    attribute::{attributes_of, store, supplier_of},
    select::Target,
};
use mc_bamboo_blocks::entity::hooks::Weapon;
use mc_bamboo_blocks::entity::{
    Entity, EntityRow, KindPublic, KindState,
    mob::{
        Mob, MobPublic, MobType,
        attributes::{self, Attribute},
    },
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::attribute;
use mc_bamboo_protocol::packet::play::EquipmentSlot;

const PREFIX: &str = "bamboo_plugin:";
pub(crate) fn is_plugin_id(id: &str) -> bool {
    id.starts_with(PREFIX)
}

pub(super) fn key(prefix: &str, name: &str) -> Result<String, Status> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-/".contains(&b))
    {
        return Err(fail!(
            INVALID,
            "{name:?} is not a key: 1-64 lowercase letters, digits, '.', '_', '-' or '/'"
        ));
    }
    Ok(format!("{prefix}{name}"))
}

pub(super) fn operation(code: u8) -> Result<Operation, Status> {
    match code {
        abi::MODIFIER_ADD => Ok(Operation::AddValue),
        abi::MODIFIER_MULTIPLY_BASE => Ok(Operation::AddMultipliedBase),
        abi::MODIFIER_MULTIPLY_TOTAL => Ok(Operation::AddMultipliedTotal),
        _ => Err(fail!(INVALID, "there is no modifier operation {code}")),
    }
}
// Borrow the private state only while holding the island. A read must not clone a mob's AI,
// inventory or pending actions into a temporary Entity.
pub(super) fn mob_row(r: &Region, id: i32) -> Result<(&EntityRow, &Mob), Status> {
    let row = r
        .entities
        .row_of(id)
        .and_then(|i| r.entities.row_at(i))
        .ok_or(Status::NOT_OWNED)?;
    let KindState::Mob(m) = &row.state.kind else {
        return Err(Status::INVALID);
    };
    if m.dead || m.is_dead_or_dying() {
        return Err(Status::REFUSED);
    }
    Ok((row, m))
}

pub(super) fn public_mob(r: &Region, id: i32) -> Result<&MobPublic, Status> {
    let row = r.entities.public_at(id).ok_or(Status::NOT_OWNED)?;
    match &row.kind {
        KindPublic::Mob(m) if m.is_alive() => Ok(m),
        KindPublic::Mob(_) => Err(Status::REFUSED),
        _ => Err(Status::INVALID),
    }
}
pub(super) fn live_player(r: &mut Region, id: PlayerId) -> Result<&mut Player, Status> {
    let p = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
    if p.dead || p.health.is_dead_or_dying() {
        return Err(Status::REFUSED);
    }
    Ok(p)
}
pub(super) fn live_mob(e: &mut Entity) -> Result<&mut Mob, Status> {
    let m = e.kind.mob_mut().ok_or(Status::INVALID)?;
    if m.dead || m.is_dead_or_dying() {
        return Err(Status::REFUSED);
    }
    Ok(m)
}
pub(super) fn require_ai(kind: MobType) -> Result<(), Status> {
    if matches!(kind, MobType::ArmorStand | MobType::Mannequin) {
        return Err(Status::INVALID);
    }
    Ok(())
}
pub(super) fn equipment_slot(id: i32) -> Result<EquipmentSlot, Status> {
    crate::command::slots::equipment_slot_of_id(id)
        .ok_or_else(|| fail!(INVALID, "there is no equipment slot {id}"))
}
pub(super) fn flags(m: &MobPublic) -> u32 {
    (u32::from(m.persistence_required) * abi::MOB_PERSISTENT)
        | (u32::from(m.can_pick_up_loot) * abi::MOB_CAN_PICK_UP_LOOT)
        | (u32::from(m.silent) * abi::MOB_SILENT)
        | (u32::from(m.no_gravity) * abi::MOB_NO_GRAVITY)
        | (u32::from(m.invulnerable) * abi::MOB_INVULNERABLE)
        | (u32::from(m.glowing) * abi::MOB_GLOWING)
}

impl Call<'_, '_> {
    pub(super) fn living(&mut self, t: abi::DataTarget) -> Result<(&mut Region, Target), Status> {
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                live_player(r, id)?;
                Ok((r, Target::Player(id)))
            }
            abi::DATA_ENTITY => {
                let (r, id) = self.entity_owner(t.owner)?;
                public_mob(r, id)?;
                Ok((r, Target::World(id)))
            }
            _ => Err(Status::INVALID),
        }
    }
    pub(super) fn namespace(&self, owner: usize) -> Result<String, Status> {
        let plugin = self
            .local
            .ok_or(Status::UNAVAILABLE)?
            .session()
            .hooks
            .plugins()
            .get(owner)
            .ok_or(Status::INVALID)?;
        Ok(format!("{PREFIX}{}/", plugin.id()))
    }
    pub(super) fn inspect_attribute<T>(
        &mut self,
        t: abi::DataTarget,
        id: i32,
        read: impl FnOnce(&Attribute, f64) -> Result<T, Status>,
    ) -> Result<T, Status> {
        let (r, target) = self.living(t)?;
        let (attrs, defaults) = match target {
            Target::Player(pid) => (
                &r.players.get(&pid).ok_or(Status::NOT_OWNED)?.attributes,
                attributes::Attributes::player(),
            ),
            Target::World(uid) => {
                let m = public_mob(r, uid)?;
                (&m.attributes, Mob::default_attributes(m.mob_type))
            }
        };
        let default = defaults.get(id).ok_or(Status::NOT_FOUND)?;
        read(attrs.get(id).unwrap_or(default), default.base)
    }
    pub(super) fn edit_attribute<T>(
        &mut self,
        t: abi::DataTarget,
        id: i32,
        edit: impl FnOnce(&mut Attribute, f64) -> Result<T, Status>,
    ) -> Result<T, Status> {
        let (r, target) = self.living(t)?;
        let default = supplier_of(r, target)
            .and_then(|a| a.get(id).map(|i| i.base))
            .ok_or(Status::NOT_FOUND)?;
        let mut attrs = attributes_of(r, target).ok_or(Status::NOT_FOUND)?;
        let instance = attrs.instance(id).ok_or(Status::NOT_FOUND)?;
        let value = edit(instance, default)?;
        instance.touch_sync();
        store(r, target, id, attrs);
        if let Target::World(uid) = target
            && let Some(row) = r.entities.public_at(uid)
        {
            r.dirty.mark_entities(row.chunk_position());
        }
        Ok(value)
    }

    pub(super) fn read_living<T>(
        &mut self,
        t: abi::DataTarget,
        player: impl FnOnce(&Player) -> T,
        mob: impl FnOnce(&EntityRow, &Mob) -> T,
    ) -> Result<T, Status> {
        let (r, target) = self.living(t)?;
        Ok(match target {
            Target::Player(id) => player(live_player(r, id)?),
            Target::World(uid) => {
                let (row, m) = mob_row(r, uid)?;
                mob(row, m)
            }
        })
    }
    pub(super) fn write_living(
        &mut self,
        t: abi::DataTarget,
        player: impl FnOnce(&mut Player) -> Result<(), Status>,
        mob: impl FnOnce(&mut Entity) -> Result<(), Status>,
    ) -> Result<(), Status> {
        match t.kind {
            abi::DATA_PLAYER => {
                let (r, id) = self.owned_region(t.owner)?;
                let p = live_player(r, id)?;
                player(p)?;
                p.sync.metadata_dirty = true;
                Ok(())
            }
            abi::DATA_ENTITY => self.mutate_entity(t.owner, |e| {
                live_mob(e)?;
                mob(e)
            }),
            _ => Err(Status::INVALID),
        }
    }
}

pub(super) use attributes::{Operation, range};
pub(super) fn check_absorption(attrs: &attributes::Attributes, value: f32) -> Result<(), Status> {
    if !(0.0..=attrs.value(attribute::MAX_ABSORPTION) as f32).contains(&value) {
        return Err(Status::INVALID);
    }
    Ok(())
}

/// 战斗事件里能问、能改的东西。 / What a combat event lets a listener ask and edit.
pub(super) struct Fight<'a> {
    pub edit: FightEdit<'a>,
    /// 事件不带武器是 `None`。 / `None` for an event without a weapon.
    pub weapon: Option<Weapon<'a>>,
}
pub(super) enum FightEdit<'a> {
    None,
    Damage(&'a mut DamageEdit),
    /// 145、179 的新速度和还没采纳的。 / The velocity of 145 and 179, and the pending one.
    Vector(&'a std::cell::Cell<Vec3>, Option<Vec3>),
    /// 18 的 `DEATH_*` 和还没采纳的。 / `DEATH_*` of 18, and the pending ones.
    Death(&'a mut u32, Option<u32>),
}
impl<'a> Fight<'a> {
    pub fn damage(edit: &'a mut DamageEdit, weapon: Weapon<'a>) -> Self {
        Self {
            edit: FightEdit::Damage(edit),
            weapon: Some(weapon),
        }
    }
    pub fn edit(edit: FightEdit<'a>) -> Self {
        Self { edit, weapon: None }
    }
    pub fn weapon(weapon: Weapon<'a>) -> Self {
        Self {
            edit: FightEdit::None,
            weapon: Some(weapon),
        }
    }
    pub fn damage_edit(&mut self) -> Option<&mut DamageEdit> {
        match &mut self.edit {
            FightEdit::Damage(edit) => Some(edit),
            _ => None,
        }
    }
}

// Each listener sees the last committed value. A failed callback cannot leak a staged edit.
pub(super) struct DamageEdit {
    pub info: abi::DamageInfo,
    current: f32,
    pending: Option<f32>,
}
impl DamageEdit {
    pub fn new(
        session: &Session,
        source: &mc_bamboo_blocks::entity::mob::DamageSource,
        original: f32,
        living: bool,
    ) -> Self {
        let info = abi::DamageInfo {
            damage_type: source.kind.registry_id().unwrap_or(0),
            attacker: source.attacker.map_or(0, |id| handle(PlayerId(id))),
            direct: source.direct.map_or(0, |id| handle(PlayerId(id))),
            attacker_uuid: session.attacker_uuid(source),
            original,
            attacker_is_player: source.attacker_is_player.into(),
            editable: (living && !source.kind.bypasses_invulnerability()).into(),
        };
        Self {
            info,
            current: original,
            pending: None,
        }
    }
    pub fn stage(&mut self, value: f32) -> Result<(), Status> {
        if self.info.editable == 0 {
            return Err(Status::REFUSED);
        }
        if !(0.0..=1_000_000.0).contains(&value) {
            return Err(Status::INVALID);
        }
        self.pending = Some(value);
        Ok(())
    }
    pub fn value(&self) -> f32 {
        self.pending.unwrap_or(self.current)
    }
    pub fn finish(&mut self, accept: bool) {
        if let Some(value) = self.pending.take()
            && accept
        {
            self.current = value;
        }
    }
    pub fn apply(&self, amount: &mut f32) -> bool {
        *amount = self.current;
        self.current == 0.0 && self.info.original != 0.0
    }
}

// Scan the island only once per failed plugin. Temporary modifiers never enter a saved chunk.
pub(crate) fn cleanup(r: &mut Region, shutdown: bool) {
    let Some(local) = r.plugins.as_mut() else {
        return;
    };
    if !local
        .session
        .controls_used
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return;
    }
    let mut prefixes = Vec::new();
    let mut inactive = Vec::new();
    for (i, p) in local.session.hooks.plugins().iter().enumerate() {
        if shutdown || (p.disabled() && !local.cleaned.contains(&i)) {
            if !shutdown {
                local.cleaned.push(i);
            }
            inactive.push(i);
            prefixes.push(format!("{PREFIX}{}/", p.id()));
        }
    }
    if prefixes.is_empty() {
        return;
    }
    for p in r.players.values_mut() {
        for &owner in &inactive {
            if p.hidden.clear(owner) > 0 {
                p.sync.invalidate_pairing()
            }
        }
    }
    let controlled: Vec<_> = r
        .entities
        .iter_public()
        .filter_map(|row| {
            let (_, m) = mob_row(r, row.uid).ok()?;
            m.plugin_control.as_ref().map(|_| row.uid)
        })
        .collect();
    for id in controlled {
        r.entities.with_mut(id, |e| {
            if let Some(m) = e.kind.mob_mut()
                && let Some(c) = m.plugin_control.as_mut()
            {
                c.goals.retain(|g| !inactive.contains(&g.owner));
                c.homes.retain(|h| !inactive.contains(&h.0));
                if c.journey
                    .as_ref()
                    .is_some_and(|j| inactive.contains(&j.owner))
                {
                    c.journey = None
                }
                c.reconcile();
                if c.goals.is_empty() && c.homes.is_empty() && c.journey.is_none() {
                    m.plugin_control = None
                }
            }
        });
    }
    let affected = |m: &attributes::Modifier| {
        !m.permanent && prefixes.iter().any(|prefix| m.id.starts_with(prefix))
    };
    let mut targets = Vec::new();
    for p in r.players.values() {
        if p.attributes
            .entries
            .iter()
            .any(|a| a.modifiers.iter().any(&affected))
        {
            targets.push(Target::Player(p.id))
        }
    }
    for row in r.entities.iter_public() {
        if let KindPublic::Mob(m) = &row.kind
            && m.attributes
                .entries
                .iter()
                .any(|a| a.modifiers.iter().any(&affected))
        {
            targets.push(Target::World(row.uid))
        }
    }
    for target in targets {
        let Some(mut attrs) = attributes_of(r, target) else {
            continue;
        };
        for a in &mut attrs.entries {
            let before = a.modifiers.len();
            a.modifiers.retain(|m| !affected(m));
            if a.modifiers.len() != before {
                a.touch_sync()
            }
        }
        store(r, target, attribute::WAYPOINT_TRANSMIT_RANGE, attrs);
    }
}
