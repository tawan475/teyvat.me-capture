// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! `gi_objects` (contract v1, agreed with the tracker 2026-12-10): the
//! world objects whose state says whether a puzzle is done (Seelie courts,
//! elemental monuments, torch puzzles, desert hourglasses, challenge
//! starters, rock and sand piles), as this login's packets showed them in
//! the player's own world.
//!
//! They come in the same entity-appear the chests come in
//! ([`super::chests`]): this keeps the gadgets on the game data's
//! allow-list ([`teyvatme_game_data::object_kind`]) with the state they
//! last had. A state that changes while the object is in view comes as a
//! gadget state notify, a tiny message whose shape many others share
//! ([`teyvatme_protocol::matches_gadget_state`]): one is believed only for
//! the entity of an object held here, and only from the command learned to
//! carry them (the first command seen twice naming a held object's entity
//! beside a state of 100 to 999; what the first of the two said is applied
//! with the second).
//!
//! Capture gives the raw state and no verdict: what a state means for a
//! kind of object is the tracker's table. The world rules are the chests':
//! nothing is recorded in another player's world, nor while the objects
//! switch is off; what appeared since a scene enter is undone when that
//! scene turns out to be another player's world. Per login, handed over
//! like the chests, and stamped by the chests' counter so one send carries
//! the news of both ([`PlayerData::chest_news`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use teyvatme_protocol::{EntityAppear, GadgetState};

use super::PlayerData;
use crate::good;
use crate::sharing::Part;

/// The most objects kept; past it the least recently seen go.
pub const MAX_OBJECTS: usize = 4_000;

/// A state a notify is believed to name before its command is learned
/// (the states of the 7.2 logs: 101-103, 201-204, 301, 901-903).
const NAMED_STATES: std::ops::RangeInclusive<u32> = 100..=999;

/// The most notify readings held for a second one of their command.
const MAX_PENDING: usize = 8;

/// The objects held for `gi_objects`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ObjectState {
    /// (group, config) → the object as it was last seen.
    #[serde(default, with = "crate::handover::pairs")]
    seen: BTreeMap<(u32, u32), Object>,
    /// Sightings so far: which entry is the least recently seen.
    #[serde(default)]
    sightings: u64,
    /// The gadget state notify, learned this login: its command id, the
    /// field of the entity id and the field of the state.
    #[serde(default)]
    learned: Option<(u16, u32, u32)>,
    /// Readings that named a held object and a state, waiting for a second
    /// one of their command. Not handed over.
    #[serde(skip)]
    pending: Vec<Pending>,
    /// The entries as they were before their first change since the scene
    /// enter, to undo if that scene is another player's world. Not handed
    /// over.
    #[serde(skip)]
    since_enter: BTreeMap<(u32, u32), Option<Object>>,
    /// The game data names no object, and that was said.
    #[serde(skip)]
    warned_no_table: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Object {
    scene: u32,
    gadget: u32,
    /// What kind of object the game data says the gadget is.
    #[serde(default)]
    family: u8,
    position: [f32; 3],
    state: u32,
    /// Unix seconds it was first seen in this state this login, or its
    /// state changed.
    time: u64,
    /// [`ObjectState::sightings`] when it last appeared.
    order: u64,
    /// The entity id it last appeared as in the scene the player is in; 0
    /// once that scene was left.
    entity: u32,
    /// The chests' change counter when what the export shows of it last
    /// changed.
    stamp: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pending {
    command: u16,
    entity_field: u32,
    state_field: u32,
    key: (u32, u32),
    state: u32,
    time: u64,
}

impl ObjectState {
    /// Forget the objects held (the switch was turned off). What was
    /// learned stays.
    pub(super) fn forget(&mut self) {
        self.seen.clear();
        self.pending.clear();
        self.since_enter.clear();
    }

    /// A scene was entered: entity ids start over, and what changes from
    /// now on is undone if it is another player's world.
    pub(super) fn entered(&mut self) {
        self.since_enter.clear();
        self.pending.clear();
        for object in self.seen.values_mut() {
            object.entity = 0;
        }
    }

    /// Put back every entry changed since the scene enter.
    pub(super) fn roll_back(&mut self) {
        self.pending.clear();
        for (key, before) in std::mem::take(&mut self.since_enter) {
            match before {
                Some(object) => self.seen.insert(key, object),
                None => self.seen.remove(&key),
            };
        }
    }

    fn touch(&mut self, key: (u32, u32)) {
        if !self.since_enter.contains_key(&key) {
            self.since_enter.insert(key, self.seen.get(&key).copied());
        }
    }

    /// The held object that last appeared as `entity`.
    fn key_of(&self, entity: u32) -> Option<(u32, u32)> {
        if entity == 0 {
            return None;
        }
        self.seen
            .iter()
            .find(|(_, object)| object.entity == entity)
            .map(|(key, _)| *key)
    }

    /// The entries stamped after `after` (all of them without one), as the
    /// contract writes them.
    pub(super) fn list(&self, after: Option<u64>) -> Option<good::GiObjects> {
        let mut seen: Vec<good::GiObject> = self
            .seen
            .iter()
            .filter(|(_, object)| after.is_none_or(|after| object.stamp > after))
            .map(|((group, config), object)| good::GiObject {
                scene: object.scene,
                group: *group,
                config: *config,
                gadget: object.gadget,
                position: object.position.map(super::chests::rounded),
                state: object.state,
                time: object.time,
                family: object.family,
            })
            .collect();
        seen.sort_by_key(|object| (object.scene, object.group, object.config));
        (!seen.is_empty()).then_some(good::GiObjects { seen: Some(seen) })
    }
}

impl PlayerData {
    /// Whether objects are recorded now: the chests' rule
    /// ([`Self::records_chests`]) with the objects switch.
    pub(super) fn records_objects(&self) -> bool {
        self.sharing.off.is_shared(Part::Objects)
            && !self.in_another_world()
            && !(self.chests.waits_for_world() && !self.world_known())
    }

    /// Keep the world objects an entity-appear named, with their state.
    /// How many entries the export shows differently (new, or another
    /// state or place).
    pub fn note_objects(&mut self, appear: &EntityAppear) -> usize {
        if appear.gadgets.is_empty() || !self.records_objects() {
            return 0;
        }
        let known = self
            .game_data
            .objects()
            .is_ok_and(|table| !table.is_empty());
        if !known {
            if !self.objects.warned_no_table {
                tracing::warn!("the game data names no world object: gi_objects is left out");
                self.objects.warned_no_table = true;
            }
            return 0;
        }
        let Ok(table) = self.game_data.objects() else {
            return 0;
        };
        let found: Vec<_> = appear
            .gadgets
            .iter()
            .filter(|gadget| table.contains_key(&gadget.gadget))
            .copied()
            .collect();
        if found.is_empty() {
            return 0;
        }
        let Some(time) = appear.sent_ms.map(|ms| ms / 1000).or(self.clock_secs) else {
            return 0;
        };
        let mut changed = 0;
        for gadget in found {
            let key = (gadget.group, gadget.config);
            let scene = self.chests.scene_of(gadget.group);
            let state = &mut self.objects;
            state.sightings += 1;
            state.touch(key);
            let before = state.seen.get(&key).copied();
            let mut entry = Object {
                scene,
                gadget: gadget.gadget,
                family: table.get(&gadget.gadget).copied().unwrap_or(0),
                position: gadget.position,
                state: gadget.state,
                time,
                order: state.sightings,
                entity: gadget.entity,
                stamp: 0,
            };
            match before {
                Some(before)
                    if (before.scene, before.gadget, before.state)
                        == (entry.scene, entry.gadget, entry.state)
                        && before.position.map(super::chests::rounded)
                            == entry.position.map(super::chests::rounded) =>
                {
                    entry.time = before.time;
                    entry.stamp = before.stamp;
                }
                _ => {
                    entry.stamp = self.chests.next_stamp();
                    changed += 1;
                }
            }
            self.objects.seen.insert(key, entry);
        }
        let state = &mut self.objects;
        while state.seen.len() > MAX_OBJECTS {
            let oldest = state
                .seen
                .iter()
                .min_by_key(|(_, object)| object.order)
                .map(|(key, _)| *key);
            let Some(key) = oldest else { break };
            state.touch(key);
            state.seen.remove(&key);
        }
        changed
    }

    /// A gadget state notify candidate from command `command`: believed
    /// when its entity is a held object's and its command is the learned
    /// one (see the module's doc). Whether an object's state changed.
    pub fn note_gadget_state(&mut self, command: u16, change: GadgetState) -> bool {
        if !self.records_objects() {
            return false;
        }
        let Some(key) = self.objects.key_of(change.entity) else {
            return false;
        };
        let Some(time) = change.sent_ms.map(|ms| ms / 1000).or(self.clock_secs) else {
            return false;
        };
        let others = change.others();
        if let Some((learned, entity_field, state_field)) = self.objects.learned {
            if (command, change.entity_field) != (learned, entity_field) {
                return false;
            }
            let mut state = 0;
            for (field, value) in others {
                if *field == state_field {
                    state = *value;
                } else if *value > 1 {
                    return false;
                }
            }
            return self.set_object_state(key, state, time);
        }
        // Not learned yet: only a reading that names a state.
        let named: Vec<_> = others
            .iter()
            .filter(|(_, value)| NAMED_STATES.contains(value))
            .collect();
        let [(state_field, state)] = named.as_slice() else {
            return false;
        };
        if others
            .iter()
            .any(|(_, value)| *value != *state && *value != 1)
        {
            return false;
        }
        let reading = Pending {
            command,
            entity_field: change.entity_field,
            state_field: *state_field,
            key,
            state: *state,
            time,
        };
        let same = |held: &Pending| {
            (held.command, held.entity_field, held.state_field)
                == (reading.command, reading.entity_field, reading.state_field)
        };
        if !self.objects.pending.iter().any(same) {
            if self.objects.pending.len() >= MAX_PENDING {
                self.objects.pending.remove(0);
            }
            self.objects.pending.push(reading);
            return false;
        }
        tracing::info!(
            command,
            entity_field = reading.entity_field,
            state_field = reading.state_field,
            "learned the gadget state notify"
        );
        self.objects.learned = Some((command, reading.entity_field, reading.state_field));
        let held: Vec<Pending> = std::mem::take(&mut self.objects.pending)
            .into_iter()
            .filter(same)
            .collect();
        let mut changed = false;
        for reading in held.into_iter().chain([reading]) {
            changed |= self.set_object_state(reading.key, reading.state, reading.time);
        }
        changed
    }

    fn set_object_state(&mut self, key: (u32, u32), state: u32, time: u64) -> bool {
        match self.objects.seen.get(&key) {
            Some(object) if object.state != state => {}
            _ => return false,
        }
        self.objects.touch(key);
        let stamp = self.chests.next_stamp();
        if let Some(object) = self.objects.seen.get_mut(&key) {
            object.state = state;
            object.time = time;
            object.stamp = stamp;
        }
        true
    }

    /// `gi_objects` as the contract writes it, or `None` when nothing was
    /// seen.
    pub(super) fn export_objects(&self) -> Option<good::GiObjects> {
        self.objects.list(None)
    }
}
