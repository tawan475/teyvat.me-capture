// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! `gi_chests` (contract v1, agreed with the tracker 2026-11-30): the real
//! tiered chests this login's packets showed in the player's own world, the
//! ones still closed and the ones opened while Capture ran.
//!
//! The protocol library hands over candidates (every gadget an
//! entity-appear names, opening notify candidates, the scene entered); this
//! keeps the gadgets on the game data's allow-list of real chests
//! ([`teyvatme_game_data::chest_tier`]) and believes an opening only for a
//! chest seen this login. Nothing is recorded in another player's world.
//! Per login: [`PlayerData::reset`] forgets it, the session hand-over
//! carries it. It stamps no data class and never starts an upload: it rides
//! on the snapshots that happen anyway.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use teyvatme_protocol::{ChestOpening, GadgetSighting};

use super::PlayerData;
use crate::good;

/// The most `seen` entries kept; past it the least recently seen go.
pub const MAX_SEEN: usize = 5_000;

/// The most `opened` entries kept; past it the oldest openings go.
pub const MAX_OPENED: usize = 2_000;

/// A gadget's state once it is opened: a chest that appears in it is not
/// listed as seen (none ever did in the 7.2 logs).
const OPENED_STATE: u32 = 102;

/// The chests held for `gi_chests`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ChestState {
    /// (group, config) → the chest as it last appeared, still closed.
    #[serde(default, with = "crate::handover::pairs")]
    seen: BTreeMap<(u32, u32), Seen>,
    /// (group, config) → the chest opened in the player's own world.
    #[serde(default, with = "crate::handover::pairs")]
    opened: BTreeMap<(u32, u32), Opened>,
    /// The scene the player last entered, as its scene enter notify said;
    /// `None` until one came.
    #[serde(default)]
    scene: Option<u32>,
    /// Group → the scene an opening of one of its chests named: every chest
    /// of the group is in that scene.
    #[serde(default, with = "crate::handover::pairs")]
    group_scenes: BTreeMap<u32, u32>,
    /// Sightings so far: which seen entry is the least recently seen.
    #[serde(default)]
    sightings: u64,
    /// Set when a hand-over did not know whose world the player is in:
    /// nothing is recorded until the scene requests say.
    #[serde(skip)]
    wait_for_world: bool,
    /// The game data names no chest, and that was said.
    #[serde(skip)]
    warned_no_table: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Seen {
    scene: u32,
    tier: u8,
    position: [f32; 3],
    state: u32,
    /// [`ChestState::sightings`] when it last appeared.
    order: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Opened {
    scene: u32,
    tier: u8,
    position: [f32; 3],
    /// Unix seconds of the packet that carried the opening.
    time: u64,
}

/// A coordinate as the contract writes it: rounded to 2 decimals, never
/// `-0`.
fn rounded(value: f32) -> f64 {
    let value = (f64::from(value) * 100.0).round() / 100.0;
    if value == 0.0 { 0.0 } else { value }
}

impl ChestState {
    /// The handed-over state, recording again only once the world's owner
    /// is known if the hand-over did not know it.
    pub(super) fn resumed(mut self, world_known: bool) -> Self {
        self.wait_for_world = !world_known;
        self
    }
}

impl PlayerData {
    /// Whether chests are recorded now: never in another player's world,
    /// nor after a hand-over that did not know whose world, until it is
    /// known. A fresh login is the player's own world.
    fn records_chests(&self) -> bool {
        !self.in_another_world() && !(self.chests.wait_for_world && !self.world_known())
    }

    /// The game data's real chests, or `None` (said once) when it names
    /// none.
    fn chest_table(&mut self) -> Option<&std::collections::BTreeMap<u32, u8>> {
        let empty = self
            .game_data
            .chests()
            .map_or(true, |table| table.is_empty());
        if empty {
            if !self.chests.warned_no_table {
                tracing::warn!("the game data names no chest: gi_chests is left out");
                self.chests.warned_no_table = true;
            }
            return None;
        }
        self.game_data.chests().ok()
    }

    /// Keep the real chests an entity-appear named. The newest appearance
    /// wins; a chest opened earlier that appears again is closed again (it
    /// leaves `opened`). How many entries changed.
    pub fn note_gadgets(&mut self, gadgets: &[GadgetSighting]) -> usize {
        let Some(table) = self.chest_table() else {
            return 0;
        };
        let found: Vec<(GadgetSighting, u8)> = gadgets
            .iter()
            .filter_map(|gadget| Some((*gadget, *table.get(&gadget.gadget)?)))
            .collect();
        if found.is_empty() || !self.records_chests() {
            return 0;
        }
        let state = &mut self.chests;
        let mut changed = 0;
        for (gadget, tier) in found {
            if gadget.state == OPENED_STATE {
                continue;
            }
            let key = (gadget.group, gadget.config);
            let scene = state
                .group_scenes
                .get(&gadget.group)
                .copied()
                .or(state.scene)
                .unwrap_or(0);
            state.sightings += 1;
            let entry = Seen {
                scene,
                tier,
                position: gadget.position,
                state: gadget.state,
                order: state.sightings,
            };
            let reopened = state.opened.remove(&key).is_some();
            let before = state.seen.insert(key, entry);
            if reopened
                || before
                    .is_none_or(|before| Seen { order: 0, ..before } != Seen { order: 0, ..entry })
            {
                changed += 1;
            }
        }
        while state.seen.len() > MAX_SEEN {
            let oldest = state
                .seen
                .iter()
                .min_by_key(|(_, seen)| seen.order)
                .map(|(key, _)| *key);
            if let Some(key) = oldest {
                state.seen.remove(&key);
            }
        }
        changed
    }

    /// An opening notify candidate: believed when it names a chest seen
    /// this login, in the player's own world. The chest moves from `seen`
    /// to `opened`, stamped with the packet's time; every seen chest of its
    /// group takes the scene it names. Whether it was believed.
    pub fn note_chest_opening(&mut self, opening: ChestOpening) -> bool {
        if !self.records_chests() {
            return false;
        }
        let Some(time) = self.clock_secs else {
            return false;
        };
        let group = opening.group;
        let [low, high] = opening.others;
        // Config and scene, either way round: the seen chests decide.
        let readings: Vec<(u32, u32)> = [(high, low), (low, high)]
            .into_iter()
            .filter(|(config, scene)| {
                teyvatme_protocol::SCENE_IDS.contains(&u64::from(*scene))
                    && self.chests.seen.contains_key(&(group, *config))
            })
            .collect();
        let [(config, scene)] = readings.as_slice() else {
            return false;
        };
        let (config, scene) = (*config, *scene);
        let state = &mut self.chests;
        let Some(seen) = state.seen.remove(&(group, config)) else {
            return false;
        };
        state.opened.insert(
            (group, config),
            Opened {
                scene,
                tier: seen.tier,
                position: seen.position,
                time,
            },
        );
        state.group_scenes.insert(group, scene);
        for ((seen_group, _), entry) in state.seen.iter_mut() {
            if *seen_group == group {
                entry.scene = scene;
            }
        }
        while state.opened.len() > MAX_OPENED {
            let oldest = state
                .opened
                .iter()
                .min_by_key(|((group, config), opened)| (opened.time, *group, *config))
                .map(|(key, _)| *key);
            if let Some(key) = oldest {
                state.opened.remove(&key);
            }
        }
        true
    }

    /// The player entered `scene`: chests that appear from now on are in it.
    pub fn note_scene_entered(&mut self, scene: u32) {
        self.chests.scene = Some(scene);
    }

    /// `gi_chests` as the contract writes it, or `None` when nothing was
    /// seen (or the game data names no chest). An empty list is left out.
    pub(super) fn export_chests(&self) -> Option<good::GiChests> {
        if self
            .game_data
            .chests()
            .map_or(true, |table| table.is_empty())
        {
            return None;
        }
        let state = &self.chests;
        let mut seen: Vec<good::GiChest> = state
            .seen
            .iter()
            .map(|((group, config), seen)| good::GiChest {
                scene: seen.scene,
                group: *group,
                config: *config,
                tier: seen.tier,
                position: seen.position.map(rounded),
                last: u64::from(seen.state),
            })
            .collect();
        seen.sort_by_key(|chest| (chest.scene, chest.group, chest.config));
        let mut opened: Vec<good::GiChest> = state
            .opened
            .iter()
            .map(|((group, config), opened)| good::GiChest {
                scene: opened.scene,
                group: *group,
                config: *config,
                tier: opened.tier,
                position: opened.position.map(rounded),
                last: opened.time,
            })
            .collect();
        opened.sort_by_key(|chest| (chest.last, chest.group, chest.config));
        let chests = good::GiChests {
            seen: (!seen.is_empty()).then_some(seen),
            opened: (!opened.is_empty()).then_some(opened),
        };
        (chests.seen.is_some() || chests.opened.is_some()).then_some(chests)
    }
}
