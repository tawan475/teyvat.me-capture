// SPDX-License-Identifier: MIT
// Copyright (c) 2026 tawan475

//! `gi_chests` (contract v1, agreed with the tracker 2026-11-30): the real
//! tiered chests this login's packets showed in the player's own world, the
//! ones still closed and the ones opened while Capture ran.
//!
//! The protocol library hands over candidates (every gadget an
//! entity-appear names, opening notify candidates, the scene entered), read
//! from every server message and from each command inside the game's
//! bundles of small notifies (`UnionCmdNotify`: entity-appears with ground
//! drops came inside one, and a missed drop would leave a drops list that
//! looks complete; such a command carries the union's send time); this
//! keeps the gadgets on the game data's allow-list of real chests
//! ([`teyvatme_game_data::chest_tier`]) and believes an opening only for a
//! chest seen this login, in the scene the player is in. Nothing is
//! recorded in another player's world, nor while the chests switch is off.
//! Per login: [`PlayerData::reset`] forgets it, the session hand-over
//! carries it. It stamps no data class and never starts an upload: it rides
//! on the snapshots that happen anyway.
//!
//! Each opened chest carries what its opening gave (contract addition 1):
//! the items that appeared on the ground naming the chest's entity as their
//! owner, held a few seconds by owner until the opening notify comes, and
//! the item hints of the "opened a chest" reason decoded since the previous
//! opening and within a second of it. That reason is the one pinned for the
//! running client's version (its token request at login), never the pinned
//! game data's: a client version that is unknown, or has no pinned reason,
//! ties no credits.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use teyvatme_protocol::{ChestOpening, EntityAppear, GadgetSighting, ItemHint};

use super::PlayerData;
use crate::good;
use crate::sharing::Part;

/// The most `seen` entries kept; past it the least recently seen go.
pub const MAX_SEEN: usize = 5_000;

/// The most `opened` entries kept; past it the oldest openings go.
pub const MAX_OPENED: usize = 2_000;

/// A gadget's state once it is opened: a chest that appears in it is not
/// closed, so it leaves `seen` (none ever appeared in it in the 7.2 logs).
const OPENED_STATE: u32 = 102;

/// The most owners whose ground drops are held at once, and the most items
/// held for one owner.
const MAX_DROP_OWNERS: usize = 256;
const MAX_DROPS_PER_OWNER: usize = 32;

/// How long a ground drop is held for its chest's opening notify (by the
/// packets' send times; they come in the same server millisecond).
const DROP_HOLD_MS: u64 = 5_000;

/// How far from the opening (by send time) a credit is tied to it.
const CREDIT_WINDOW_MS: u64 = 1_000;

/// The most item hints held between two openings.
const MAX_HELD_HINTS: usize = 64;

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
    /// The opening notify's field that holds the scene, learned this
    /// connection from the first believed opening whose readings only one
    /// way round name the scene the player is in.
    #[serde(default)]
    scene_field: Option<u32>,
    /// What changed since the last scene enter, to undo if that scene turns
    /// out to be another player's world (the scene requests that say so come
    /// after its entity-appears). Not handed over.
    #[serde(skip)]
    since_enter: Journal,
    /// Set when a hand-over did not know whose world the player is in:
    /// nothing is recorded until the scene requests say.
    #[serde(skip)]
    wait_for_world: bool,
    /// The game data names no chest, and that was said.
    #[serde(skip)]
    warned_no_table: bool,
    /// Ground drops by the entity that dropped them, waiting for that
    /// chest's opening notify. Not handed over: drops of a chest opened
    /// across a restart are lost (accepted).
    #[serde(skip)]
    drops: BTreeMap<u32, Vec<HeldDrop>>,
    /// The chest-opening item hints since the previous opening notify.
    #[serde(skip)]
    hints: Vec<HeldHint>,
    /// The game data knows no chest credit reason for its version, and that
    /// was said.
    #[serde(skip)]
    warned_no_reason: bool,
}

/// An item on the ground, held for its owner's opening.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HeldDrop {
    entity: u32,
    item: u32,
    count: u32,
    /// Send time of the appear (ms), or the capture clock's.
    at_ms: u64,
}

/// A chest-opening item hint, held for the next opening.
#[derive(Clone, Debug, PartialEq)]
struct HeldHint {
    items: Vec<(u32, u32)>,
    /// Its header's send time; without one it is tied to no opening.
    sent_ms: Option<u64>,
}

/// The entries as they were before the first change since a scene enter.
#[derive(Clone, Debug, Default, PartialEq)]
struct Journal {
    chests: BTreeMap<(u32, u32), (Option<Seen>, Option<Opened>)>,
    groups: BTreeMap<u32, Option<u32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Seen {
    scene: u32,
    tier: u8,
    position: [f32; 3],
    state: u32,
    /// [`ChestState::sightings`] when it last appeared.
    order: u64,
    /// The entity id it last appeared as (its drops name it as owner); 0 in
    /// a hand-over from before it was kept.
    #[serde(default)]
    entity: u32,
    /// Its gadget id; 0 in a hand-over from before it was kept.
    #[serde(default)]
    gadget: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Opened {
    scene: u32,
    tier: u8,
    position: [f32; 3],
    /// Unix seconds of the opening: its packet header's send time, else the
    /// packet's capture time.
    time: u64,
    #[serde(default)]
    gadget: u32,
    /// What the opening gave: `(item id, count)` by item id, counts summed;
    /// `None` when nothing was tied to it (unknown).
    #[serde(default)]
    drops: Option<Vec<(u32, u32)>>,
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

    /// Forget the chests held (the switch was turned off): turning it on
    /// again starts from then. The scene and what was learned stay.
    pub(super) fn forget_chests(&mut self) {
        self.seen.clear();
        self.opened.clear();
        self.group_scenes.clear();
        self.since_enter = Journal::default();
        self.drops.clear();
        self.hints.clear();
    }

    /// Note how `key` was before its first change since the scene enter.
    fn touch(&mut self, key: (u32, u32)) {
        if !self.since_enter.chests.contains_key(&key) {
            let before = (self.seen.get(&key).copied(), self.opened.get(&key).cloned());
            self.since_enter.chests.insert(key, before);
        }
    }

    fn touch_group(&mut self, group: u32) {
        if !self.since_enter.groups.contains_key(&group) {
            let before = self.group_scenes.get(&group).copied();
            self.since_enter.groups.insert(group, before);
        }
    }

    /// Put back every entry the journal names as it was at the scene enter.
    fn roll_back(&mut self) {
        let journal = std::mem::take(&mut self.since_enter);
        for (key, (seen, opened)) in journal.chests {
            match seen {
                Some(seen) => self.seen.insert(key, seen),
                None => self.seen.remove(&key),
            };
            match opened {
                Some(opened) => self.opened.insert(key, opened),
                None => self.opened.remove(&key),
            };
        }
        for (group, scene) in journal.groups {
            match scene {
                Some(scene) => self.group_scenes.insert(group, scene),
                None => self.group_scenes.remove(&group),
            };
        }
    }

    /// The chest a reading names, believed: seen this login and closed.
    fn sees(&self, group: u32, config: u32) -> bool {
        self.seen.contains_key(&(group, config))
    }

    /// Hold an item that appeared on the ground for its owner's opening:
    /// entries older than [`DROP_HOLD_MS`] go first; the same drop entity
    /// is held once; at most [`MAX_DROP_OWNERS`] owners (the one held
    /// longest goes) and [`MAX_DROPS_PER_OWNER`] items each.
    fn hold_drop(&mut self, owner: u32, held: HeldDrop) {
        let fresh_from = held.at_ms.saturating_sub(DROP_HOLD_MS);
        self.drops.retain(|_, items| {
            items.retain(|item| item.at_ms >= fresh_from);
            !items.is_empty()
        });
        if !self.drops.contains_key(&owner) && self.drops.len() >= MAX_DROP_OWNERS {
            let oldest = self
                .drops
                .iter()
                .min_by_key(|(_, items)| items.iter().map(|item| item.at_ms).max())
                .map(|(owner, _)| *owner);
            if let Some(oldest) = oldest {
                self.drops.remove(&oldest);
            }
        }
        let items = self.drops.entry(owner).or_default();
        if items.len() < MAX_DROPS_PER_OWNER && items.iter().all(|item| item.entity != held.entity)
        {
            items.push(held);
        }
    }

    /// What a chest's opening at `at_ms` (send time `sent_ms`, if known)
    /// gave: its entity's ground drops held, and the credits since the
    /// previous opening within [`CREDIT_WINDOW_MS`] of it; by item id,
    /// counts summed, at most [`good::MAX_CHEST_DROP_PAIRS`] pairs; `None`
    /// when nothing was tied. The credits held are spent either way.
    fn take_drops(
        &mut self,
        entity: u32,
        at_ms: u64,
        sent_ms: Option<u64>,
    ) -> Option<Vec<(u32, u32)>> {
        let mut sums: BTreeMap<u32, u64> = BTreeMap::new();
        if entity != 0
            && let Some(items) = self.drops.remove(&entity)
        {
            for item in items {
                if item.at_ms + DROP_HOLD_MS >= at_ms {
                    *sums.entry(item.item).or_default() += u64::from(item.count);
                }
            }
        }
        for hint in std::mem::take(&mut self.hints) {
            let tied = sent_ms
                .zip(hint.sent_ms)
                .is_some_and(|(opening, hint)| opening.abs_diff(hint) <= CREDIT_WINDOW_MS);
            if tied {
                for (item, count) in hint.items {
                    *sums.entry(item).or_default() += u64::from(count);
                }
            }
        }
        let pairs: Vec<(u32, u32)> = sums
            .into_iter()
            .take(good::MAX_CHEST_DROP_PAIRS)
            .map(|(item, count)| (item, u32::try_from(count).unwrap_or(u32::MAX)))
            .collect();
        (!pairs.is_empty()).then_some(pairs)
    }
}

impl PlayerData {
    /// Whether chests are recorded now: only with the chests switch on,
    /// never in another player's world, nor after a hand-over that did not
    /// know whose world, until it is known. A fresh login is the player's
    /// own world.
    fn records_chests(&self) -> bool {
        self.sharing.off.is_shared(Part::Chests)
            && !self.in_another_world()
            && !(self.chests.wait_for_world && !self.world_known())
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

    /// An entity-appear: the real chests it names
    /// ([`Self::note_gadgets`]), and the items it shows dropped on the
    /// ground, held by owner for that chest's opening. How many chest
    /// entries changed.
    pub fn note_entity_appear(&mut self, appear: &EntityAppear) -> usize {
        let changed = self.note_gadgets(&appear.gadgets);
        if appear.drops.is_empty() || !self.records_chests() {
            return changed;
        }
        let Some(at_ms) = appear.sent_ms.or(self.clock_secs.map(|secs| secs * 1000)) else {
            return changed;
        };
        for drop in &appear.drops {
            self.chests.hold_drop(
                drop.owner,
                HeldDrop {
                    entity: drop.entity,
                    item: drop.item,
                    count: drop.count,
                    at_ms,
                },
            );
        }
        changed
    }

    /// The running client's version, from its token request at login
    /// ("OSRELWin7.2.0_R…"): it picks the chests' credit reason
    /// ([`Self::chest_credit_reason`]). The newest one wins; a login's
    /// reset keeps it.
    pub fn note_client_version(&mut self, version: &str) {
        if self.client_version.as_deref() != Some(version) {
            tracing::debug!(
                credit_reason = ?client_credit_reason(Some(version)),
                "the running client's version"
            );
            self.client_version = Some(version.to_owned());
        }
    }

    /// The item hint reason that means "opened a chest" for the running
    /// client's major.minor ([`teyvatme_game_data::chest_credit_reason`]),
    /// or `None` while the client's version is unknown or has no pinned
    /// reason: then no credit is tied (never guessed).
    pub fn chest_credit_reason(&self) -> Option<u32> {
        client_credit_reason(self.client_version.as_deref())
    }

    /// An item hint: held for the next chest opening when its reason is
    /// "opened a chest" for the running client's version
    /// ([`Self::chest_credit_reason`]). While that version is unknown or has
    /// no pinned reason, no credit is tied (never guessed).
    pub fn note_item_hint(&mut self, hint: &ItemHint) {
        if !self.records_chests() {
            return;
        }
        let Some(reason) = self.chest_credit_reason() else {
            return;
        };
        if hint.reason != reason {
            return;
        }
        let hints = &mut self.chests.hints;
        if hints.len() >= MAX_HELD_HINTS {
            hints.remove(0);
        }
        hints.push(HeldHint {
            items: hint.items.clone(),
            sent_ms: hint.sent_ms,
        });
    }

    /// Keep the real chests an entity-appear named. The newest appearance
    /// wins; a chest opened earlier that appears again is closed again (it
    /// leaves `opened`), and a seen chest that appears opened leaves
    /// `seen`. How many entries changed.
    pub fn note_gadgets(&mut self, gadgets: &[GadgetSighting]) -> usize {
        if !self.records_chests() {
            return 0;
        }
        let Some(table) = self.chest_table() else {
            return 0;
        };
        let found: Vec<(GadgetSighting, u8)> = gadgets
            .iter()
            .filter_map(|gadget| Some((*gadget, *table.get(&gadget.gadget)?)))
            .collect();
        let state = &mut self.chests;
        let mut changed = 0;
        for (gadget, tier) in found {
            let key = (gadget.group, gadget.config);
            if gadget.state == OPENED_STATE {
                if state.seen.contains_key(&key) {
                    state.touch(key);
                    state.seen.remove(&key);
                    changed += 1;
                }
                continue;
            }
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
                entity: gadget.entity,
                gadget: gadget.gadget,
            };
            state.touch(key);
            let reopened = state.opened.remove(&key).is_some();
            let before = state.seen.insert(key, entry);
            // What the export shows: not the order, nor the entity id.
            let shown = |seen: Seen| Seen {
                order: 0,
                entity: 0,
                ..seen
            };
            if reopened || before.is_none_or(|before| shown(before) != shown(entry)) {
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
                state.touch(key);
                state.seen.remove(&key);
            }
        }
        changed
    }

    /// An opening notify candidate: believed when one of its fields holds
    /// the scene the player is in and the group with the other field names
    /// a chest seen this login, in the player's own world. Which field is
    /// the scene is learned once per connection from the first believed
    /// opening that names the current scene only one way round; until then
    /// either way round is tried against the current scene. The chest moves
    /// from `seen` to `opened`, stamped with the opening's send time (whole
    /// seconds; the packet's capture time without one); every seen chest of
    /// its group takes the scene. Whether it was believed.
    pub fn note_chest_opening(&mut self, opening: ChestOpening) -> bool {
        if !self.records_chests() {
            return false;
        }
        let Some(time) = opening.sent_ms.map(|ms| ms / 1000).or(self.clock_secs) else {
            return false;
        };
        let at_ms = opening.sent_ms.unwrap_or(time * 1000);
        let no_reason = self.chest_credit_reason().is_none();
        let state = &mut self.chests;
        let Some(current) = state.scene else {
            return false;
        };
        let group = opening.group;
        let [first, second] = opening.others;
        // (scene field, config) for each way round that names the current
        // scene.
        let readings: Vec<(u32, u32)> = [(first, second), (second, first)]
            .into_iter()
            .filter(|((field, scene), _)| {
                *scene == current && state.scene_field.is_none_or(|known| known == *field)
            })
            .map(|((field, _), (_, config))| (field, config))
            .collect();
        let config = match readings.as_slice() {
            [(field, config)] if state.sees(group, *config) => {
                if state.scene_field.is_none() {
                    tracing::debug!(field, "learned the chest opening's scene field");
                    state.scene_field = Some(*field);
                }
                *config
            }
            // Both ways round name the current scene: config and scene are
            // the same number, so either reading names the same chest.
            [(_, config), _] if state.sees(group, *config) => *config,
            _ => return false,
        };
        let scene = current;
        let key = (group, config);
        state.touch(key);
        let Some(seen) = state.seen.remove(&key) else {
            return false;
        };
        if no_reason && !state.warned_no_reason {
            tracing::warn!(
                "no chest credit reason is known for the running client's version: chest drops leave out Mora, Primogems and other direct credits"
            );
            state.warned_no_reason = true;
        }
        let drops = state.take_drops(seen.entity, at_ms, opening.sent_ms);
        state.opened.insert(
            key,
            Opened {
                scene,
                tier: seen.tier,
                position: seen.position,
                time,
                gadget: seen.gadget,
                drops,
            },
        );
        state.touch_group(group);
        state.group_scenes.insert(group, scene);
        let same_group: Vec<(u32, u32)> = state
            .seen
            .keys()
            .filter(|(seen_group, _)| *seen_group == group)
            .copied()
            .collect();
        for key in same_group {
            state.touch(key);
            if let Some(entry) = state.seen.get_mut(&key) {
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
                state.touch(key);
                state.opened.remove(&key);
            }
        }
        true
    }

    /// The player entered `scene`: chests that appear from now on are in it,
    /// and what changes from now on is undone if it turns out to be another
    /// player's world ([`Self::chests_world_changed`]).
    pub fn note_scene_entered(&mut self, scene: u32) {
        self.chests.scene = Some(scene);
        self.chests.since_enter = Journal::default();
        self.chests.drops.clear();
    }

    /// The scene requests named a new world owner. When the player is now
    /// in another player's world, the chest changes made since the scene
    /// enter (entity-appears and openings that came before the requests)
    /// were that world's: they are undone exactly.
    pub(super) fn chests_world_changed(&mut self) {
        if self.in_another_world() {
            self.chests.roll_back();
            self.chests.drops.clear();
        }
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
                gadget: (seen.gadget != 0).then_some(seen.gadget),
                drops: None,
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
                gadget: (opened.gadget != 0).then_some(opened.gadget),
                drops: opened.drops.as_ref().map(|pairs| {
                    pairs
                        .iter()
                        .flat_map(|(item, count)| [*item, *count])
                        .collect()
                }),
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

/// The chest credit reason for a client version string ("OSRELWin7.2.0_R…":
/// the dotted version after the release letters), or `None`.
fn client_credit_reason(version: Option<&str>) -> Option<u32> {
    let release = version?.split('_').next()?;
    let dotted = release.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    teyvatme_game_data::chest_credit_reason(dotted)
}
